// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Taking snapshots of VMs and going back to them (doc 02, section 7).
//!
//! External ones are in new files: one with the memory, and for each disk one
//! with what changes from then on. Internal ones are in the qcow2 images.
//!
//! A VM never gets both. Going back to an internal one makes the VM write to
//! the image that the files of an external one are based on, which destroys
//! that one. libvirt 12 allows this, and also crashes when such a mix is taken
//! apart.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use gettextrs::gettext;
use virt::connect::Connect;
use virt::domain::Domain;
use virt::domain_snapshot::DomainSnapshot;
use virt::error::{Error, ErrorNumber};
use virt::sys;
use virtual_commando_core::{
    BoxFuture, ErrorKind, NewSnapshot, Snapshot, SnapshotChoices, SnapshotKind, SnapshotOps, Time,
    VcError, VmId, VmState, can_delete_alone, free_name, snapshot_name,
};
use virtual_commando_xml::{
    Disk, DiskFormat, DomainDef, Element, SnapshotDef, SnapshotDisk, SnapshotLocation,
};

use crate::call::Call;
use crate::connection::LibvirtConnection;
use crate::domain::{definition, has_managed_save, lookup, stored};
use crate::error::{detail, from_virt};
use crate::manage;
use crate::workers::Class;
use crate::{process, qcow2};

/// libvirt names the new file of a disk after the time in seconds when it goes
/// back to an external snapshot. So two in the same second want the same file,
/// and the second one fails (issue #50).
const BETWEEN_REVERTS: Duration = Duration::from_millis(1100);

/// How many names to try if there already are files with them.
const MOST_NAMES: usize = 20;

/// What the connection remembers about snapshots.
#[derive(Default)]
pub struct Known {
    /// When each VM last went back to one.
    reverted: Mutex<HashMap<VmId, Instant>>,
    /// The size of the memory in each one. It never changes, and finding it out
    /// means reading the disk image.
    sizes: Mutex<HashMap<SnapshotKey, Option<u64>>>,
    /// What is going on right now.
    work: Mutex<HashMap<VmId, Arc<Work>>>,
}

/// Something that can take long, and where its progress shows.
enum Work {
    /// libvirt counts the memory that it writes.
    External,
    /// libvirt says nothing until it is done, so this looks at how much the
    /// images grow.
    Internal {
        images: Vec<String>,
        /// What they took up before, and what the memory takes up.
        before: u64,
        expected: u64,
    },
    /// The same, but QEMU reads the memory into a new process.
    Revert {
        /// The one that the VM runs in before that.
        old_process: Option<u32>,
        expected: u64,
    },
}

/// Forgets the work when it is done.
struct WorkGuard<'a>(&'a Known, &'a VmId);

impl Known {
    fn start<'a>(&'a self, id: &'a VmId, work: Work) -> WorkGuard<'a> {
        lock(&self.work).insert(id.clone(), Arc::new(work));
        WorkGuard(self, id)
    }
}

impl Drop for WorkGuard<'_> {
    fn drop(&mut self) {
        lock(&self.0.work).remove(self.1);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A snapshot can be deleted, and another one get its name.
type SnapshotKey = (VmId, String, Option<u64>);

fn virt(error: Error) -> VcError {
    match error.code().known() {
        Some(ErrorNumber::NoDomainSnapshot) => VcError::new(
            ErrorKind::NotFound,
            gettext("This snapshot does not exist any more"),
        ),
        _ if error.message().contains("Invalid job ID") => VcError::new(
            ErrorKind::InvalidState,
            gettext(
                "The name of this snapshot has spaces or special characters, and QEMU cannot use it while the virtual machine is on. Shut it down first.",
            ),
        )
        .with_detail(detail(&error)),
        _ => from_virt(&error),
    }
}

fn find(domain: &Domain, name: &str) -> Result<DomainSnapshot, VcError> {
    Domain::lookup_snapshot_by_name(domain, name, 0).map_err(virt)
}

fn read(snapshot: &DomainSnapshot) -> Result<SnapshotDef, VcError> {
    let xml = snapshot.xml_desc(0).map_err(virt)?;
    SnapshotDef::parse(xml).map_err(|error| VcError::internal(error.to_string()))
}

fn list(connect: &Connect, id: &VmId, known: &Known) -> Result<Vec<Snapshot>, VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let all = domain
        .list_all_snapshots(sys::VIR_DOMAIN_SNAPSHOT_LIST_TOPOLOGICAL)
        .map_err(virt)?;
    let mut found = Vec::with_capacity(all.len());
    for snapshot in &all {
        let definition = match read(snapshot) {
            // Another program has deleted it meanwhile.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            result => result?,
        };
        let is_current = snapshot.is_current(0).map_err(virt)?;
        found.push((definition, is_current));
    }
    let sizes = memory_sizes(connect, id, known, found.iter().map(|(it, _)| it));
    let text = |text: Option<&str>| text.filter(|text| !text.is_empty()).map(str::to_owned);
    Ok(found
        .iter()
        .zip(sizes)
        .map(|((definition, is_current), memory_size)| {
            let name = definition.name().unwrap_or_default();
            let (title, description) = texts(name, definition.description().unwrap_or_default());
            let seconds = definition.creation_time();
            Snapshot {
                name: name.into(),
                title: title.into(),
                description: text(Some(description)),
                parent: text(definition.parent()),
                created: seconds.map(|time| Time(time as i64 * 1000)),
                state: definition.state().and_then(state),
                has_memory: has_memory(definition),
                is_external: is_external(definition),
                is_current: *is_current,
                memory_size,
            }
        })
        .collect())
}

