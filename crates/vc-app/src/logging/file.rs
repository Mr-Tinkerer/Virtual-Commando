// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Keeps the log: the newest records in memory, and all of them in one file
//! for each run of the app (planning/07-logging.md, section 4). Only the thread
//! `vc-log` touches the files, so nobody else waits for the disk.

use std::collections::{HashSet, VecDeque};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use tracing::Level;

use super::record::{Record, Time};

/// The text of the last line of a run that ended properly.
pub const SESSION_ENDED: &str = "session ended";
/// QEMU's log can say more, but only the administrator may read it.
pub const LOCKED: &str = "log locked";
pub const UNLOCKED: &str = "log unlocked";
/// libvirt has already thrown it away.
pub const GONE: &str = "log gone";
/// The area of all that comes from QEMU.
pub const QEMU: &str = "qemu";

/// Records that say what this session runs on and what names are of. Each comes
/// only once or after a connection, and without them a report cannot hide the
/// names in later records (`private.rs`) or say which versions were used. They
/// stay when the logs are deleted, are in the file of a very long run too, and
/// stay in memory when there are more than `RECENT` records.
const DESCRIPTIONS: &[(&str, &str)] = &[
    ("app", "started"),
    ("first_run", "checked"),
    ("libvirt", "connected"),
    ("libvirt", "VM found"),
    ("libvirt", "VM hardware"),
    ("libvirt", "VM names"),
    ("libvirt", "VM renamed"),
    ("rename_dialog", "renaming"),
    ("libvirt", "network found"),
    ("libvirt", "network missing"),
    ("libvirt", "pool found"),
];

/// How many records can wait for the disk.
const QUEUE: usize = 10_000;
/// How many records stay in memory.
const RECENT: usize = 5_000;
/// How much to write before looking at the limits again.
const CHECK_EVERY: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub runs: usize,
    /// Of all runs together.
    pub bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            runs: 10,
            bytes: 100_000_000,
        }
    }
}

/// What the administrator's log says about one placeholder.
pub enum Found {
    Text(Vec<String>),
    Gone,
    /// Could not be read, so it stays locked.
    NotRead,
}

pub type Finder = Arc<dyn Fn(&Record) -> Found + Send + Sync>;

/// How often each happened to a placeholder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unlocked {
    pub text: usize,
    pub gone: usize,
    pub still_locked: usize,
}

enum Message {
    Record(u64, Arc<Record>),
    /// The answer is a run before this one that did not end properly.
    Open(PathBuf, Limits, async_channel::Sender<Option<Unclean>>),
    /// The answer is the number of the next record.
    Flush(Sender<u64>),
    Unlock(Finder, Sender<io::Result<Unlocked>>),
    Delete(Sender<io::Result<()>>),
    End(Sender<()>),
}

/// One record in memory, with its number in this run.
pub type Numbered = (u64, Arc<Record>);

/// The `DESCRIPTIONS` among some records, each only once.
#[derive(Default)]
struct Descriptions {
    records: Vec<Numbered>,
    /// Their areas and texts.
    known: HashSet<(String, String)>,
}

impl Descriptions {
    /// Keeps it if it describes the session. Returns whether that was new.
    fn add(&mut self, number: u64, record: &Arc<Record>) -> bool {
        let is_description = DESCRIPTIONS.contains(&(&record.area, &record.message));
        let is_new = is_description && self.known.insert((record.area.clone(), record.text()));
        if is_new {
            self.records.push((number, Arc::clone(record)));
        }
        is_new
    }
}

#[derive(Default)]
struct Recent {
    records: VecDeque<Numbered>,
    /// Those that are not in `records` any more.
    descriptions: Descriptions,
    next: u64,
    /// Records that did not fit into the queue.
    dropped: u64,
    listeners: Vec<async_channel::Sender<()>>,
    /// Goes up when records changed or went away.
    edition: u64,
    path: Option<PathBuf>,
    /// Why nothing is written.
    problem: Option<String>,
    is_full: bool,
    has_ended: bool,
}

pub struct Log {
    sender: SyncSender<Message>,
    recent: Mutex<Recent>,
    /// Whether to keep `trace` too.
    pub is_detailed: AtomicBool,
}

