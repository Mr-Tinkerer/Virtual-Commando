// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Taking snapshots of VMs and going back to them (doc 02, section 7). New ones
//! are internal, in the qcow2 images of the disks.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use gettextrs::gettext;
use virt::connect::Connect;
use virt::domain::Domain;
use virt::domain_snapshot::DomainSnapshot;
use virt::error::{Error, ErrorNumber};
use virt::sys;
use virtual_commando_core::{
    BoxFuture, ErrorKind, NewSnapshot, Snapshot, SnapshotOps, Time, VcError, VmId, VmState,
    free_name, snapshot_name,
};
use virtual_commando_xml::{DiskFormat, DomainDef, SnapshotDef, SnapshotLocation};

use crate::call::Call;
use crate::connection::LibvirtConnection;
use crate::domain::{definition, has_managed_save, lookup, stored};
use crate::error::{detail, from_virt};
use crate::manage;
use crate::qcow2;
use crate::workers::Class;

/// libvirt names the new file of a disk after the time in seconds when it goes
/// back to an external snapshot. So two in the same second want the same file,
/// and the second one fails (issue #50).
const BETWEEN_REVERTS: Duration = Duration::from_millis(1100);

/// What the connection remembers about snapshots.
#[derive(Default)]
pub struct Known {
    /// When each VM last went back to one.
    reverted: Mutex<HashMap<VmId, Instant>>,
    /// The size of the memory in each one. It never changes, and finding it out
    /// means reading the disk image.
    sizes: Mutex<HashMap<SnapshotKey, Option<u64>>>,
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
    let mut sizes = known.sizes.lock().unwrap_or_else(PoisonError::into_inner);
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

fn take(connect: &Connect, id: &VmId, new: &NewSnapshot) -> Result<String, VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let mut others = Vec::new();
    for snapshot in domain.list_all_snapshots(0).map_err(virt)? {
        match read(&snapshot) {
            // Another program has deleted it meanwhile.
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            result => others.push(result?),
        }
    }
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
        return Err(VcError::new(
            ErrorKind::InvalidState,
            gettext("A suspended virtual machine cannot be in a snapshot. Resume it first."),
        ));
    }
    let is_taken = |made: &str| others.iter().any(|it| name(it) == made);
    let name = free_name(snapshot_name(&new.title), is_taken);
    let mut definition = SnapshotDef::new(&name);
    definition.set_description(with_title(&name, new).as_deref());
    // If it fails half way, nothing stays behind.
    domain
        .create_snapshot_xml(&definition.xml(), 0)
        .map(|_| name)
        .map_err(|error| explain(&domain, &error).unwrap_or_else(|| virt(error)))
}

/// Why it cannot be in a snapshot, in plain words.
fn explain(domain: &Domain, error: &Error) -> Option<VcError> {
    let vm = definition(domain, 0).ok()?;
    let is_running = domain.is_active().ok()?;
    let message = error.message();
    let text = if let Some(disk) = vm.disks().find(|disk| {
        let is_plain = disk.format() != Some(DiskFormat::Qcow2);
        let is_written = !disk.read_only() && !disk.is_removable();
        is_written && is_plain && disk.element().attribute("snapshot") != Some("no")
    }) {
        gettext(
            "The disk “{disk}” is not in the qcow2 format, and only those can have snapshots. Convert it, or remove it from the virtual machine.",
        )
        .replace("{disk}", disk.target().unwrap_or_default())
    } else if message.contains("pflash") || message.contains("nvram") {
        gettext(
            "The UEFI settings of this virtual machine are in the raw format, so a snapshot is not possible while it is on. Shut it down first.",
        )
    } else if is_running && is_passthrough(&vm) {
        gettext(
            "This virtual machine uses a device or a folder of the host directly, and QEMU cannot save what is in there. Shut it down first.",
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
    let mut reverted = known
        .reverted
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    reverted.insert(id.clone(), Instant::now());
    drop(reverted);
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
    let reverted = known.reverted.lock();
    let last = reverted
        .unwrap_or_else(PoisonError::into_inner)
        .get(id)
        .copied();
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

fn delete(connect: &Connect, id: &VmId, name: &str, with_children: bool) -> Result<(), VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let snapshot = find(&domain, name)?;
    let flags = match with_children {
        true => sys::VIR_DOMAIN_SNAPSHOT_DELETE_CHILDREN,
        false => 0,
    };
    snapshot.delete(flags).map_err(virt)
}

impl SnapshotOps for LibvirtConnection {
    fn list(&self, vm: &VmId) -> BoxFuture<'static, Result<Vec<Snapshot>, VcError>> {
        let (id, known) = (vm.clone(), Arc::clone(&self.snapshots));
        let call = self.about(Call::poll("list snapshots"), vm);
        self.call(call, move |connect| list(connect, &id, &known))
    }

    fn take(&self, vm: &VmId, new: NewSnapshot) -> BoxFuture<'static, Result<String, VcError>> {
        // It may write the memory to the disk.
        self.change_as(Class::Save, "take snapshot", vm, move |connect, id| {
            take(connect, id, &new)
        })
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
        let name = name.to_owned();
        self.change_as(Class::Start, "delete snapshot", vm, move |connect, id| {
            delete(connect, id, &name, with_children)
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
}