/// libvirt has no title for snapshots, and QEMU takes no spaces in names. So the
/// title is the first line of the description, where other programs show it.
fn with_title(name: &str, new: &NewSnapshot) -> Option<String> {
    let description = new.description.as_deref().unwrap_or_default();
    match (new.title == name, description) {
        (true, "") => None,
        (true, _) => Some(description.into()),
        (false, "") => Some(new.title.clone()),
        (false, _) => Some(format!("{}\n\n{description}", new.title)),
    }
}

/// The title and the description of the snapshot called `name`.
fn texts<'a>(name: &'a str, text: &'a str) -> (&'a str, &'a str) {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let made = snapshot_name(first);
    let is_numbered = |rest: &str| {
        let number = rest.strip_prefix('_').unwrap_or_default();
        !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())
    };
    let is_title = !first.is_empty()
        && name
            .strip_prefix(&made)
            .is_some_and(|rest| rest.is_empty() || is_numbered(rest));
    if is_title {
        (first, rest.trim_start_matches('\n'))
    } else {
        (name, text)
    }
}

/// What libvirt calls them in a snapshot.
fn state(name: &str) -> Option<VmState> {
    match name {
        "running" | "blocked" => Some(VmState::Running),
        "paused" => Some(VmState::Paused),
        // It was off, or only its disks are in there, as after a power cut.
        "shutoff" | "shutdown" | "crashed" | "disk-snapshot" => Some(VmState::Off),
        "pmsuspended" => Some(VmState::Asleep),
        _ => None,
    }
}

fn has_memory(definition: &SnapshotDef) -> bool {
    match definition.memory() {
        Some(SnapshotLocation::No) => false,
        Some(_) => true,
        // Written by the test driver, or by an old libvirt.
        None => definition
            .state()
            .and_then(state)
            .is_some_and(VmState::is_active),
    }
}

fn is_external(definition: &SnapshotDef) -> bool {
    let is_external =
        |location: Option<SnapshotLocation>| location == Some(SnapshotLocation::External);
    is_external(definition.memory()) || definition.disks().any(|disk| is_external(disk.location()))
}

/// In the same order.
fn memory_sizes<'a>(
    connect: &Connect,
    id: &VmId,
    known: &Known,
    all: impl Iterator<Item = &'a SnapshotDef>,
) -> Vec<Option<u64>> {
    let mut sizes = lock(&known.sizes);
    // All internal ones of a disk are in the same table.
    let mut images: HashMap<String, HashMap<String, u64>> = HashMap::new();
    all.map(|snapshot| {
        if !has_memory(snapshot) {
            return None;
        }
        let name = snapshot.name()?.to_owned();
        let key = (id.clone(), name.clone(), snapshot.creation_time());
        if let Some(size) = sizes.get(&key) {
            return *size;
        }
        let size = match snapshot.memory_file() {
            Some(file) => qcow2::file_size(connect, file),
            None => snapshot.domain().and_then(|vm| {
                qcow2_images(&vm).find_map(|path| {
                    let table = images
                        .entry(path)
                        .or_insert_with_key(|path| qcow2::memory_sizes(connect, path));
                    table.get(&name).copied().filter(|size| *size > 0)
                })
            }),
        };
        sizes.insert(key, size);
        size
    })
    .collect()
}

