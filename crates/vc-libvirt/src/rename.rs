// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Changes the names of a VM, and those of its files (doc 03, section 3.4).
//! libvirt cannot rename files, so the app moves them itself and then tells
//! libvirt. Every step can be undone, and a file that something else may need
//! is left alone.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use gettextrs::gettext;
use virt::connect::Connect;
use virt::domain::Domain;
use virt::error::Error;
use virt::sys;
use virtual_commando_core::job::{JobContext, JobStep};
use virtual_commando_core::{
    ErrorDetail, ErrorKind, NewName, RenameFile, VcError, VmId, check_display_name,
    is_internal_name, renamed_file,
};
use virtual_commando_xml::{AppData, DiskSource, DomainDef, Element, SnapshotDef, VolumeDef};

use crate::apply::read_for_edit;
use crate::delete::{Users, source_path, with_volume};
use crate::domain::{has_managed_save, lookup};
use crate::error::from_virt;
use crate::manage::change;
use crate::{command, raw};

fn virt(error: Error) -> VcError {
    from_virt(&error)
}

/// Changes the display name, and stores the rest for `finish`.
pub fn rename(
    connect: &Connect,
    id: &VmId,
    display_name: &str,
    new: Option<NewName>,
) -> Result<(), VcError> {
    check_display_name(display_name)
        .map_err(|problem| VcError::new(ErrorKind::Failed, problem.text()))?;
    if new.as_ref().is_some_and(|new| !is_internal_name(&new.name)) {
        return Err(VcError::internal("not an internal name"));
    }
    change(connect, id, |definition| {
        let new =
            new.filter(|new| !new.files.is_empty() || definition.name() != Some(new.name.as_str()));
        definition.set_title(Some(display_name));
        let mut data = definition.app_data();
        set_pending(&mut data, new);
        definition.set_app_data(&data);
    })
}

fn set_pending(data: &mut AppData, new: Option<NewName>) {
    let (name, file_name, files, keep) = match new {
        Some(new) => {
            let other = (new.file_name != new.name).then_some(new.file_name);
            (Some(new.name), other, new.files, new.keep)
        }
        None => Default::default(),
    };
    data.pending_rename = name;
    data.pending_file_name = file_name;
    data.rename_files = files;
    data.keep_files = keep;
}

fn pending(data: AppData) -> Option<NewName> {
    let name = data.pending_rename?;
    Some(NewName {
        file_name: data.pending_file_name.unwrap_or_else(|| name.clone()),
        name,
        files: data.rename_files,
        keep: data.keep_files,
    })
}

/// The VMs that get their new names just now, by UUID. Two connections can lead
/// to the same VM, and both see the pending name.
static RUNNING: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Running(String);

impl Running {
    fn start(uuid: String) -> Option<Self> {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        if running.contains(&uuid) {
            return None;
        }
        running.push(uuid.clone());
        Some(Self(uuid))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(|uuid| *uuid != self.0);
    }
}

/// What a VM called its files before they moved, and what it calls them now.
#[derive(Clone, Default)]
pub struct Renamed {
    pub paths: HashMap<String, String>,
    /// Disks that go by the name of a volume instead of a path.
    pub volumes: Vec<(DiskSource, DiskSource)>,
}

impl Renamed {
    /// Writes the new names into a definition.
    pub fn replace_in(&self, definition: &mut DomainDef) {
        for mut disk in definition.disks_mut() {
            if let Some(old) = disk.source()
                && let Some((_, new)) = self.volumes.iter().find(|(volume, _)| *volume == old)
            {
                disk.set_source(Some(new));
            }
        }
        replace_paths(definition.element_mut(), &self.paths);
    }

    pub fn replace_source(&self, source: &mut DiskSource) {
        let new = match &*source {
            DiskSource::File(path) => self.paths.get(path).cloned().map(DiskSource::File),
            source => {
                let mut volumes = self.volumes.iter();
                let volume = volumes.find(|(volume, _)| *volume == *source);
                volume.map(|(_, new)| new.clone())
            }
        };
        if let Some(new) = new {
            *source = new;
        }
    }
}

