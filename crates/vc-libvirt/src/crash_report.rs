// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds what systemd kept about a crash of the app (planning/07-logging.md,
//! section 6.1). No panic hook sees a crash in a C library, but
//! `systemd-coredump` does. Its `coredumpctl` shows users their own crashes
//! without the administrator's password.

use std::env;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use gettextrs::gettext;
use virtual_commando_core::job::CancelToken;
use virtual_commando_core::{ErrorDetail, ErrorKind, Time, VcError};

use crate::command;

/// The name of our program. The process name is no help, because the kernel
/// cuts it to 15 characters.
const PROGRAM: &str = "virtual-commando";
/// How long to wait for the journal. It can be on a slow disk.
const PATIENCE: Duration = Duration::from_secs(15);
/// How much of a memory dump to pass on at once.
const CHUNK: usize = 256 * 1024;
/// How often to look whether the user cancelled.
const CHECK_EVERY: Duration = Duration::from_millis(100);

/// The program that asks systemd.
#[derive(Clone, Debug)]
pub struct Coredumpctl {
    program: PathBuf,
    patience: Duration,
}

/// What came of looking for a crash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Search {
    Found(Crash),
    /// systemd has no crash of that session, or has already deleted it.
    Nothing,
    NotInstalled,
    TooSlow,
    /// Something else went wrong, which this text says.
    Failed(String),
}

/// What a report may have of a crash. The rest of what systemd knows is
/// private, such as the name of the computer and the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    /// Such as "11 (SEGV)".
    pub signal: String,
    /// In whole seconds.
    pub time: Time,
    /// The package with its version. Only some distributions have it.
    pub package: Option<String>,
    /// The libraries with their versions, and the stack of each thread.
    pub stack: Vec<String>,
    pub dump: Dump,
    /// What finds this crash again.
    matches: Vec<String>,
}

/// What became of the memory of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dump {
    Kept {
        /// Such as "20.3M", which is compressed.
        size: Option<String>,
        /// Whether the system only kept the start.
        is_cut: bool,
    },
    /// systemd deletes old ones.
    Deleted,
    NotReadable,
    /// It was too large, or the system never keeps them.
    NotKept,
}

impl Default for Coredumpctl {
    fn default() -> Self {
        Self::new("coredumpctl", PATIENCE)
    }
}

impl Coredumpctl {
    pub fn new(program: impl Into<PathBuf>, patience: Duration) -> Self {
        Self {
            program: program.into(),
            patience,
        }
    }

    fn is_installed(&self) -> bool {
        let folders = env::var_os("PATH").unwrap_or_default();
        // An absolute path replaces the folder.
        env::split_paths(&folders).any(|folder| folder.join(&self.program).is_file())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        // For the times and the messages.
        command.env("TZ", "UTC").env("LC_ALL", "C");
        command
    }

    /// Looks for the crash of the process `pid`, which started at `start`. The
    /// next session began at `next`, if there was one. Blocks.
    pub fn find(&self, pid: u32, start: Time, next: Option<Time>) -> Search {
        let search = self.search(pid, start, next);
        match &search {
            Search::Found(crash) => {
                tracing::info!(signal = crash.signal, dump = ?crash.dump, "crash report found");
            }
            other => tracing::info!(result = ?other, "no crash report found"),
        }
        search
    }

    fn search(&self, pid: u32, start: Time, next: Option<Time>) -> Search {
        if !self.is_installed() {
            return Search::NotInstalled;
        }
        let mut command = self.command();
        command.args(["--no-pager", "info", &pid.to_string()]);
        let output = match command::output_within(&mut command, self.patience) {
            Ok(output) => output,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => return Search::TooSlow,
            Err(error) => return Search::Failed(error.to_string()),
        };
        let errors = String::from_utf8_lossy(&output.stderr);
        if errors.contains("No coredumps found") {
            return Search::Nothing;
        }
        if !output.status.success() {
            return Search::Failed(errors.trim().into());
        }
        // Another session can have had the same number, such as after a
        // restart of the computer.
        let start = Time(start.0.div_euclid(1000) * 1000);
        parse(&String::from_utf8_lossy(&output.stdout))
            .into_iter()
            .find(|crash| crash.time >= start && next.is_none_or(|next| crash.time <= next))
            .map_or(Search::Nothing, Search::Found)
    }