/// The images that can have snapshots in them.
fn qcow2_images(vm: &DomainDef) -> impl Iterator<Item = String> {
    let paths: Vec<_> = vm
        .disks()
        .filter(|disk| disk.format() == Some(DiskFormat::Qcow2))
        .filter_map(|disk| disk.element().get("source@file").map(str::to_owned))
        .collect();
    paths.into_iter()
}

/// What a snapshot has to keep.
fn written_disks(vm: &DomainDef) -> impl Iterator<Item = Disk<&Element>> {
    vm.disks().filter(|disk| {
        let is_written = !disk.read_only() && !disk.is_removable();
        is_written && disk.element().attribute("snapshot") != Some("no")
    })
}

/// `others` are the snapshots that the VM has already.
fn choices_of(vm: &DomainDef, others: &[SnapshotDef]) -> SnapshotChoices {
    let text = |text: String, disk: &Disk<&Element>| {
        text.replace("{disk}", disk.target().unwrap_or_default())
    };
    // It has no disks, and only takes the simplest ones.
    if vm.element().attribute("type") == Some("test") {
        return SnapshotChoices {
            no_external: Some(gettext("Simulated VMs cannot have external snapshots.")),
            no_internal: None,
        };
    }
    let no_external = if others.iter().any(|it| !is_external(it)) {
        Some(gettext(
            "External snapshots are not possible as long as there are internal ones, because the two kinds would destroy each other.",
        ))
    } else if written_disks(vm).next().is_none() {
        Some(gettext(
            "This virtual machine has no disk that a snapshot could be saved in.",
        ))
    } else if let Some((one, other)) = twins(vm) {
        let text = gettext(
            "The files of the disks “{disk}” and “{other}” only differ in their extension, so they would get the same new file in an external snapshot. Rename one of them.",
        );
        Some(text.replace("{disk}", &one).replace("{other}", &other))
    } else {
        let other = written_disks(vm).find(|disk| file(disk).is_none());
        other.map(|disk| {
            text(
                gettext(
                    "External snapshots are only possible for disks that are files, and “{disk}” is not one.",
                ),
                &disk,
            )
        })
    };
    let no_internal = if others.iter().any(is_external) {
        Some(gettext(
            "Internal snapshots are not possible as long as there are external ones, because the two kinds would destroy each other.",
        ))
    } else {
        let other = written_disks(vm).find(|disk| disk.format() != Some(DiskFormat::Qcow2));
        other.map(|disk| {
            text(
                gettext(
                    "Internal snapshots are only possible in the qcow2 format, and the disk “{disk}” has another one.",
                ),
                &disk,
            )
        })
    };
    SnapshotChoices {
        no_external,
        no_internal,
    }
}

/// Two disks that libvirt has no names for. It could take other names, but then
/// it could not go back to the snapshot.
fn twins(vm: &DomainDef) -> Option<(String, String)> {
    let mut seen = HashMap::new();
    written_disks(vm).find_map(|disk| {
        let target = disk.target()?.to_owned();
        let path = file(&disk)?;
        let other = seen.insert(without_extension(&path).to_owned(), target.clone())?;
        Some((other, target))
    })
}

fn file(disk: &Disk<&Element>) -> Option<String> {
    disk.element().get("source@file").map(str::to_owned)
}

fn read_all(domain: &Domain) -> Result<Vec<SnapshotDef>, VcError> {
    let mut found = Vec::new();
    for snapshot in domain.list_all_snapshots(0).map_err(virt)? {
        match read(&snapshot) {
            // Another program has deleted it meanwhile.
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            result => found.push(result?),
        }
    }
    Ok(found)
}

fn choices(connect: &Connect, id: &VmId) -> Result<SnapshotChoices, VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let vm = definition(&domain, 0)?;
    Ok(choices_of(&vm, &read_all(&domain)?))
}