/// The files that got new names since the app started, by the UUIDs of their
/// VMs. Settings that were read before that still have the old names.
static RENAMED: Mutex<Vec<(String, Renamed)>> = Mutex::new(Vec::new());

/// Tells the settings that are open now about it.
pub fn remember(uuid: String, files: Renamed) {
    let mut renamed = RENAMED.lock().unwrap_or_else(PoisonError::into_inner);
    renamed.push((uuid, files));
}

/// Where `renamed_since` starts for a definition that is read after this call.
pub fn renamed_so_far() -> usize {
    let renamed = RENAMED.lock().unwrap_or_else(PoisonError::into_inner);
    renamed.len()
}

/// In the order in which it happened.
pub fn renamed_since(start: usize, uuid: Option<&str>) -> Vec<Renamed> {
    let renamed = RENAMED.lock().unwrap_or_else(PoisonError::into_inner);
    let new = renamed.iter().skip(start);
    new.filter(|(vm, _)| Some(vm.as_str()) == uuid)
        .map(|(_, files)| files.clone())
        .collect()
}

pub fn finish(connect: &Connect, id: &VmId, job: &mut JobContext) -> Result<(), VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let uuid = domain.uuid_string().map_err(virt)?;
    let _running = Running::start(uuid.clone()).ok_or_else(VcError::cancelled)?;
    // It was started again, or libvirt refuses because of a saved state. The
    // name stays pending.
    if domain.is_active().map_err(virt)? || has_managed_save(&domain).map_err(virt)? {
        return Err(VcError::cancelled());
    }
    let definition = read_for_edit(connect, id)?;
    // Another connection was faster.
    let Some(new) = pending(definition.app_data()) else {
        return Err(VcError::cancelled());
    };
    let name = new.name.clone();
    let has_new_name = definition.name() != Some(name.as_str());
    let forget = || {
        change(connect, id, |definition| {
            let mut data = definition.app_data();
            set_pending(&mut data, None);
            definition.set_app_data(&data);
        })
    };

    let files = Files::find(connect, &domain, &definition, id);
    let moves = files.map(|files| files.moves(connect, &definition, &new));
    let (moves, mut files_error) = match moves {
        Ok(moves) => (moves, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let mut steps = Vec::new();
    if has_new_name {
        steps.push(JobStep {
            title: gettext("Virtual machine"),
            detail: name.clone(),
        });
    }
    let files = moves.iter().filter(|file| file.from != file.to);
    steps.extend(files.map(|file| JobStep {
        title: file_name(&file.from).into(),
        detail: file_name(&file.to).into(),
    }));
    job.plan(steps);

    let mut mover = None;
    if !moves.is_empty() {
        match Mover::start(&moves) {
            Ok(started) => mover = Some(started),
            Err(error) => files_error = Some(error),
        }
    }
    // That may have waited for a password.
    if domain.is_active().map_err(virt)? {
        return Err(VcError::cancelled());
    }
    if has_new_name && let Err(error) = domain.rename(&name, 0) {
        drop(mover);
        // Someone may have started it just now.
        if domain.is_active().is_ok_and(|active| active) {
            return Err(VcError::cancelled());
        }
        // Another copy of the app was faster.
        if read_for_edit(connect, id).is_ok_and(|now| now.name() == Some(name.as_str())) {
            return Err(VcError::cancelled());
        }
        if connect.is_alive().is_ok_and(|alive| alive) {
            forget()?;
        }
        return Err(virt(error));
    }
    if let Some(mover) = mover {
        job.step(usize::from(has_new_name));
        let paths = moves
            .iter()
            .map(|file| (file.from.clone(), file.to.clone()));
        let paths: HashMap<_, _> = paths.collect();
        match use_paths(connect, id, paths, None) {
            Ok(files) => {
                remember(uuid, files);
                mover.keep()?;
            }
            Err(error) => {
                drop(mover);
                files_error = Some(error);
            }
        }
        refresh_pools(connect, &moves);
    }
    forget()?;
    match files_error {
        None => Ok(()),
        Some(error) => {
            let text = if has_new_name {
                gettext(
                    "The virtual machine has its new name, but its files keep the old ones. {reason}",
                )
            } else {
                gettext("The files keep their old names. {reason}")
            };
            let detail = error.detail().cloned();
            let error = VcError::new(ErrorKind::Failed, text.replace("{reason}", error.summary()));
            Err(match detail {
                Some(detail) => error.with_detail(detail),
                None => error,
            })
        }
    }
}

pub fn plan(connect: &Connect, id: &VmId, name: &str) -> Result<Vec<RenameFile>, VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let definition = read_for_edit(connect, id)?;
    let files = Files::find(connect, &domain, &definition, id)?;
    Ok(files.new_names(connect, &definition, name))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Those of `domain`, with everything that is needed to restore them.
pub fn snapshots(domain: &Domain) -> Result<Vec<(SnapshotDef, bool)>, VcError> {
    let order = sys::VIR_DOMAIN_SNAPSHOT_LIST_TOPOLOGICAL;
    // The test driver may not know the flag, and has no files either.
    let list = domain.list_all_snapshots(order).map_err(virt)?;
    list.iter()
        .map(|snapshot| {
            let xml = snapshot
                .xml_desc(sys::VIR_DOMAIN_SNAPSHOT_XML_SECURE)
                .map_err(virt)?;
            let parsed =
                SnapshotDef::parse(xml).map_err(|error| VcError::internal(error.to_string()))?;
            Ok((parsed, snapshot.is_current(0).map_err(virt)?))
        })
        .collect()
}

struct OwnFile {
    path: String,
    format: String,
    backing: Option<(String, String)>,
    /// Something else needs it as well.
    is_shared: bool,
}

/// The disk images of a VM, with those of its snapshots.
#[derive(Default)]
struct Files {
    own: Vec<OwnFile>,
    /// The firmware settings, if nothing else needs them.
    nvram: Option<String>,
}

impl Files {
    fn find(
        connect: &Connect,
        domain: &Domain,
        definition: &DomainDef,
        id: &VmId,
    ) -> Result<Self, VcError> {
        // The files of another computer are out of reach.
        if !connect.uri().is_ok_and(|uri| uri.contains(":///")) {
            return Ok(Self::default());
        }
        let mut shared = HashSet::new();
        let mut disks_of = |definition: &DomainDef| {
            let mut paths = Vec::new();
            for disk in definition.disks().filter(|disk| !disk.is_removable()) {
                let source = disk.source();
                if matches!(source, Some(DiskSource::Block(_))) {
                    continue;
                }
                if let Some(path) = source.and_then(|source| source_path(connect, &source)) {
                    if disk.shareable() {
                        shared.insert(path.clone());
                    }
                    paths.push(path);
                }
            }
            paths
        };
        let mut waiting = disks_of(definition);
        let nvram = definition.nvram().map(str::to_owned);
        if waiting.is_empty() && nvram.is_none() {
            return Ok(Self::default());
        }
        for (snapshot, _) in snapshots(domain)? {
            if let Some(definition) = snapshot.domain() {
                waiting.extend(disks_of(&definition));
            }
            let new_files = snapshot.disks().filter_map(|disk| {
                let path = disk.file()?;
                Some(path.to_owned())
            });
            waiting.extend(new_files);
        }

        // This refreshes the pools, so that the backing files below are right.
        let mut users = Users::find(connect, id)?;
        // In the order of the disks, and each before its backing file.
        let from_vm: HashSet<_> = waiting.iter().cloned().collect();
        waiting.reverse();
        let mut own: Vec<OwnFile> = Vec::new();
        while let Some(path) = waiting.pop() {
            if own.iter().any(|file| file.path == path) {
                continue;
            }
            let volume = with_volume(connect, &path, |volume| volume.xml_desc(0))?;
            let Some(volume) = volume.and_then(|xml| VolumeDef::parse(xml).ok()) else {
                continue;
            };
            let backing = volume.backing_path().map(|path| {
                let format = volume.backing_format();
                let format = format.map_or_else(String::new, |format| format.as_str().to_owned());
                (path.to_owned(), format)
            });
            waiting.extend(backing.iter().map(|(path, _)| path.clone()));
            own.push(OwnFile {
                // A base image is there for other VMs too.
                is_shared: shared.contains(&path) || !from_vm.contains(&path),
                path,
                format: volume
                    .format()
                    .map_or_else(String::new, |format| format.as_str().to_owned()),
                backing,
            });
        }

        for file in &own {
            users.look_around(connect, &file.path)?;
        }
        let paths: HashSet<_> = own.iter().map(|file| users.normal(&file.path)).collect();
        for file in &mut own {
            file.is_shared |= users.is_needed_outside(&file.path, &paths);
        }
        // Without its format, nobody could tell an overlay where it is now.
        let unclear: HashSet<_> = own
            .iter()
            .filter_map(|file| file.backing.as_ref())
            .filter(|(_, format)| format.is_empty())
            .map(|(path, _)| path.clone())
            .collect();
        for file in &mut own {
            file.is_shared |= unclear.contains(&file.path);
        }
        let nvram = nvram.filter(|path| !users.is_needed_outside(path, &paths));
        Ok(Self { own, nvram })
    }

    fn new_names(&self, connect: &Connect, definition: &DomainDef, name: &str) -> Vec<RenameFile> {
        let old = definition.name().unwrap_or_default();
        let mut taken = HashSet::new();
        let mut files = Vec::new();
        for file in self.own.iter().filter(|file| !file.is_shared) {
            let Some((folder, old_file)) = file.path.rsplit_once('/') else {
                continue;
            };
            let follows = renamed_file(old_file, old, name);
            let (stem, end) = match &follows {
                Some(new) => split_end(new),
                None => (name, split_end(old_file).1),
            };
            let new = (1..).map(|number| match number {
                1 => format!("{folder}/{stem}{end}"),
                _ => format!("{folder}/{stem}-{number}{end}"),
            });
            let mut is_free = |path: &String| {
                *path == file.path
                    || (!Path::new(path).exists()
                        && !matches!(with_volume(connect, path, |_| Ok(())), Ok(Some(())))
                        && taken.insert(path.clone()))
            };
            let to = new.take(100).find(|path| is_free(path));
            files.extend(to.map(|to| RenameFile {
                from: file.path.clone(),
                to,
                follows: follows.is_some(),
            }));
        }
        files.retain(|file| file.from != file.to);
        files
    }

    fn moves(&self, connect: &Connect, definition: &DomainDef, names: &NewName) -> Vec<Move> {
        let mut new = self.new_names(connect, definition, &names.file_name);
        new.retain(|file| names.applies_to(file));
        let new_path = |path: &str| {
            let file = new.iter().find(|file| file.from == path);
            file.map(|file| file.to.clone())
        };
        let mut moves: Vec<Move> =
            self.own
                .iter()
                .filter_map(|file| {
                    let to = new_path(&file.path);
                    let backing = file.backing.as_ref().and_then(|(old, format)| {
                        Some((new_path(old)?, old.clone(), format.clone()))
                    });
                    (to.is_some() || backing.is_some()).then(|| Move {
                        from: file.path.clone(),
                        to: to.unwrap_or_else(|| file.path.clone()),
                        is_optional: false,
                        format: file.format.clone(),
                        backing,
                    })
                })
                .collect();
        // A new VM with the old name would get the same file for its firmware
        // settings.
        let old = definition.name().unwrap_or_default();
        if let Some(path) = &self.nvram
            && let Some((folder, file)) = path.rsplit_once('/')
            && let Some(new) = renamed_file(file, old, &names.name)
            && new != file
        {
            let nvram = Move {
                from: path.clone(),
                to: format!("{folder}/{new}"),
                is_optional: true,
                format: String::new(),
                backing: None,
            };
            // It is not worth a password on its own.
            if nvram.can_do() || !moves.iter().all(Move::can_do) {
                moves.push(nvram);
            }
        }
        moves
    }
}

/// Splits "web.qcow2" before the dot. Not every dot starts an ending, such as
/// that in "rhel-8.10".
fn split_end(file: &str) -> (&str, &str) {
    match file.rfind('.') {
        Some(at) if at > 0 && file[at + 1..].starts_with(|c: char| c.is_alphabetic()) => {
            file.split_at(at)
        }
        _ => (file, ""),
    }
}

/// What to do with one file.
#[derive(Debug)]
pub struct Move {
    pub from: String,
    /// The same if only its backing file moves.
    pub to: String,
    pub is_optional: bool,
    pub format: String,
    /// The new path, the old one and the format.
    pub backing: Option<(String, String, String)>,
}

impl Move {
    fn arguments(&self) -> [&str; 7] {
        let (new, old, format) = match &self.backing {
            Some((new, old, format)) => (new.as_str(), old.as_str(), format.as_str()),
            None => ("", "", ""),
        };
        let optional = if self.is_optional { "optional" } else { "" };
        [
            &self.from,
            &self.to,
            optional,
            &self.format,
            new,
            old,
            format,
        ]
    }

    /// Whether this user may do it, without the administrator's password.
    fn can_do(&self) -> bool {
        let folder = |path: &str| {
            let folder = Path::new(path).parent();
            folder.unwrap_or(Path::new("/")).to_owned()
        };
        let (from, to) = (folder(&self.from), folder(&self.to));
        let can_move = || {
            raw::is_writable(&from)
                && (from == to || (raw::is_writable(&to) && (self.is_rename() || self.is_own())))
        };
        (self.from == self.to || can_move())
            && (self.backing.is_none() || raw::is_writable(Path::new(&self.from)))
    }

    /// Whether the content stays where it is, on the same file system.
    pub fn is_rename(&self) -> bool {
        let device = |path: &str| {
            let folder = Path::new(path).parent()?;
            Some(std::fs::metadata(folder).ok()?.dev())
        };
        let from = device(&self.from);
        from.is_some() && from == device(&self.to)
    }

    /// Only root can give a copy the same owner otherwise.
    fn is_own(&self) -> bool {
        let owner = |path: &str| std::fs::metadata(path).ok().map(|file| file.uid());
        let me = owner("/proc/self");
        me.is_some() && me == owner(&self.from)
    }
}

const SCRIPT: &str = include_str!("rename_files.sh");

/// Where Meson installs the script. With that, polkit's password dialog says
/// what it is for. An app that runs from its build folder may find none, or one
/// of another version.
fn installed_script() -> Option<PathBuf> {
    let path = Path::new(option_env!("VC_HELPER_DIR")?).join("rename-files");
    let is_same = std::fs::read(&path).is_ok_and(|script| script == SCRIPT.as_bytes());
    is_same.then_some(path)
}

/// Has moved the files, and moves them back when it is dropped.
pub struct Mover {
    process: Child,
}

impl Mover {
    pub fn start(moves: &[Move]) -> Result<Self, VcError> {
        let is_allowed = moves.iter().all(Move::can_do);
        let mut command = if is_allowed {
            Command::new("/bin/sh")
        } else {
            Command::new("pkexec")
        };
        let program = command.get_program().to_string_lossy().into_owned();
        let failed = |message: String| {
            let text = gettext("Moving the files did not work.");
            VcError::new(ErrorKind::Failed, text).with_detail(ErrorDetail {
                message,
                source: program.clone(),
                code: "rename".into(),
            })
        };
        match installed_script() {
            Some(path) if !is_allowed => {
                command.arg(path);
            }
            _ => {
                if !is_allowed {
                    command.arg("/bin/sh");
                }
                // Without the installed file, the password dialog shows the
                // start and the end of the command, so both say what it does.
                let script = format!("# Move or rename the files of a VM\n{SCRIPT}");
                command.args(["-c", &script, "rename-files"]);
            }
        }
        command.args(moves.iter().flat_map(Move::arguments));
        let renamed = moves.iter().find(|file| file.from != file.to);
        if let Some(name) = renamed.and_then(|file| Path::new(&file.to).file_name()) {
            let name = name.to_string_lossy();
            command.arg(format!("(to {name})"));
        }
        command::started(&command);
        let start = Instant::now();
        let mut process = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| failed(error.to_string()))?;
        let mut line = String::new();
        if let Some(output) = &mut process.stdout {
            // An error reads like an early end.
            let _ = BufReader::new(output).read_line(&mut line);
        }
        if line.trim() == "moved" {
            return Ok(Self { process });
        }
        let mut message = String::new();
        if let Some(mut errors) = process.stderr.take() {
            let _ = errors.read_to_string(&mut message);
        }
        let code = process.wait().ok().and_then(|status| status.code());
        command::ended(&command, start, code, &message);
        match code {
            Some(code) if program == "pkexec" && command::was_refused(code, &message) => {
                Err(VcError::new(
                    ErrorKind::Failed,
                    gettext(
                        "Moving them needs the administrator's password, which was not entered.",
                    ),
                ))
            }
            Some(code) if program == "pkexec" && command::cannot_ask(code, &message) => {
                let text = command::no_password_dialog();
                Err(VcError::new(ErrorKind::Unsupported, text))
            }
            // Someone made it after the app looked.
            _ if message.contains("already exists") => {
                let text = gettext("Another file already has the new name.");
                let error = failed(message.trim().into());
                Err(match error.detail().cloned() {
                    Some(detail) => VcError::new(ErrorKind::Failed, text).with_detail(detail),
                    None => error,
                })
            }
            _ => Err(failed(message.trim().into())),
        }
    }

    fn answer(&mut self, text: &str) -> std::io::Result<bool> {
        if let Some(mut input) = self.process.stdin.take() {
            input.write_all(text.as_bytes())?;
        }
        let status = self.process.wait()?;
        tracing::debug!(
            answer = text.trim(),
            code = status.code(),
            "renaming files ended"
        );
        Ok(status.success())
    }

    /// The new names stay.
    pub fn keep(mut self) -> Result<(), VcError> {
        match self.answer("keep\n") {
            Ok(true) => Ok(()),
            result => Err(VcError::internal(format!(
                "The files were moved back: {result:?}"
            ))),
        }
    }
}