impl Log {
    pub fn new() -> Arc<Self> {
        let (sender, inbox) = sync_channel(QUEUE);
        let log = Arc::new(Self {
            sender,
            recent: Mutex::default(),
            is_detailed: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&log);
        // Without the thread, the records in memory still work.
        let _ = thread::Builder::new().name("vc-log".into()).spawn(move || {
            Writer {
                recent: Box::new(move |change| {
                    if let Some(log) = weak.upgrade() {
                        change(&mut log.recent());
                    }
                }),
                next: 0,
                descriptions: Descriptions::default(),
                described: 0,
                waiting: String::new(),
                open: None,
                has_failed: false,
            }
            .run(&inbox);
        });
        log
    }

    fn recent(&self) -> MutexGuard<'_, Recent> {
        self.recent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(&self, record: Record) {
        let mut recent = self.recent();
        if recent.has_ended {
            return;
        }
        if recent.dropped > 0 {
            let mut lost = Record::new(Level::WARN, None, "app", "records were lost");
            lost.set_field("count", recent.dropped.to_string());
            if self.push(&mut recent, lost) {
                recent.dropped = 0;
            }
        }
        if !self.push(&mut recent, record) {
            recent.dropped += 1;
        }
        recent.tell();
    }

    /// Whether it will be in the file.
    fn push(&self, recent: &mut Recent, record: Record) -> bool {
        let record = Arc::new(record);
        let number = recent.next;
        // While this is locked, so that the order is the same everywhere.
        let message = Message::Record(number, Arc::clone(&record));
        let is_sent = self.sender.try_send(message).is_ok();
        if is_sent {
            recent.next += 1;
            recent.records.push_back((number, record));
            if recent.records.len() > RECENT
                && let Some((number, old)) = recent.records.pop_front()
            {
                recent.descriptions.add(number, &old);
            }
        }
        is_sent
    }

    /// Starts writing to a new file in `folder`, first what there is so far.
    pub fn open(
        &self,
        folder: PathBuf,
        limits: Limits,
    ) -> async_channel::Receiver<Option<Unclean>> {
        let (sender, answer) = async_channel::bounded(1);
        let _ = self.sender.send(Message::Open(folder, limits, sender));
        answer
    }

    /// Waits until everything so far is in the file. Returns the number of the
    /// first record that is not.
    pub fn flush(&self, timeout: Duration) -> Option<u64> {
        let (sender, answer) = channel();
        self.sender.send(Message::Flush(sender)).ok()?;
        answer.recv_timeout(timeout).ok()
    }

    /// Replaces the placeholders in every file. Blocks.
    pub fn unlock(&self, finder: Finder) -> io::Result<Unlocked> {
        self.ask(|answer| Message::Unlock(finder, answer))?
    }

    /// Deletes the other runs, and all records of this one except for the
    /// `DESCRIPTIONS`. Blocks.
    pub fn delete_all(&self) -> io::Result<()> {
        self.ask(Message::Delete)?
    }

    fn ask<T>(&self, message: impl FnOnce(Sender<T>) -> Message) -> io::Result<T> {
        let gone = |_| io::Error::other("the log thread is gone");
        let (sender, answer) = channel();
        let sent = self.sender.send(message(sender));
        sent.map_err(|_| io::Error::other("the log thread is gone"))?;
        answer.recv().map_err(gone)
    }

    /// Nothing is written after `last`.
    pub fn end(&self, last: Record, timeout: Duration) {
        self.add(last);
        self.recent().has_ended = true;
        let (sender, answer) = channel();
        if self.sender.send(Message::End(sender)).is_ok() {
            let _ = answer.recv_timeout(timeout);
        }
    }

    /// The records in memory from number `from` on. These are the newest, and
    /// before them the older `DESCRIPTIONS`.
    pub fn since(&self, from: u64) -> Vec<Numbered> {
        let recent = self.recent();
        let old = recent.descriptions.records.iter();
        let new = old.chain(&recent.records).rev();
        let mut new: Vec<_> = new
            .take_while(|(number, _)| *number >= from)
            .cloned()
            .collect();
        new.reverse();
        new
    }

    /// Goes up when old records changed, so that they have to be read again.
    pub fn edition(&self) -> u64 {
        self.recent().edition
    }

    /// Gets a message after new records, but not one for each.
    pub fn listen(&self) -> async_channel::Receiver<()> {
        let (sender, receiver) = async_channel::bounded(1);
        self.recent().listeners.push(sender);
        receiver
    }

    /// The file of this run.
    pub fn path(&self) -> Option<PathBuf> {
        self.recent().path.clone()
    }

    /// Why nothing is written.
    pub fn problem(&self) -> Option<String> {
        self.recent().problem.clone()
    }

    /// Whether details are left out, because this run is so long.
    pub fn is_full(&self) -> bool {
        self.recent().is_full
    }

    pub fn wants(&self, level: Level) -> bool {
        level <= Level::DEBUG || self.is_detailed.load(Ordering::Relaxed)
    }
}

impl Recent {
    fn tell(&mut self) {
        self.listeners.retain(|listener| {
            // It is full when the last message was not read yet.
            !matches!(
                listener.try_send(()),
                Err(async_channel::TrySendError::Closed(()))
            )
        });
    }