    /// Passes the whole memory of the app to `write`, piece by piece. Blocks.
    /// It has everything that was in there, so only do this when the user asked
    /// for it.
    pub fn read_dump(
        &self,
        crash: &Crash,
        cancel: &CancelToken,
        mut write: impl FnMut(&[u8]) -> Result<(), VcError>,
    ) -> Result<(), VcError> {
        let failed = |message: String, code: &str| {
            let text = if message.contains("No such file") || message.contains("No match found") {
                gettext("The system has already deleted the memory dump.")
            } else {
                gettext("The system did not hand out the memory dump.")
            };
            VcError::new(ErrorKind::Failed, text).with_detail(ErrorDetail {
                message,
                source: "coredumpctl".into(),
                code: code.into(),
            })
        };
        let mut command = self.command();
        command.arg("dump");
        // The log does without the rest of the arguments.
        command::started(&command);
        let start = Instant::now();
        let mut process = command
            .args(&crash.matches)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                command::ended(&command, start, None, &error.to_string());
                failed(error.to_string(), "start")
            })?;
        let errors = command::read(process.stderr.take());
        let chunks = chunks(process.stdout.take());
        let result = (|| {
            loop {
                cancel.check()?;
                match chunks.recv_timeout(CHECK_EVERY) {
                    Ok(Ok(chunk)) => write(&chunk)?,
                    Ok(Err(error)) => return Err(failed(error.to_string(), "read")),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            command::wait_until(&mut process, || cancel.is_cancelled())
                .map_err(|error| failed(error.to_string(), "wait"))?
                .ok_or_else(VcError::cancelled)
        })();
        if result.is_err() {
            command::stop(&mut process);
        }
        let errors = errors.recv_timeout(CHECK_EVERY).unwrap_or_default();
        let mut errors = without_details(&String::from_utf8_lossy(&errors));
        if let Err(error) = &result {
            // It did not end by itself.
            errors = format!("stopped: {}", error.summary());
        }
        let code = result.as_ref().ok().and_then(|status| status.code());
        command::ended(&command, start, code, &errors);
        if !result?.success() {
            let code = code.map_or_else(|| "signal".into(), |code| code.to_string());
            return Err(failed(errors, &code));
        }
        Ok(())
    }
}

/// Reads on a thread of its own, so that a program that hangs can be stopped.
/// It waits when nobody takes them.
fn chunks(output: Option<impl Read + Send + 'static>) -> Receiver<io::Result<Vec<u8>>> {
    let (sender, receiver) = sync_channel(4);
    thread::spawn(move || {
        let Some(mut output) = output else { return };
        loop {
            let mut chunk = Vec::with_capacity(CHUNK);
            let read = (&mut output).take(CHUNK as u64).read_to_end(&mut chunk);
            let is_end = !matches!(read, Ok(count) if count > 0);
            if matches!(read, Ok(0)) || sender.send(read.map(|_| chunk)).is_err() || is_end {
                return;
            }
        }
    });
    receiver
}

/// `coredumpctl dump` also prints all that `info` does, with private details.
/// All of its lines start with a space, and messages do not.
fn without_details(errors: &str) -> String {
    let lines = errors.lines();
    let messages: Vec<_> = lines.filter(|line| !line.starts_with(' ')).collect();
    messages.join("\n").trim().into()
}

/// Reads what `coredumpctl info` prints, with the oldest crash first. Crashes
/// of other programs are left out.
fn parse(output: &str) -> Vec<Crash> {
    let mut entries: Vec<Vec<(&str, &str)>> = Vec::new();
    for line in output.lines() {
        // The names end at the same column. Further lines of a message are
        // indented as far as its first one.
        let field = line
            .split_at_checked(16)
            .and_then(|(name, value)| Some((name.strip_suffix(": ")?.trim(), value)));
        match (field, entries.last_mut()) {
            (Some(field @ ("PID", _)), _) => entries.push(vec![field]),
            (Some(field), Some(entry)) => entry.push(field),
            (None, Some(entry)) => entry.push(("", line.trim())),
            (_, None) => {}
        }
    }
    entries.iter().filter_map(|entry| crash(entry)).collect()
}

fn crash(entry: &[(&str, &str)]) -> Option<Crash> {
    let field = |name: &str| {
        let field = entry.iter().find(|(key, _)| *key == name);
        field.map(|(_, value)| value.trim())
    };
    let program = field("Executable")?;
    // The kernel adds this after an update of the package.
    let path = program.strip_suffix(" (deleted)").unwrap_or(program);
    if path.rsplit('/').next() != Some(PROGRAM) {
        return None;
    }
    let pid = field("PID")?.split(' ').next()?;
    let mut matches = vec![
        format!("COREDUMP_PID={pid}"),
        format!("COREDUMP_EXE={program}"),
    ];
    // Process numbers start again when the computer does.
    matches.extend(field("Boot ID").map(|boot| format!("_BOOT_ID={boot}")));

    let message = entry.iter().position(|(key, _)| *key == "Message");
    // Its first line only has the numbers of the process and the user.
    let stack = message.map_or(&[][..], |message| &entry[message + 1..]);
    let is_empty = |line: &&(&str, &str)| line.1.is_empty();
    let start = stack.iter().take_while(is_empty).count();
    let end = stack.iter().rev().take_while(is_empty).count();
    let stack = stack.get(start..stack.len() - end).unwrap_or_default();
    Some(Crash {
        signal: field("Signal")?.into(),
        time: time(field("Timestamp")?)?,
        package: field("Package").map(Into::into),
        stack: stack.iter().map(|(_, line)| (*line).into()).collect(),
        dump: dump(field("Storage"), field("Size on Disk")),
        matches,
    })
}