impl Drop for Mover {
    fn drop(&mut self) {
        // After `keep`, there is nothing left to answer.
        if self.process.stdin.is_some()
            && let Err(error) = self.answer("undo\n")
        {
            tracing::warn!("Could not move the files back: {error}");
        }
    }
}

/// Writes the new paths into the definition of the VM and its snapshots.
/// `pool` is the name of the pool where the files are now, if that changed.
pub fn use_paths(
    connect: &Connect,
    id: &VmId,
    paths: HashMap<String, String>,
    pool: Option<&str>,
) -> Result<Renamed, VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let old = read_for_edit(connect, id)?;
    let mut new = old.clone();
    let volumes = old.disks().filter_map(|disk| {
        let source = disk.source()?;
        let DiskSource::Volume { pool: old_pool, .. } = &source else {
            return None;
        };
        let new = DiskSource::Volume {
            pool: pool.unwrap_or(old_pool).to_owned(),
            volume: file_name(paths.get(&source_path(connect, &source)?)?).to_owned(),
        };
        Some((source, new))
    });
    let volumes = volumes.collect();
    let renamed = Renamed { paths, volumes };
    renamed.replace_in(&mut new);

    let old_snapshots = snapshots(&domain)?;
    let write = |snapshot: &SnapshotDef, is_current: bool| {
        let mut flags = sys::VIR_DOMAIN_SNAPSHOT_CREATE_REDEFINE;
        if is_current {
            flags |= sys::VIR_DOMAIN_SNAPSHOT_CREATE_CURRENT;
        }
        domain
            .create_snapshot_xml(&snapshot.xml(), flags)
            .map(drop)
            .map_err(virt)
    };
    let result = connect
        .define_domain_xml(&new.xml())
        .map_err(virt)
        .and_then(|_| {
            old_snapshots.iter().try_for_each(|(snapshot, is_current)| {
                let mut new = snapshot.clone();
                replace_paths(new.element_mut(), &renamed.paths);
                if new.xml() == snapshot.xml() {
                    return Ok(());
                }
                write(&new, *is_current)
            })
        });
    if result.is_err() {
        if let Err(error) = connect.define_domain_xml(&old.xml()) {
            tracing::warn!("Could not restore a definition: {error}");
        }
        for (snapshot, is_current) in &old_snapshots {
            if let Err(error) = write(snapshot, *is_current) {
                tracing::warn!("Could not restore a snapshot: {}", error.full_text());
            }
        }
    }
    result.map(|()| renamed)
}