    fn replaced(&mut self) {
        self.edition += 1;
        self.tell();
    }
}

type Change<'a> = &'a mut dyn FnMut(&mut Recent);

/// What the thread has.
struct Writer {
    recent: Box<dyn Fn(Change) + Send>,
    next: u64,
    /// All so far.
    descriptions: Descriptions,
    /// How many of them are in the file.
    described: usize,
    /// Text that is not in the file yet.
    waiting: String,
    /// `None` until the app is known to be the only one.
    open: Option<Open>,
    /// There is no file, so nothing must wait for it.
    has_failed: bool,
}

struct Open {
    folder: PathBuf,
    path: PathBuf,
    file: File,
    size: u64,
    limits: Limits,
    /// The size at which to look at the limits again.
    check_at: u64,
    is_full: bool,
    has_problem: bool,
}

impl Writer {
    fn run(mut self, inbox: &Receiver<Message>) {
        while let Ok(message) = inbox.recv() {
            let mut next = Some(message);
            while let Some(message) = next.take() {
                match message {
                    Message::Record(number, record) => self.add(number, &record),
                    Message::Open(folder, limits, answer) => {
                        let _ = answer.try_send(self.open(&folder, limits));
                    }
                    Message::Flush(answer) => {
                        self.write();
                        let _ = answer.send(self.next);
                    }
                    Message::Unlock(finder, answer) => {
                        let _ = answer.send(self.unlock(&finder));
                    }
                    Message::Delete(answer) => {
                        let _ = answer.send(self.delete_all());
                    }
                    Message::End(answer) => {
                        self.write();
                        let _ = answer.send(());
                        return;
                    }
                }
                if self.waiting.len() < 64 * 1024 {
                    next = inbox.try_recv().ok();
                }
            }
            self.write();
        }
    }

    fn change(&self, mut change: impl FnMut(&mut Recent)) {
        (self.recent)(&mut change);
    }

    fn add(&mut self, number: u64, record: &Arc<Record>) {
        self.next = number + 1;
        let is_new = self.descriptions.add(number, record);
        if self.has_failed {
            return;
        }
        let is_full = self.open.as_ref().is_some_and(|open| open.is_full);
        if !is_full || is_new || record.level <= Level::INFO {
            self.waiting.push_str(&record.to_string());
        }
    }

    fn write(&mut self) {
        let Some(open) = &mut self.open else { return };
        if self.waiting.is_empty() {
            return;
        }
        let result = open.append(&self.waiting);
        self.waiting.clear();
        let descriptions = &self.descriptions.records;
        if result.is_ok() {
            self.described = descriptions.len();
        } else {
            // A report needs them if writing works again.
            let missing = descriptions[self.described..].iter();
            self.waiting
                .extend(missing.map(|(_, record)| record.to_string()));
        }
        let had_problem = open.has_problem;
        open.has_problem = result.is_err();
        let mut became_full = false;
        if open.size >= open.check_at {
            became_full = open.keep_limits();
        }
        if had_problem != result.is_err() {
            let problem = result.err().map(|error| error.to_string());
            self.change(|recent| recent.problem.clone_from(&problem));
        }
        if became_full {
            self.change(|recent| recent.is_full = true);
            let record = Record::new(
                Level::WARN,
                None,
                "app",
                "this run is very long, so details are left out from here on",
            );
            self.waiting.push_str(&record.to_string());
            self.write();
        }
    }

    fn open(&mut self, folder: &Path, limits: Limits) -> Option<Unclean> {
        let unclean = runs(folder)
            .ok()
            .and_then(|runs| runs.into_iter().next())
            .filter(|run| !run.has_ended && !run.is_running)
            .map(|run| Unclean {
                last_entry: last_entry(&run.path).ok().flatten(),
                path: run.path,
            });
        match Open::new(folder, limits) {
            Ok(mut open) => {
                open.keep_limits();
                self.change(|recent| recent.path = Some(open.path.clone()));
                self.open = Some(open);
                self.has_failed = false;
                self.write();
            }
            Err(error) => {
                self.waiting = String::new();
                self.has_failed = true;
                self.change(|recent| recent.problem = Some(error.to_string()));
            }
        }
        unclean
    }

    fn unlock(&mut self, finder: &Finder) -> io::Result<Unlocked> {
        self.write();
        let mut count = Unlocked::default();
        let mut result = Ok(());
        if let Some(open) = &mut self.open {
            for run in runs(&open.folder)? {
                let is_ours = run.path == open.path;
                if run.is_running && !is_ours {
                    continue;
                }
                // The others can still work.
                match unlock_file(&run.path, finder, &mut count) {
                    Ok(Some(file)) if is_ours => {
                        open.size = file.metadata()?.len();
                        open.file = file;
                    }
                    Ok(_) => {}
                    Err(error) => result = Err(error),
                }
            }
            open.keep_limits();
        }
        self.change(|recent| {
            for (_, record) in &mut recent.records {
                if is_locked(record)
                    && let Some(new) = unlocked(record, finder)
                {
                    *record = Arc::new(new);
                }
            }
            recent.replaced();
        });
        result.map(|()| count)
    }