fn take(connect: &Connect, id: &VmId, new: &NewSnapshot, known: &Known) -> Result<String, VcError> {
    let invalid = |text: String| VcError::new(ErrorKind::InvalidState, text);
    let domain = lookup(connect, id).map_err(virt)?;
    let others = read_all(&domain)?;
    let name = |it: &SnapshotDef| it.name().unwrap_or_default().to_owned();
    let is_same = |it: &SnapshotDef| {
        let description = it.description().unwrap_or_default();
        texts(&name(it), description).0 == new.title
    };
    if others.iter().any(is_same) {
        return Err(VcError::new(
            ErrorKind::Conflict,
            gettext("There already is a snapshot with this name"),
        ));
    }
    // The disks alone do not fit to the memory that is in another file.
    if has_managed_save(&domain).map_err(virt)? {
        return Err(invalid(gettext(
            "A suspended virtual machine cannot be in a snapshot. Resume it first.",
        )));
    }
    let vm = definition(&domain, 0)?;
    if let Some(reason) = choices_of(&vm, &others).why_not(new.kind) {
        return Err(invalid(reason.into()));
    }
    let is_on = domain.is_active().map_err(virt)?;
    let has_memory = is_on && new.with_memory;
    let is_external = new.kind == SnapshotKind::External;
    if is_on && !has_memory && !is_external {
        return Err(invalid(gettext(
            "An internal snapshot of a running virtual machine always has its memory. Take an external one, or shut it down first.",
        )));
    }
    let work = match (is_external, has_memory) {
        (true, _) => Work::External,
        (false, true) => watch_images(connect, &domain, &vm),
        (false, false) => Work::Internal {
            images: Vec::new(),
            before: 0,
            expected: 0,
        },
    };
    let _work = known.start(id, work);
    let flags = match is_on && !has_memory {
        true => sys::VIR_DOMAIN_SNAPSHOT_CREATE_DISK_ONLY,
        false => 0,
    };
    let mut used: Vec<String> = others.iter().map(name).collect();
    loop {
        let name = free_name(snapshot_name(&new.title), |made| {
            used.iter().any(|used| used == made)
        });
        let mut definition = SnapshotDef::new(&name);
        definition.set_description(with_title(&name, new).as_deref());
        if is_external {
            add_files(&mut definition, &vm, &name, has_memory);
        }
        // If it fails half way, nothing stays behind.
        match domain.create_snapshot_xml(&definition.xml(), flags) {
            Ok(_) => return Ok(name),
            // A file with that name is from something else.
            Err(error)
                if is_external
                    && error.message().contains("already exists")
                    && used.len() < others.len() + MOST_NAMES =>
            {
                tracing::info!("trying another name: {error}");
                used.push(name);
            }
            Err(error) => {
                return Err(explain(&domain, &error).unwrap_or_else(|| virt(error)));
            }
        }
    }
}

/// libvirt puts the new file of each disk next to its image, and names it after
/// that and the snapshot. It has no name for the one with the memory.
fn add_files(snapshot: &mut SnapshotDef, vm: &DomainDef, name: &str, has_memory: bool) {
    let written: HashSet<_> = written_disks(vm)
        .filter_map(|disk| disk.target().map(str::to_owned))
        .collect();
    for target in vm
        .disks()
        .filter_map(|disk| disk.target().map(str::to_owned))
    {
        let location = match written.contains(&target) {
            true => SnapshotLocation::External,
            false => SnapshotLocation::No,
        };
        snapshot.add_disk(SnapshotDisk::new(&target, &location, None));
    }
    if !has_memory {
        return snapshot.set_memory(Some(SnapshotLocation::No));
    }
    if let Some(path) = written_disks(vm).find_map(|disk| file(&disk)) {
        snapshot.set_memory(Some(SnapshotLocation::External));
        let file = format!("{}.{name}.mem", without_extension(&path));
        snapshot.set_memory_file(Some(&file));
    }
}

fn without_extension(path: &str) -> &str {
    let start = path.rfind('/').map_or(0, |slash| slash + 1);
    match path[start..].rfind('.') {
        Some(dot) if dot > 0 => &path[..start + dot],
        _ => path,
    }
}

/// How the images grow while the memory goes in there.
fn watch_images(connect: &Connect, domain: &Domain, vm: &DomainDef) -> Work {
    let images: Vec<_> = qcow2_images(vm).collect();
    let statistics = domain.memory_stats(0).unwrap_or_default();
    let used = statistics
        .iter()
        .find(|it| it.tag == sys::VIR_DOMAIN_MEMORY_STAT_RSS);
    // QEMU needs some for itself too.
    let most = domain.info().map_or(u64::MAX, |info| info.max_mem);
    let kib = used.map_or(0, |used| used.val.min(most));
    Work::Internal {
        before: allocated(connect, &images),
        images,
        expected: kib.saturating_mul(1024),
    }
}