/// Wherever they are: disks, their backing files, firmware settings, and the
/// copies of all that in snapshots.
fn replace_paths(element: &mut Element, paths: &HashMap<String, String>) {
    let changes: Vec<_> = element
        .attributes()
        .filter_map(|(name, value)| Some((name.to_owned(), paths.get(value)?)))
        .collect();
    for (name, path) in changes {
        element.set_attribute(&name, path);
    }
    if let Some(path) = paths.get(element.text()) {
        element.set_text(path);
    }
    for child in element.elements_mut() {
        replace_paths(child, paths);
    }
}

/// libvirt does not notice by itself that files have other names.
pub fn refresh_pools(connect: &Connect, moves: &[Move]) {
    let folders = moves.iter().filter_map(|file| file.to.rsplit_once('/'));
    let folders: HashSet<_> = folders.map(|(folder, _)| folder).collect();
    for folder in folders {
        if let Ok(pool) = connect.lookup_storage_pool_by_target_path(folder)
            && pool.is_active().is_ok_and(|active| active)
            && let Err(error) = pool.refresh(0)
        {
            tracing::warn!("Could not refresh a storage pool: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::DomainEdit;
    use crate::command::was_refused;

    #[test]
    fn a_vm_is_renamed_once_at_a_time() {
        let first = Running::start("a".into());
        assert!(first.is_some());
        assert!(Running::start("a".into()).is_none());
        assert!(Running::start("b".into()).is_some());
        drop(first);
        assert!(Running::start("a".into()).is_some());
    }

    #[test]
    fn endings_are_not_versions() {
        assert_eq!(split_end("web.qcow2"), ("web", ".qcow2"));
        assert_eq!(split_end("rhel-8.10"), ("rhel-8.10", ""));
        assert_eq!(split_end("web.snap1"), ("web", ".snap1"));
        assert_eq!(split_end(".hidden"), (".hidden", ""));
    }

    #[test]
    fn open_settings_follow_new_names() {
        let xml = |name: &str, title: &str, data: &str| {
            let text = format!(
                "<domain type='test'><name>{name}</name>\
                 <uuid>6695eb01-f6a4-8304-79aa-97f2502e1a04</uuid><title>{title}</title>\
                 <metadata><x:app xmlns:x='{}'><x:icon>server</x:icon>{data}</x:app></metadata>\
                 <os><type>hvm</type><nvram>/images/{name}.fd</nvram></os><devices>\
                 <disk type='file'><source file='/images/{name}.qcow2'/><target dev='vda'/></disk>\
                 <disk type='volume'><source pool='images' volume='{name}-2.qcow2'/><target dev='vdb'/></disk>\
                 </devices></domain>",
                AppData::NAMESPACE
            );
            DomainDef::parse(text).unwrap()
        };
        // It was opened while a name waited for the VM to shut down.
        let waiting = "<x:pending-rename>sigma</x:pending-rename>";
        let mut edit = DomainEdit::new(xml("omega", "Omega", waiting));
        let set_serial = |definition: &mut DomainDef| {
            for (mut disk, serial) in definition.disks_mut().zip(["one", "two"]) {
                disk.set_serial(Some(serial));
            }
        };
        set_serial(&mut edit.definition);
        edit.grow_disk("vda", 1 << 30);
        edit.grow_disk("vdb", 1 << 30);
        let changes = edit.changes();

        let volume = |name: &str| DiskSource::Volume {
            pool: "images".into(),
            volume: format!("{name}-2.qcow2"),
        };
        let path = |name: &str, end: &str| format!("/images/{name}{end}");
        let files = Renamed {
            paths: [".qcow2", ".fd"]
                .map(|end| (path("omega", end), path("sigma", end)))
                .into(),
            volumes: vec![(volume("omega"), volume("sigma"))],
        };
        let uuid = edit.original().uuid().unwrap().to_owned();
        let mut renamed = RENAMED.lock().unwrap();
        renamed.push(("another VM".into(), Renamed::default()));
        renamed.push((uuid, files));
        drop(renamed);

        let saved = xml("sigma", "Sigma", "");
        assert!(edit.follow_rename(&saved));
        assert_eq!(edit.original().xml(), saved.xml());
        let mut wanted = saved.clone();
        set_serial(&mut wanted);
        assert_eq!(edit.definition.xml(), wanted.xml());
        assert_eq!(edit.changes(), changes);
        edit.forget_old_disk_sizes();
        assert!(
            ["vda", "vdb"]
                .iter()
                .all(|disk| edit.new_disk_size(disk).is_some())
        );
        assert!(!edit.follow_rename(&saved));

        // The app sets and forgets waiting names with an edit too.
        let before = xml("omega", "Omega", waiting);
        let mut edit = DomainEdit::new(before.clone());
        let mut data = edit.definition.app_data();
        set_pending(&mut data, None);
        edit.definition.set_app_data(&data);
        assert!(!edit.follow_rename(&before));
        assert_eq!(edit.definition.app_data().pending_rename, None);
    }

    fn a_move(folder: &Path, from: &str, to: &str) -> Move {
        let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
        Move {
            from: path(from),
            to: path(to),
            is_optional: false,
            format: String::new(),
            backing: None,
        }
    }

    #[test]
    fn a_closed_password_dialog_is_not_a_failure_of_the_script() {
        let kde = "Error executing command as another user: Not authorized\n\n\
                   This incident has been reported.";
        assert!(was_refused(127, kde));
        assert!(was_refused(126, ""));
        assert!(!was_refused(
            127,
            "Error executing /bin/sh: No such file or directory"
        ));
        assert!(!was_refused(1, "b.qcow2 already exists"));
    }

    #[test]
    fn moved_files_come_back() {
        let folder = std::env::temp_dir().join(format!("vc-rename-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let write = |name: &str| std::fs::write(folder.join(name), name).unwrap();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
        write("a 'b'.img");
        write("c");
        let mut gone = a_move(&folder, "gone", "also gone");
        gone.is_optional = true;
        let mut moves = vec![
            a_move(&folder, "a 'b'.img", "$(new).img"),
            a_move(&folder, "c", "-d"),
            gone,
        ];

        let mover = Mover::start(&moves).unwrap();
        assert_eq!(read("$(new).img").as_deref(), Some("a 'b'.img"));
        drop(mover);
        assert_eq!(read("a 'b'.img").as_deref(), Some("a 'b'.img"));
        assert_eq!(read("$(new).img"), None);

        Mover::start(&moves).unwrap().keep().unwrap();
        assert_eq!(read("-d").as_deref(), Some("c"));
        assert_eq!(read("c"), None);

        // Nothing is overwritten, and nothing moves if one cannot.
        write("a 'b'.img");
        write("c");
        moves[2].is_optional = false;
        assert!(Mover::start(&moves).is_err());
        moves.pop();
        std::fs::remove_file(folder.join("$(new).img")).unwrap();
        assert!(Mover::start(&moves).is_err());
        assert_eq!(read("a 'b'.img").as_deref(), Some("a 'b'.img"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