    fn delete_all(&mut self) -> io::Result<()> {
        let descriptions = self.descriptions.records.iter();
        self.waiting = descriptions.map(|(_, record)| record.to_string()).collect();
        self.change(|recent| {
            recent.records = self.descriptions.records.iter().cloned().collect();
            recent.descriptions = Descriptions::default();
            recent.is_full = false;
            recent.replaced();
        });
        let Some(open) = &mut self.open else {
            return Ok(());
        };
        open.file.set_len(0)?;
        self.described = 0;
        open.size = 0;
        open.is_full = false;
        open.check_at = CHECK_EVERY.min(open.limits.bytes);
        let (folder, path) = (open.folder.clone(), open.path.clone());
        // A crash must not leave the file without them.
        self.write();
        for run in runs(&folder)? {
            if run.path != path && !run.is_running {
                fs::remove_file(run.path)?;
            }
        }
        Ok(())
    }
}

impl Open {
    fn new(folder: &Path, limits: Limits) -> io::Result<Self> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        let name = Time::now().for_file_name();
        for number in 1.. {
            let name = match number {
                1 => format!("{name}.log"),
                _ => format!("{name}-{number}.log"),
            };
            let path = folder.join(name);
            let file = match new_file(&path) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                file => file?,
            };
            return Ok(Self {
                folder: folder.into(),
                path,
                file,
                size: 0,
                limits,
                check_at: CHECK_EVERY.min(limits.bytes),
                is_full: false,
                has_problem: false,
            });
        }
        unreachable!("it returns at the first free number")
    }

    fn append(&mut self, text: &str) -> io::Result<()> {
        match self.file.write_all(text.as_bytes()) {
            Ok(()) => {
                self.size += text.len() as u64;
                Ok(())
            }
            Err(error) => {
                // Half an entry would be hard to read.
                let _ = self.file.set_len(self.size);
                Err(error)
            }
        }
    }

    /// Deletes the oldest runs if there is too much. Returns whether this run
    /// alone has just become too much.
    fn keep_limits(&mut self) -> bool {
        self.check_at = self.size + CHECK_EVERY.min(self.limits.bytes / 10 + 1);
        let mut bytes = self.size;
        let mut count = 1;
        // Newest first.
        for run in runs(&self.folder).unwrap_or_default() {
            if run.path == self.path || run.is_running {
                continue;
            }
            count += 1;
            bytes += run.size;
            if (count > self.limits.runs || bytes > self.limits.bytes)
                && let Err(error) = fs::remove_file(&run.path)
            {
                tracing::warn!("could not delete an old log: {error}");
            }
        }
        let was_full = self.is_full;
        self.is_full |= self.size >= self.limits.bytes;
        self.is_full && !was_full
    }
}

/// Fails if it exists. It stays locked while the app runs, which tells other
/// copies of the app, for example in another session, to leave it alone.
fn new_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .append(true)
        .read(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    // Some network file systems cannot do it.
    let _ = file.try_lock();
    Ok(file)
}

/// The file of one run of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub path: PathBuf,
    pub start: Time,
    pub size: u64,
    /// Whether the app ended properly.
    pub has_ended: bool,
    /// Whether it still writes to it.
    pub is_running: bool,
}

/// A run that did not end properly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unclean {
    pub path: PathBuf,
    /// The time of the last entry, so it ended then or later.
    pub last_entry: Option<Time>,
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    StillRunning,
    Proper,
    /// The app crashed or was killed, or the computer went off.
    Missing,
}

/// Ask before reading the file. Otherwise the run can end in between.
pub fn end_of(path: &Path) -> io::Result<End> {
    let mut file = File::open(path)?;
    Ok(if is_running(&file) {
        End::StillRunning
    } else if has_ended(&mut file)? {
        End::Proper
    } else {
        End::Missing
    })
}

/// Every run that is kept, newest first.
pub fn runs(folder: &Path) -> io::Result<Vec<Run>> {
    let mut runs = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let start = start_of(&path);
        let (Some(start), Ok(mut file)) = (start, File::open(&path)) else {
            continue;
        };
        runs.push(Run {
            start,
            size: file.metadata()?.len(),
            has_ended: has_ended(&mut file).unwrap_or(false),
            is_running: is_running(&file),
            path,
        });
    }
    // The name decides between two that started in the same second.
    runs.sort_by(|a, b| {
        let key = |run: &Run| (run.start, run.path.as_os_str().len(), run.path.clone());
        key(b).cmp(&key(a))
    });
    Ok(runs)
}