fn allocated(connect: &Connect, images: &[String]) -> u64 {
    let sizes = images
        .iter()
        .filter_map(|path| qcow2::allocated(connect, path));
    sizes.sum()
}

fn progress(connect: &Connect, id: &VmId, known: &Known) -> Result<Option<f64>, VcError> {
    let work = lock(&known.work).get(id).cloned();
    let Some(work) = work else { return Ok(None) };
    let part = |done: u64, all: u64| {
        // Nothing may just mean that it does not show.
        let left = all.saturating_sub(done);
        manage::fraction(Some(all), Some(left)).filter(|_| done > 0)
    };
    Ok(match &*work {
        Work::External => manage::save_progress(connect, id)?,
        Work::Internal {
            images,
            before,
            expected,
        } => part(
            allocated(connect, images).saturating_sub(*before),
            *expected,
        ),
        Work::Revert {
            old_process,
            expected,
        } => process::find(id)
            .filter(|new| qcow2::is_local(connect) && Some(*new) != *old_process)
            .and_then(process::memory)
            .and_then(|memory| part(memory, *expected)),
    })
}

/// Why it cannot be in a snapshot, in plain words.
fn explain(domain: &Domain, error: &Error) -> Option<VcError> {
    let vm = definition(domain, 0).ok()?;
    let is_running = domain.is_active().ok()?;
    let message = error.message();
    let text = if message.contains("pflash") || message.contains("nvram") {
        gettext(
            "The UEFI settings of this virtual machine are in the raw format, so an internal snapshot is not possible while it is on. Shut it down first, or take an external one.",
        )
    } else if is_running && is_passthrough(&vm) {
        gettext(
            "This virtual machine uses a device or a folder of the host directly, and QEMU cannot save what is in there. Take an external snapshot without the memory, or shut it down first.",
        )
    } else if message.contains("nothing selected") || vm.disks().next().is_none() {
        gettext("This virtual machine has no disk that a snapshot could be saved in.")
    } else {
        return None;
    };
    Some(VcError::new(ErrorKind::Failed, text).with_detail(detail(error)))
}

/// Whether it has something whose state QEMU cannot save.
fn is_passthrough(vm: &DomainDef) -> bool {
    let devices = vm.element().find("devices");
    let mut devices = devices.into_iter().flat_map(|devices| devices.elements());
    devices.any(|device| matches!(device.name(), "hostdev" | "filesystem"))
}

fn revert(connect: &Connect, id: &VmId, name: &str, known: &Known) -> Result<(), VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let snapshot = find(&domain, name)?;
    let all = list(connect, id, known)?;
    let target = all.iter().find(|it| it.name == name);
    if is_mixed(&all) && target.is_some_and(|it| !it.is_external) {
        return Err(mixed());
    }
    let work = target.and_then(|it| it.memory_size).map(|expected| {
        let old_process = process::find(id);
        let work = Work::Revert {
            old_process,
            expected,
        };
        known.start(id, work)
    });
    wait_for_turn(id, known);
    let before = stored(connect, id);
    let was_suspended = has_managed_save(&domain).map_err(virt)?;
    let result = match snapshot.revert(0) {
        // Such as a suspended VM, or a snapshot that runs with other settings
        // than the VM does now. The user wants exactly that.
        Err(error) if error.code().is(ErrorNumber::SnapshotRevertRisky) => {
            tracing::info!("going back anyway: {error}");
            snapshot.revert(sys::VIR_DOMAIN_SNAPSHOT_REVERT_FORCE)
        }
        result => result,
    };
    drop(work);
    lock(&known.reverted).insert(id.clone(), Instant::now());
    result.map_err(virt)?;

    // Its memory does not fit to the disks any more.
    if was_suspended
        && has_managed_save(&domain).is_ok_and(|has_it| has_it)
        && let Err(error) = domain.managed_save_remove(0)
    {
        tracing::error!("Could not remove the old saved state: {error}");
        return Err(virt(error));
    }
    if let Some(before) = before
        && let Err(error) = keep_description(connect, id, &before)
    {
        tracing::warn!(
            "Could not keep what the app knows about a VM: {}",
            error.full_text()
        );
    }
    Ok(())
}

/// Waits until the VM may go back to a snapshot again.
fn wait_for_turn(id: &VmId, known: &Known) {
    let last = lock(&known.reverted).get(id).copied();
    let left = last.and_then(|last| BETWEEN_REVERTS.checked_sub(last.elapsed()));
    if let Some(left) = left {
        thread::sleep(left);
    }
}