/// Reads "Wed 2026-12-24 10:00:05 UTC (2h ago)".
fn time(text: &str) -> Option<Time> {
    let mut words = text.split(' ').skip(1);
    let (date, time) = (words.next()?, words.next()?);
    Time::parse(&format!("{date}T{time}.000Z"))
}

fn dump(storage: Option<&str>, size: Option<&str>) -> Dump {
    let storage = storage.unwrap_or("none");
    let state = storage
        .rsplit_once(" (")
        .map_or(storage, |(_, state)| state);
    let kept = |is_cut| Dump::Kept {
        size: size.map(Into::into),
        is_cut,
    };
    match state.trim_end_matches(')') {
        "present" | "journal" => kept(false),
        "truncated" => kept(true),
        "missing" => Dump::Deleted,
        "none" => Dump::NotKept,
        _ => Dump::NotReadable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-24T10:00:00.500Z
    const START: Time = Time(1_798_106_400_500);

    /// The stand-in, which says what each process number does.
    fn tool() -> Coredumpctl {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/coredumpctl.sh");
        Coredumpctl::new(script, Duration::from_secs(30))
    }

    fn found(pid: u32) -> Crash {
        match tool().find(pid, START, None) {
            Search::Found(crash) => crash,
            other => panic!("{other:?}"),
        }
    }

    /// The size of what was read.
    fn read(pid: u32, cancel: &CancelToken) -> Result<usize, VcError> {
        let mut size = 0;
        tool().read_dump(&found(pid), cancel, |chunk| {
            size += chunk.len();
            if pid == 4004 {
                cancel.cancel();
            }
            Ok(())
        })?;
        Ok(size)
    }

    #[test]
    fn it_finds_the_crash_of_that_session() {
        let crash = found(4242);
        assert_eq!(crash.signal, "11 (SEGV)");
        assert_eq!(crash.time.to_string(), "2026-12-24T10:00:05.000Z");
        assert_eq!(crash.package.as_deref(), Some("virtual-commando/0.1.0-1"));
        let size = Some("20.3M".into());
        assert_eq!(
            crash.dump,
            Dump::Kept {
                size,
                is_cut: false
            }
        );
        assert_eq!(crash.stack.len(), 9);
        assert_eq!(
            crash.stack[4],
            "#1  0x000055555555528f main (virtual-commando + 0x128f)"
        );
        assert_eq!(crash.stack[5], "");
        // Only what is needed to find it again is private.
        let shown = Crash {
            matches: vec![],
            ..crash
        };
        let shown = format!("{shown:?}");
        for private in ["1000", "secret", "sams", "b0eb5a", "aae193", "slice"] {
            assert!(!shown.contains(private), "{private}: {shown}");
        }
    }

    #[test]
    fn it_says_why_there_is_nothing() {
        assert_eq!(tool().find(4001, START, None), Search::Nothing);
        // It is older than the session.
        let later = Time(START.0 + 6000);
        assert_eq!(tool().find(4242, later, None), Search::Nothing);
        // It is of a later session, which got the same number.
        let next = Some(Time(START.0 + 2000));
        assert_eq!(tool().find(4242, START, next), Search::Nothing);
        let missing = Coredumpctl::new("no-such-coredumpctl", PATIENCE);
        assert_eq!(missing.find(4242, START, None), Search::NotInstalled);
        let impatient = Coredumpctl {
            patience: Duration::from_millis(300),
            ..tool()
        };
        assert_eq!(impatient.find(4003, START, None), Search::TooSlow);
        let Search::Failed(why) = tool().find(4005, START, None) else {
            panic!("it worked");
        };
        assert!(why.contains("insufficient permissions"));
    }

    #[test]
    fn a_crash_can_be_there_without_its_dump() {
        assert_eq!(found(4002).dump, Dump::Deleted);
        let crash = found(4007);
        assert_eq!((crash.dump, crash.stack), (Dump::NotKept, vec![]));
        let size = Some("1K");
        let state = |state: &str| dump(Some(&format!("/a (b).zst ({state})")), size);
        assert!(matches!(
            state("truncated"),
            Dump::Kept { is_cut: true, .. }
        ));
        assert_eq!(state("inaccessible"), Dump::NotReadable);
        assert!(matches!(dump(Some("journal"), None), Dump::Kept { .. }));
    }

    #[test]
    fn a_dump_is_read_whole_or_fails() {
        let cancel = CancelToken::default();
        assert_eq!(read(4242, &cancel).unwrap(), 1_000_008);
        let error = read(4002, &cancel).unwrap_err();
        assert!(error.summary().contains("already deleted"));
        let detail = error.detail().unwrap();
        assert!(detail.message.starts_with("Cannot access"), "{detail:?}");
        // What was read before that is not enough.
        let error = read(4006, &cancel).unwrap_err();
        assert!(error.detail().unwrap().message.contains("Bad message"));
    }

    #[test]
    fn a_dump_that_hangs_can_be_cancelled() {
        let start = Instant::now();
        let error = read(4004, &CancelToken::default()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
        assert!(start.elapsed() < Duration::from_secs(20));
    }
}