/// When a run started, which is in the name of its file.
pub fn start_of(path: &Path) -> Option<Time> {
    let name = path.file_name()?.to_str()?.strip_suffix(".log")?;
    let (date, time) = name.split_once('T')?;
    let time = time.split('Z').next()?.replace('-', ":");
    Time::parse(&format!("{date}T{time}.000Z"))
}

fn is_running(file: &File) -> bool {
    matches!(file.try_lock_shared(), Err(fs::TryLockError::WouldBlock))
}

fn last_bytes(file: &mut File, count: u64) -> io::Result<String> {
    let size = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(size.saturating_sub(count)))?;
    let mut end = Vec::new();
    file.read_to_end(&mut end)?;
    Ok(String::from_utf8_lossy(&end).into_owned())
}

/// The last entry can have many lines, such as those of a panic.
fn last_entry(path: &Path) -> io::Result<Option<Time>> {
    let end = last_bytes(&mut File::open(path)?, 256 * 1024)?;
    let last = end.lines().rev().find_map(Record::parse_line);
    Ok(last.map(|record| record.time))
}

fn has_ended(file: &mut File) -> io::Result<bool> {
    let end = last_bytes(file, 1000)?;
    let last = end.lines().next_back().and_then(Record::parse_line);
    Ok(last.is_some_and(|record| record.area == "app" && record.message == SESSION_ENDED))
}

pub fn is_locked(record: &Record) -> bool {
    record.area == QEMU && record.message == LOCKED
}

/// `None` if it stays locked.
fn unlocked(record: &Record, finder: &Finder) -> Option<Record> {
    let mut new = record.clone();
    match finder(record) {
        Found::Text(lines) => {
            new.message = UNLOCKED.into();
            new.set_field("lines", lines.len().to_string());
            new.lines = lines
                .iter()
                .map(|line| super::record::printable(line))
                .collect();
        }
        Found::Gone => new.message = GONE.into(),
        Found::NotRead => return None,
    }
    Some(new)
}