/// The name, the folder and the notes of a VM are about the VM, and not a part
/// of the state that it goes back to.
fn keep_description(connect: &Connect, id: &VmId, before: &DomainDef) -> Result<(), VcError> {
    let now = stored(connect, id);
    let parts = |vm: &DomainDef| {
        let text = |text: Option<&str>| text.map(str::to_owned);
        (text(vm.title()), text(vm.description()), vm.app_data())
    };
    let (title, description, data) = parts(before);
    if now.is_none_or(|now| parts(&now) == parts(before)) {
        return Ok(());
    }
    manage::change(connect, id, |definition| {
        definition.set_title(title.as_deref());
        definition.set_description(description.as_deref());
        definition.set_app_data(&data);
    })
}

/// Some of both kinds. The app never makes that, but other programs can.
fn is_mixed(all: &[Snapshot]) -> bool {
    all.iter().any(|it| it.is_external) && all.iter().any(|it| !it.is_external)
}

fn mixed() -> VcError {
    VcError::new(
        ErrorKind::InvalidState,
        gettext(
            "This virtual machine has both internal and external snapshots, and this would destroy some of them.",
        ),
    )
}

fn delete(
    connect: &Connect,
    id: &VmId,
    name: &str,
    with_children: bool,
    known: &Known,
) -> Result<(), VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let snapshot = find(&domain, name)?;
    let all = list(connect, id, known)?;
    let is_external = all.iter().any(|it| it.name == name && it.is_external);
    if !is_external {
        let flags = match with_children {
            true => sys::VIR_DOMAIN_SNAPSHOT_DELETE_CHILDREN,
            false => 0,
        };
        return snapshot.delete(flags).map_err(virt);
    }
    if is_mixed(&all) {
        return Err(mixed());
    }
    if !with_children {
        if !can_delete_alone(&all, name) {
            return Err(VcError::new(
                ErrorKind::InvalidState,
                gettext("Other snapshots need the files of this one. Delete them first."),
            ));
        }
        return snapshot.delete(0).map_err(virt);
    }
    // libvirt only deletes one external snapshot at a time. Each one comes
    // after its parent, so from the end, nothing is based on them any more.
    let mut family = vec![name];
    for snapshot in &all {
        let parent = snapshot.parent.as_deref();
        if parent.is_some_and(|parent| family.contains(&parent)) {
            family.push(&snapshot.name);
        }
    }
    for name in family.into_iter().rev() {
        find(&domain, name)?.delete(0).map_err(virt)?;
    }
    Ok(())
}