/// Writes a new version next to the file, and only then puts it in its place,
/// so that a crash or a full disk leaves the old one whole. Returns the new
/// file if anything changed.
fn unlock_file(path: &Path, finder: &Finder, count: &mut Unlocked) -> io::Result<Option<File>> {
    let old = String::from_utf8_lossy(&fs::read(path)?).into_owned();
    let mut text = String::with_capacity(old.len());
    let mut has_changed = false;
    for line in old.split_inclusive('\n') {
        let place = Record::parse_line(line.trim_end_matches('\n')).filter(is_locked);
        let Some(place) = place else {
            text.push_str(line);
            continue;
        };
        match unlocked(&place, finder) {
            Some(new) => {
                has_changed = true;
                if new.message == GONE {
                    count.gone += 1;
                } else {
                    count.text += 1;
                }
                text.push_str(&new.to_string());
            }
            None => {
                count.still_locked += 1;
                text.push_str(line);
            }
        }
    }
    if !has_changed {
        return Ok(None);
    }
    let new_path = path.with_extension("new");
    let _ = fs::remove_file(&new_path);
    let write = || {
        let mut file = new_file(&new_path)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&new_path, path)?;
        Ok(Some(file))
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&new_path);
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(10);

    pub struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("vc-log-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// A run from before.
        fn add(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, text).unwrap();
            path
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn info(text: &str) -> Record {
        Record::new(Level::INFO, None, "app", text)
    }

    fn open(folder: &TestFolder, limits: Limits) -> (Arc<Log>, Option<Unclean>) {
        let log = Log::new();
        let unclean = log.open(folder.0.clone(), limits).recv_blocking().unwrap();
        (log, unclean)
    }

    fn read(path: &Path) -> Vec<Record> {
        Record::parse_all(&fs::read_to_string(path).unwrap())
    }

    fn messages(records: &[Record]) -> Vec<&str> {
        records
            .iter()
            .map(|record| record.message.as_str())
            .collect()
    }

    const ENDED: &str = "2026-01-01T00:00:00.000Z INFO  - app: session ended by=user\n";

    #[test]
    fn a_run_is_in_a_private_file_from_the_start() {
        let folder = TestFolder::new("private");
        let log = Log::new();
        log.add(info("before it is open"));
        let opened = log.open(folder.0.join("logs"), Limits::default());
        assert_eq!(opened.recv_blocking().unwrap(), None);
        log.add(info("after"));
        assert_eq!(log.flush(PATIENCE), Some(2));

        let path = log.path().unwrap();
        assert_eq!(messages(&read(&path)), ["before it is open", "after"]);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    #[test]
    fn a_run_that_did_not_end_properly_is_noticed_once() {
        let folder = TestFolder::new("unclean");
        let (first, unclean) = open(&folder, Limits::default());
        assert_eq!(unclean, None);
        first.add(info("hello"));
        first.flush(PATIENCE);

        // Another copy of the app must not think that this one crashed.
        assert_eq!(open(&folder, Limits::default()).1, None);
        for name in folder.names() {
            fs::remove_file(folder.0.join(name)).unwrap();
        }

        let crashed = folder.add(
            "2026-01-01T00-00-00Z.log",
            "2026-01-01T00:00:00.000Z INFO  - app: hello\n\
             2026-01-01T00:00:07.000Z ERROR - app: panic: no\n    1: main\n",
        );
        assert_eq!(end_of(&crashed).unwrap(), End::Missing);
        let (second, unclean) = open(&folder, Limits::default());
        let last_entry = Time::parse("2026-01-01T00:00:07.000Z");
        assert_eq!(
            unclean,
            Some(Unclean {
                path: crashed,
                last_entry
            })
        );
        let path = second.path().unwrap();
        assert_eq!(end_of(&path).unwrap(), End::StillRunning);
        second.end(info(SESSION_ENDED), PATIENCE);
        second.add(info("too late"));
        drop(second);
        // Its thread closes the file a moment later.
        while runs(&folder.0).unwrap()[0].is_running {
            thread::yield_now();
        }
        assert_eq!(end_of(&path).unwrap(), End::Proper);
        assert_eq!(open(&folder, Limits::default()).1, None);
    }

    #[test]
    fn the_oldest_runs_go_first() {
        let folder = TestFolder::new("limits");
        for day in 1..=5 {
            folder.add(&format!("2026-01-0{day}T00-00-00Z.log"), ENDED);
        }
        folder.add("notes.txt", "not ours");
        let limits = Limits {
            runs: 4,
            bytes: 1_000_000,
        };
        let (log, _) = open(&folder, limits);
        let names = folder.names();
        assert_eq!(names.len(), 5);
        assert_eq!(names[0], "2026-01-03T00-00-00Z.log");

        // While the app runs, the size counts too.
        for _ in 0..990 {
            log.add(info(&"x".repeat(1000)));
        }
        log.flush(PATIENCE);
        let limits = Limits {
            runs: 4,
            bytes: 1800,
        };
        folder.add("2026-01-06T00-00-00Z.log", &ENDED.repeat(30));
        let (log, _) = open(&folder, limits);
        log.add(info("new"));
        log.flush(PATIENCE);
        let old = folder.names();
        let old = old.iter().filter(|name| name.starts_with("2026-01"));
        assert_eq!(old.collect::<Vec<_>>(), ["2026-01-06T00-00-00Z.log"]);
    }

    #[test]
    fn a_run_that_reaches_the_limit_leaves_out_details() {
        let folder = TestFolder::new("full");
        let limits = Limits {
            runs: 10,
            bytes: 5000,
        };
        let (log, _) = open(&folder, limits);
        for number in 0..60 {
            log.add(info(&format!("{number} {}", "x".repeat(100))));
        }
        log.flush(PATIENCE);
        assert!(log.is_full());
        log.add(Record::new(Level::DEBUG, None, "app", "a detail"));
        log.add(info("a step"));
        log.flush(PATIENCE);
        let records = read(&log.path().unwrap());
        assert_eq!(records.len(), 62, "nothing is cut");
        assert_eq!(records.last().unwrap().message, "a step");
    }

    /// Descriptions of a session, as the app writes them.
    const DESCRIBED: &str = r#"2026-12-24T10:00:00.000Z INFO  - app: started version=0.1.0 pid=4242
2026-12-24T10:00:00.100Z INFO  - first_run: checked status=Ok name="libvirt service"
2026-12-24T10:00:00.200Z INFO  - libvirt: connected uri=qemu:///system libvirt=12.0.0
2026-12-24T10:00:00.300Z DEBUG - libvirt: VM found vm=puffin title="Puffin Title" os=http://microsoft.com/win/11
2026-12-24T10:00:00.300Z DEBUG - libvirt: VM hardware vm=puffin vcpus=2
2026-12-24T10:00:00.300Z DEBUG - libvirt: VM names vm=puffin names="host:walrus-nas"
2026-12-24T10:00:00.400Z DEBUG - libvirt: network found name=marmot-net kind=nat
2026-12-24T10:00:00.400Z DEBUG - libvirt: pool found name=otter-pool kind=dir
"#;

    fn add_described(log: &Log) -> Vec<Record> {
        let described = Record::parse_all(DESCRIBED);
        assert_eq!(described.len(), 8);
        described.iter().for_each(|record| log.add(record.clone()));
        described
    }

    /// A report must hide all names in it.
    fn check_report(records: Vec<Record>) {
        let mut records: Vec<_> = records.into_iter().map(Arc::new).collect();
        records.push(Arc::new(info(
            "“Puffin Title”: network 'marmot-net' is not active, no otter-pool on walrus-nas",
        )));
        assert_eq!(super::super::report::process_id(&records), Some(4242));
        let now = Time::now();
        let end = End::StillRunning;
        let report = super::super::report::text(&records, &[], true, now, end, None);
        for name in ["uffin", "marmot", "otter", "walrus"] {
            assert!(!report.contains(name), "{name} is in {report}");
        }
        let expected = [
            "version: 0.1.0",
            "libvirt: 12.0.0",
            "Checks of this",
            "win11-1",
        ];
        for text in expected {
            assert!(report.contains(text), "{text} is not in {report}");
        }
    }

    #[test]
    fn a_very_long_run_still_says_what_names_are_of() {
        let folder = TestFolder::new("full-names");
        let limits = Limits {
            runs: 10,
            bytes: 1000,
        };
        let (log, _) = open(&folder, limits);
        log.add(info(&"x".repeat(1000)));
        log.flush(PATIENCE);
        assert!(log.is_full());
        let described = add_described(&log);
        // After a new connection.
        add_described(&log);
        log.flush(PATIENCE);
        let records = read(&log.path().unwrap());
        assert_eq!(records[2..10], described);
        let is_detail = |record: &&Record| record.level == Level::DEBUG;
        assert_eq!(records.iter().filter(is_detail).count(), 5, "only once");
        check_report(records);
    }

    #[test]
    fn without_a_folder_the_app_goes_on() {
        let folder = TestFolder::new("broken");
        let file = folder.add("file", "");
        let log = Log::new();
        log.open(file, Limits::default()).recv_blocking().unwrap();
        log.add(info("still here"));
        log.flush(PATIENCE);
        assert!(log.problem().is_some());
        assert_eq!(log.since(0).len(), 1);
    }

    fn writer() -> Writer {
        Writer {
            recent: Box::new(|_| {}),
            next: 0,
            descriptions: Descriptions::default(),
            described: 0,
            waiting: String::new(),
            open: None,
            has_failed: false,
        }
    }

    #[test]
    fn without_a_folder_nothing_waits_for_the_file() {
        let folder = TestFolder::new("no-wait");
        let file = folder.add("file", "");
        let mut writer = writer();
        writer.add(0, &Arc::new(info("before")));
        assert!(!writer.waiting.is_empty());
        writer.open(&file, Limits::default());
        writer.add(1, &Arc::new(info("after")));
        assert_eq!(writer.waiting, "");
        assert_eq!(writer.next, 2);
    }

    #[test]
    fn a_long_run_without_a_file_still_says_what_names_are_of() {
        let folder = TestFolder::new("memory-names");
        let file = folder.add("file", "");
        let log = Log::new();
        log.open(file, Limits::default()).recv_blocking().unwrap();
        let described = add_described(&log);
        let fill = || {
            for number in 0..RECENT {
                log.add(info(&format!("n {number}")));
                // So that the queue is never full.
                if number % 1000 == 0 {
                    log.flush(PATIENCE);
                }
            }
        };
        let records = || -> Vec<_> {
            let records = log.since(0).into_iter();
            records.map(|(_, record)| (*record).clone()).collect()
        };
        fill();
        // After a new connection.
        add_described(&log);
        fill();
        let long = records();
        assert_eq!(long.len(), described.len() + RECENT, "only once");
        assert_eq!(long[..described.len()], described);
        check_report(long);

        log.delete_all().unwrap();
        assert_eq!(records(), described);
        fill();
        check_report(records());
    }

    #[test]
    fn descriptions_are_written_when_the_disk_has_room_again() {
        let folder = TestFolder::new("room");
        let mut writer = writer();
        writer.open(&folder.0, Limits::default());
        let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let file = std::mem::replace(&mut writer.open.as_mut().unwrap().file, full);
        let described = Record::parse_all(DESCRIBED);
        for (number, record) in (0..).zip(&described) {
            writer.add(number, &Arc::new(record.clone()));
            writer.add(100 + number, &Arc::new(info("lost")));
            writer.write();
        }
        let open = writer.open.as_mut().unwrap();
        assert!(open.has_problem);
        open.file = file;
        writer.add(200, &Arc::new(info("new")));
        writer.write();
        writer.add(201, &Arc::new(info("newer")));
        writer.write();
        let records = read(&writer.open.as_ref().unwrap().path);
        assert_eq!(records[..described.len()], described);
        assert_eq!(messages(&records[described.len()..]), ["new", "newer"]);
    }

    #[test]
    fn listeners_hear_of_new_records() {
        let log = Log::new();
        let listener = log.listen();
        log.add(info("one"));
        log.add(info("two"));
        assert!(listener.try_recv().is_ok());
        assert!(listener.try_recv().is_err(), "one message for both");
        assert_eq!(log.since(1).len(), 1);
    }

    fn locked(vm: &str) -> Record {
        let mut record = Record::new(Level::INFO, None, QEMU, LOCKED);
        record.set_field("vm", vm.into());
        record
    }

    #[test]
    fn one_unlock_fills_every_file() {
        let folder = TestFolder::new("unlock");
        let old = folder.add(
            "2026-01-01T00-00-00Z.log",
            &format!("{}{}{}{ENDED}", info("a=b"), locked("web"), locked("gone")),
        );
        let other = folder.add(
            "2026-01-02T00-00-00Z.log",
            &format!("{}{ENDED}", locked("mail")),
        );
        let (log, _) = open(&folder, Limits::default());
        log.add(locked("web"));
        log.add(locked("secret"));

        let finder: Finder = Arc::new(|record| match record.field("vm") {
            Some("gone") => Found::Gone,
            Some("secret") => Found::NotRead,
            Some(vm) => Found::Text(vec![format!("{vm} says hi"), "bye".into()]),
            None => Found::NotRead,
        });
        // Records from other threads arrive meanwhile.
        let count = thread::scope(|scope| {
            scope.spawn(|| (0..500).for_each(|number| log.add(info(&format!("n {number}")))));
            log.unlock(finder).unwrap()
        });
        assert_eq!(
            count,
            Unlocked {
                text: 3,
                gone: 1,
                still_locked: 1
            }
        );
        log.flush(PATIENCE);

        let records = read(&old);
        assert_eq!(
            messages(&records),
            ["a=b", UNLOCKED, GONE, SESSION_ENDED],
            "the rest is unchanged"
        );
        assert_eq!(records[1].lines, ["web says hi", "bye"]);
        assert_eq!(records[1].field("lines"), Some("2"));
        assert_eq!(read(&other)[0].lines[0], "mail says hi");

        let records = read(&log.path().unwrap());
        assert_eq!(messages(&records[..2]), [UNLOCKED, LOCKED]);
        let numbers: Vec<_> = records[2..].iter().map(|record| &record.message).collect();
        let expected: Vec<_> = (0..500).map(|number| format!("n {number}")).collect();
        assert_eq!(numbers, expected.iter().collect::<Vec<_>>());
        assert_eq!(log.since(0)[0].1.message, UNLOCKED);
        assert_eq!(folder.names().len(), 3, "nothing is left behind");
        assert!(runs(&folder.0).unwrap()[0].is_running);
    }

    #[test]
    fn a_failure_leaves_the_file_whole() {
        let folder = TestFolder::new("whole");
        let path = folder.add("2026-01-01T00-00-00Z.log", &locked("web").to_string());
        let before = fs::read(&path).unwrap();
        // Something else has the name of the new file.
        fs::create_dir(path.with_extension("new")).unwrap();
        let finder: Finder = Arc::new(|_| Found::Text(vec!["text".into()]));
        assert!(unlock_file(&path, &finder, &mut Unlocked::default()).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn deleting_leaves_only_this_run() {
        let folder = TestFolder::new("delete");
        folder.add("2026-01-01T00-00-00Z.log", ENDED);
        let (log, _) = open(&folder, Limits::default());
        log.add(info("old"));
        log.delete_all().unwrap();
        log.add(info("new"));
        log.flush(PATIENCE);
        assert_eq!(folder.names().len(), 1);
        assert_eq!(messages(&read(&log.path().unwrap())), ["new"]);
        assert_eq!(log.since(0).len(), 1);
    }

    #[test]
    fn deleting_keeps_what_describes_this_session() {
        let folder = TestFolder::new("delete-described");
        let (log, _) = open(&folder, Limits::default());
        let described = add_described(&log);
        log.add(info("old"));
        // After a new connection.
        add_described(&log);
        // The second time, there is nothing but them.
        for _ in 0..2 {
            log.delete_all().unwrap();
            assert_eq!(read(&log.path().unwrap()), described);
            let recent = log.since(0).into_iter();
            let recent: Vec<_> = recent.map(|(_, record)| (*record).clone()).collect();
            assert_eq!(recent, described);
        }
        log.add(info("new"));
        let next = log.flush(PATIENCE).unwrap();
        assert!(log.since(next).is_empty(), "the numbers go on");
        let records = read(&log.path().unwrap());
        assert_eq!(records.last().unwrap().message, "new");
        check_report(records);
    }
}