impl SnapshotOps for LibvirtConnection {
    fn list(&self, vm: &VmId) -> BoxFuture<'static, Result<Vec<Snapshot>, VcError>> {
        let (id, known) = (vm.clone(), Arc::clone(&self.snapshots));
        let call = self.about(Call::poll("list snapshots"), vm);
        self.call(call, move |connect| list(connect, &id, &known))
    }

    fn take(&self, vm: &VmId, new: NewSnapshot) -> BoxFuture<'static, Result<String, VcError>> {
        let known = Arc::clone(&self.snapshots);
        // It may write the memory to the disk.
        self.change_as(Class::Save, "take snapshot", vm, move |connect, id| {
            take(connect, id, &new, &known)
        })
    }

    fn choices(&self, vm: &VmId) -> BoxFuture<'static, Result<SnapshotChoices, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::read("read snapshot choices"), vm);
        self.call(call, move |connect| choices(connect, &id))
    }

    fn progress(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<f64>, VcError>> {
        let (id, known) = (vm.clone(), Arc::clone(&self.snapshots));
        let call = self.about(Call::poll("read snapshot progress"), vm);
        self.call(call, move |connect| progress(connect, &id, &known))
    }

    fn revert(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<(), VcError>> {
        let (name, known) = (name.to_owned(), Arc::clone(&self.snapshots));
        self.change_as(
            Class::Start,
            "revert to snapshot",
            vm,
            move |connect, id| revert(connect, id, &name, &known),
        )
    }

    fn delete(
        &self,
        vm: &VmId,
        name: &str,
        with_children: bool,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        let (name, known) = (name.to_owned(), Arc::clone(&self.snapshots));
        self.change_as(Class::Start, "delete snapshot", vm, move |connect, id| {
            delete(connect, id, &name, with_children, &known)
        })
    }

    fn raw_config(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<String, VcError>> {
        let (id, name) = (vm.clone(), name.to_owned());
        let call = self.about(Call::read("read snapshot"), vm);
        self.call(call, move |connect| {
            let domain = lookup(connect, &id).map_err(virt)?;
            find(&domain, &name)?.xml_desc(0).map_err(virt)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_survive_the_description() {
        for title in ["Before the update", "plain", "Übung 1/2", "安装", "4.2"] {
            for description in [None, Some("One line"), Some("Two\n\nlines")] {
                let new = NewSnapshot {
                    title: title.into(),
                    description: description.map(str::to_owned),
                    kind: SnapshotKind::External,
                    with_memory: true,
                };
                let made = snapshot_name(title);
                for name in [made.clone(), format!("{made}_2")] {
                    assert!(name.chars().all(|c| c.is_ascii_graphic()), "{name}");
                    let stored = with_title(&name, &new).unwrap_or_default();
                    let found = texts(&name, &stored);
                    assert_eq!(found, (title, description.unwrap_or_default()));
                }
            }
        }
        // Those of other programs.
        assert_eq!(texts("before", ""), ("before", ""));
        assert_eq!(texts("before", "All\nis well"), ("before", "All\nis well"));
    }

    const DISKS: &str = "<disk device='disk'><driver type='raw'/>\
         <source file='/a/one.img'/><target dev='vda'/></disk>\
         <disk device='disk'><driver type='qcow2'/>\
         <source file='/a/two.qcow2'/><target dev='vdb'/></disk>\
         <disk device='cdrom'><source file='/a/cd.iso'/><target dev='sda'/></disk>";

    fn vm(disks: &str) -> DomainDef {
        let xml = format!("<domain><name>vm</name><devices>{disks}</devices></domain>");
        DomainDef::parse(xml).unwrap()
    }

    #[test]
    fn disks_and_other_snapshots_decide_the_kind() {
        let snapshot = |location: &str| {
            let xml = format!(
                "<domainsnapshot><name>a</name><memory snapshot='no'/><disks>\
                 <disk name='vda' snapshot='{location}'/></disks></domainsnapshot>"
            );
            SnapshotDef::parse(xml).unwrap()
        };
        let can = |disks: &str, others: &[SnapshotDef]| {
            let choices = choices_of(&vm(disks), others);
            let can = |kind| choices.why_not(kind).is_none();
            (can(SnapshotKind::External), can(SnapshotKind::Internal))
        };
        let qcow2 = DISKS.replace("raw", "qcow2");
        assert_eq!(can(&qcow2, &[]), (true, true));
        assert_eq!(can(&qcow2, &[snapshot("internal")]), (false, true));
        assert_eq!(can(&qcow2, &[snapshot("external")]), (true, false));
        assert_eq!(can(DISKS, &[]), (true, false));
        let block = qcow2.replacen("file=", "dev=", 1);
        assert_eq!(can(&block, &[]), (false, true));
        assert_eq!(can(&qcow2.replace("two", "one"), &[]), (false, true));
        let no_disk = choices_of(&vm(""), &[]);
        assert!(no_disk.no_external.unwrap().contains("no disk"));
        let raw = choices_of(&vm(DISKS), &[]).no_internal.unwrap();
        assert!(raw.contains("“vda”"), "{raw}");
    }

    #[test]
    fn only_disks_that_change_get_new_files() {
        let mut snapshot = SnapshotDef::new("new");
        add_files(&mut snapshot, &vm(DISKS), "new", true);
        let locations: Vec<_> = snapshot.disks().filter_map(|it| it.location()).collect();
        let (external, no) = (SnapshotLocation::External, SnapshotLocation::No);
        assert_eq!(locations, [external.clone(), external, no]);
        assert_eq!(snapshot.memory_file(), Some("/a/one.new.mem"));

        let mut snapshot = SnapshotDef::new("new");
        add_files(&mut snapshot, &vm(DISKS), "new", false);
        assert_eq!(snapshot.memory(), Some(SnapshotLocation::No));
        assert_eq!(snapshot.memory_file(), None);

        assert_eq!(without_extension("/a.b/c"), "/a.b/c");
        assert_eq!(without_extension("/a.b/.c"), "/a.b/.c");
        assert_eq!(without_extension("/a.b/c.d.e"), "/a.b/c.d");
    }
}
