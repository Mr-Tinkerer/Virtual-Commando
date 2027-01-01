// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Applies changed settings to a VM (doc 04, section 6).
//!
//! The new definition is stored first, which also lets libvirt check it. If
//! the VM is running, each change is then made there too where that is
//! possible. What is not possible stays a pending change, so a failure while
//! hot-plugging never loses an edit.

use gettextrs::gettext;
use virt::connect::Connect;
use virt::domain::Domain;
use virt::error::{Error, ErrorNumber};
use virt::storage_vol::StorageVol;
use virt::sys;
use virtual_commando_core::{ErrorKind, FixIt, VcError, VmId};
use virtual_commando_xml::{
    AppData, Change, Conflict, DeviceRef, DiskSource, DomainDef, Element, Firmware, Item,
    VolumeDef, diff, match_devices, merge, new_nvram_file, pending_changes, undo, undo_all,
};

use crate::domain::{DomainState, definition, has_managed_save, lookup, pending};
use crate::error::{FIX_SETTINGS, detail, from_virt};
use crate::outside::{missing_parts, other_parts, same_parts, saved_changes};
use crate::rename::{renamed_since, renamed_so_far};

const LIVE: u32 = sys::VIR_DOMAIN_AFFECT_LIVE;
const CONFIG: u32 = sys::VIR_DOMAIN_AFFECT_CONFIG;

/// Changes to a VM that are not applied yet. `LibvirtConnection::edit` makes
/// one.
#[derive(Clone, Debug)]
pub struct DomainEdit {
    /// The stored definition.
    base: DomainDef,
    /// The same with what another program changed only in the running VM.
    shown: DomainDef,
    /// Those changes, as in `DomainState`.
    outside: Vec<Change>,
    /// The stored definitions that the user knows and that there is, if another
    /// program changed it.
    saved_outside: Option<(DomainDef, DomainDef)>,
    /// Change this one.
    pub definition: DomainDef,
    /// Have libvirt refuse settings that it does not know. Without this, it
    /// drops them silently.
    pub validate: bool,
    keep: Vec<DeviceRef>,
    /// The names of the disks, the images behind them, and the new sizes.
    disk_sizes: Vec<(String, Option<DiskSource>, u64)>,
    new_volumes: Vec<NewVolume>,
    /// How many renamings of files it knows about.
    renamed: usize,
}

/// A disk image that `apply_changes` creates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewVolume {
    pub pool: String,
    /// Where it will be, which is what the disk has as its source.
    pub path: String,
    pub definition: VolumeDef,
}

impl DomainEdit {
    pub(crate) fn new(base: DomainDef) -> Self {
        Self {
            definition: base.clone(),
            shown: base.clone(),
            outside: Vec::new(),
            saved_outside: None,
            base,
            validate: true,
            keep: Vec::new(),
            disk_sizes: Vec::new(),
            new_volumes: Vec::new(),
            renamed: renamed_so_far(),
        }
    }

    /// As the settings show the VM, only for looking. `None` if it is not stored.
    pub fn of(state: &DomainState) -> Option<Self> {
        let mut edit = Self::new(state.inactive.clone()?);
        edit.show_outside(state);
        edit.follow_known(state);
        Some(edit)
    }

    pub(crate) fn read(connect: &Connect, id: &VmId) -> Result<Self, VcError> {
        // Files that get new names in between count as renamed later.
        let renamed = renamed_so_far();
        let mut edit = Self::new(read_for_edit(connect, id)?);
        edit.renamed = renamed;
        Ok(edit)
    }

    /// Takes over the names that the app gave the VM and its files since the
    /// edit started, so that they don't count as changes by another program.
    /// `saved` is the stored definition. Says whether anything was different.
    pub fn follow_rename(&mut self, saved: &DomainDef) -> bool {
        let old = (self.base.clone(), self.definition.clone());
        let so_far = renamed_so_far();
        for files in renamed_since(self.renamed, self.base.uuid()) {
            files.replace_in(&mut self.base);
            files.replace_in(&mut self.shown);
            files.replace_in(&mut self.definition);
            for (_, source, _) in &mut self.disk_sizes {
                source
                    .iter_mut()
                    .for_each(|source| files.replace_source(source));
            }
        }
        self.renamed = so_far;
        // Names that were edited as XML stay, and `apply` says if they clash.
        if self.definition.title() == self.base.title() {
            self.base.set_title(saved.title());
            self.shown.set_title(saved.title());
            self.definition.set_title(saved.title());
        }
        if self.definition.name() == self.base.name() {
            self.base.set_name(saved.name());
            self.shown.set_name(saved.name());
            self.definition.set_name(saved.name());
        }
        // The app itself changes what waits in the same way.
        let waiting = |definition: &DomainDef| {
            let data = definition.app_data();
            let names = (data.pending_rename, data.pending_file_name);
            (names, data.rename_files, data.keep_files)
        };
        if waiting(&self.definition) == waiting(&self.base) {
            for definition in [&mut self.base, &mut self.shown, &mut self.definition] {
                let mut data = definition.app_data();
                (
                    (data.pending_rename, data.pending_file_name),
                    data.rename_files,
                    data.keep_files,
                ) = waiting(saved);
                definition.set_app_data(&data);
            }
        }
        old != (self.base.clone(), self.definition.clone())
    }

    /// The definition that the edit started from. It has what another program
    /// changed only in the running VM.
    pub fn original(&self) -> &DomainDef {
        &self.shown
    }

    /// The stored definition from then, which the VM starts with next time.
    pub fn saved(&self) -> &DomainDef {
        &self.base
    }

    /// Shows what another program changed only in the running VM as if it was
    /// stored. Applying does not store it. Call it before changing anything.
    pub fn show_outside(&mut self, state: &DomainState) {
        let Some(running) = &state.running else {
            return;
        };
        self.outside.clone_from(&state.outside);
        // A device that is only stored stays, or it could not be changed.
        let shown = state.outside.iter().filter(|it| !it.is_added_device());
        let shown: Vec<_> = shown.cloned().collect();
        undo_all(running, &mut self.shown, |definition| {
            same_parts(pending_changes(running, definition), &shown)
        });
        self.definition = self.shown.clone();
    }

    /// What another program changed only in the running VM. The new places of
    /// the devices are those in `definition`. A removed device looks like a
    /// new one here, because it is only stored.
    pub fn outside_changes(&self) -> Vec<Change> {
        let gone = self.outside.iter().filter(|it| it.is_added_device());
        let place = |from: &DomainDef, change: &Change| match &change.item {
            Item::Device {
                old,
                new: Some(new),
            } => {
                let pairs = match_devices(from, &self.definition);
                partner(&pairs, new).map(|new| Item::Device {
                    old: old.clone(),
                    new: Some(new),
                })
            }
            Item::Device { .. } => None,
            item => Some(item.clone()),
        };
        let mut changes = Vec::new();
        for (from, change) in diff(&self.base, &self.shown)
            .iter()
            .map(|change| (&self.shown, change))
            .chain(gone.map(|change| (&self.base, change)))
        {
            if let Some(item) = place(from, change) {
                let values = change.values.clone();
                changes.push(Change { item, values });
            }
        }
        changes
    }

    /// Looks at who changed the stored definition again. Does not change what
    /// the edit has.
    pub fn follow_known(&mut self, state: &DomainState) {
        let known = state.known.clone().zip(state.inactive.clone());
        self.saved_outside = known.filter(|(known, inactive)| known != inactive);
    }

    /// What another program changed in the stored definition, and the user has
    /// not seen yet. Each one comes twice: for `saw_outside`, and with the new
    /// places of the devices in `definition`.
    pub fn saved_outside(&self) -> Vec<(Change, Change)> {
        let Some((known, inactive)) = &self.saved_outside else {
            return Vec::new();
        };
        let pairs = match_devices(inactive, &self.definition);
        let changes = saved_changes(known, inactive).into_iter();
        changes
            .filter_map(|change| {
                let mut here = change.clone();
                if let Item::Device { new: Some(new), .. } = &mut here.item {
                    // The user has removed it since then.
                    *new = partner(&pairs, new)?;
                }
                Some((change, here))
            })
            .collect()
    }

    /// The stored definition from before another program changed it.
    pub fn known(&self) -> Option<&DomainDef> {
        self.saved_outside.as_ref().map(|(known, _)| known)
    }

    /// `definition` without what was only changed in the running VM, unless
    /// the user changed that too.
    pub(crate) fn to_store(&self) -> DomainDef {
        let outside = diff(&self.base, &self.shown);
        let mut definition = self.definition.clone();
        undo_all(&self.base, &mut definition, |definition| {
            same_parts(diff(&self.base, definition), &outside)
        });
        definition
    }

    /// The running VM without what the user took back of the changes by
    /// another program. The stored definition has the old values already.
    pub(crate) fn without_taken_back(&self, live: &DomainDef) -> DomainDef {
        let mut wanted = live.clone();
        let outside = diff(&self.base, &self.shown);
        let in_live = match_devices(&self.shown, live);
        let left = diff(&self.base, &self.definition);
        for mut change in missing_parts(&outside, &left) {
            if let Item::Device { new, .. } = &mut change.item {
                let place = new.as_ref().and_then(|new| partner(&in_live, new));
                if place.is_none() {
                    continue;
                }
                *new = place;
            }
            undo(&self.base, &mut wanted, &change, None);
        }
        let in_definition = match_devices(&self.shown, &self.definition);
        let mut removed: Vec<_> = outside
            .iter()
            .filter_map(|change| match &change.item {
                Item::Device { old: None, new } => new.as_ref(),
                _ => None,
            })
            .filter(|new| partner(&in_definition, new).is_none() && !self.keep.contains(new))
            .filter_map(|new| partner(&in_live, new))
            .collect();
        // From the end, so that the other places stay right.
        removed.sort_by_key(|device| std::cmp::Reverse(device.index));
        for device in &removed {
            wanted.remove_device(device);
        }
        wanted
    }

    /// What is different so far, apart from disk sizes.
    pub fn changes(&self) -> Vec<Change> {
        diff(&self.shown, &self.definition)
    }

    /// Leaves a removed device in the running VM until that shuts down.
    /// `device` is its place in `original()`.
    pub fn keep_until_shutdown(&mut self, device: DeviceRef) {
        self.keep.push(device);
    }

    /// Whether anything is different, including disk sizes.
    pub fn is_changed(&self) -> bool {
        !self.disk_sizes.is_empty() || !self.changes().is_empty()
    }

    /// Makes a disk larger. `target` is its name in the VM, such as `vda`.
    pub fn grow_disk(&mut self, target: &str, bytes: u64) {
        self.keep_disk_size(target);
        let source = source_of(&self.definition, target);
        self.disk_sizes.push((target.into(), source, bytes));
    }

    /// Takes `grow_disk` back.
    pub fn keep_disk_size(&mut self, target: &str) {
        self.disk_sizes.retain(|(other, ..)| other != target);
    }

    /// Takes `grow_disk` back for disks that were removed or have another
    /// image by now. Call it after each change of `definition`.
    pub fn forget_old_disk_sizes(&mut self) {
        let definition = &self.definition;
        self.disk_sizes
            .retain(|(target, source, _)| source_of(definition, target) == *source);
    }

    /// Uses `definition` instead, which can have other names for the same
    /// disks. Their new sizes stay.
    pub fn replace_definition(&mut self, definition: DomainDef) {
        for (target, source, _) in &mut self.disk_sizes {
            if source_of(&definition, target) == *source {
                continue;
            }
            let mut disks = definition.disks();
            let same = disks.find(|disk| source.is_some() && disk.source() == *source);
            if let Some(name) = same.and_then(|disk| disk.target().map(str::to_owned)) {
                *target = name;
            }
        }
        self.definition = definition;
    }

    /// What `grow_disk` set.
    pub fn new_disk_size(&self, target: &str) -> Option<u64> {
        let mut sizes = self.disk_sizes.iter();
        sizes
            .find(|(other, ..)| other == target)
            .map(|(.., size)| *size)
    }

    /// Creates an image for a new disk, if a disk still uses it by then.
    pub fn create_volume(&mut self, volume: NewVolume) {
        // One that no disk uses any more can still have its place.
        self.new_volumes.retain(|other| other.path != volume.path);
        self.new_volumes.push(volume);
    }

    /// Changes an image that does not exist yet, and the disks that use it.
    pub fn replace_volume(&mut self, old_path: &str, new: NewVolume) {
        let is_old = |source: &DiskSource| matches!(source, DiskSource::File(path) | DiskSource::Block(path) if path == old_path);
        for mut disk in self.definition.disks_mut() {
            if disk.source().as_ref().is_some_and(is_old) {
                disk.set_source(Some(&DiskSource::File(new.path.clone())));
                disk.set_format(new.definition.format());
            }
        }
        self.new_volumes.retain(|volume| volume.path != old_path);
        self.new_volumes.push(new);
    }

    /// The images that do not exist yet.
    pub fn new_volumes(&self) -> impl Iterator<Item = &NewVolume> {
        self.new_volumes.iter().filter(|volume| {
            self.definition.disks().any(|disk| {
                matches!(
                    disk.source(),
                    Some(DiskSource::File(path) | DiskSource::Block(path)) if path == volume.path
                )
            })
        })
    }

    /// What the running VM only gets after it shuts down, once this edit is
    /// applied. `old` is a place in `state.running`, and `new` one in
    /// `definition`.
    pub fn waiting(&self, state: &DomainState) -> Vec<Change> {
        self.waiting_in(&self.definition, state)
    }

    /// Goes back to what the VM runs with, apart from what can change now.
    pub fn undo_waiting(&mut self, state: &DomainState) {
        if let Some(running) = &state.running {
            let mut definition = self.definition.clone();
            undo_all(running, &mut definition, |definition| {
                self.waiting_in(definition, state)
            });
            // Places of disks don't count as changes.
            definition.fit_scsi_addresses();
            self.definition = definition;
        }
    }

    fn waiting_in(&self, definition: &DomainDef, state: &DomainState) -> Vec<Change> {
        let (Some(running), true) = (&state.running, state.persistent) else {
            return Vec::new();
        };
        let mut changes = other_parts(pending_changes(running, definition), &state.outside);
        let base = match_devices(&self.shown, running);
        changes.retain(|change| {
            // It did not work before, and applying does not try it again.
            let waits_already = state.pending.iter().any(|pending| {
                let old = |item: &Item| match item {
                    Item::Device { old, .. } => old.clone(),
                    _ => None,
                };
                let same_item = match &change.item {
                    Item::Device { .. } => {
                        change.device_tag() == pending.device_tag()
                            && old(&change.item) == old(&pending.item)
                    }
                    item => *item == pending.item,
                };
                same_item && change.values == pending.values
            });
            let kept = match &change.item {
                Item::Device {
                    old: Some(old),
                    new: None,
                } => base.iter().any(|(base, live)| {
                    live.as_ref() == Some(old)
                        && base.as_ref().is_some_and(|base| self.keep.contains(base))
                }),
                _ => false,
            };
            waits_already || kept || !can_happen_now(running, definition, change)
        });
        changes
    }
}

/// Whether a running VM can get `change`, which is one from `running` to
/// `wanted`, without a restart. The guest can still refuse it.
fn can_happen_now(running: &DomainDef, wanted: &DomainDef, change: &Change) -> bool {
    match &change.item {
        item if is_metadata(item) => true,
        Item::Metadata(_) => false,
        Item::Setting(name) => {
            name == "vcpu"
                && change.only_touches(&["@current"])
                && running.max_vcpus() == wanted.max_vcpus()
        }
        Item::Device { old, new } => {
            let old = old.as_ref().and_then(|old| running.device(old));
            let new = new.as_ref().and_then(|new| wanted.device(new));
            match (old, new) {
                (Some(old), Some(_)) => can_update(old, change),
                (Some(device), None) | (None, Some(device)) => can_hot_plug(device),
                (None, None) => true,
            }
        }
    }
}

/// What happened to a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It is done.
    Applied,
    /// The guest was asked to let go of the device, and has not done so yet.
    Requested,
    /// It is stored, and happens when the VM next starts. The error is there
    /// when it could have worked right away, but did not.
    NextStart(Option<VcError>),
    /// It did not happen at all.
    Failed(VcError),
}

/// What `LibvirtConnection::apply_changes` did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub changes: Vec<(Change, Outcome)>,
    /// The disks that were to grow, by their names in the VM.
    pub disks: Vec<(String, Outcome)>,
}

impl ApplyReport {
    /// Whether the VM has to shut down for some of the changes.
    pub fn needs_shutdown(&self) -> bool {
        self.changes
            .iter()
            .any(|(_, outcome)| matches!(outcome, Outcome::NextStart(_)))
    }

    /// Whether some of it did not happen, and will not at the next start.
    pub fn has_failures(&self) -> bool {
        let changes = self.changes.iter().map(|(_, outcome)| outcome);
        let mut outcomes = changes.chain(self.disks.iter().map(|(_, outcome)| outcome));
        outcomes.any(|outcome| matches!(outcome, Outcome::Failed(_)))
    }
}

/// Reads what an edit starts from. That includes passwords, which would
/// otherwise get lost when the definition is stored again.
pub fn read_for_edit(connect: &Connect, id: &VmId) -> Result<DomainDef, VcError> {
    let virt = |error: Error| from_virt(&error);
    let domain = lookup(connect, id).map_err(virt)?;
    let mut flags = sys::VIR_DOMAIN_XML_SECURE;
    if domain.is_persistent().map_err(virt)? {
        flags |= sys::VIR_DOMAIN_XML_INACTIVE;
    }
    Ok(definition(&domain, flags)?)
}

pub fn apply(connect: &Connect, id: &VmId, edit: &DomainEdit) -> Result<ApplyReport, VcError> {
    let virt = |error: Error| from_virt(&error);
    let domain = lookup(connect, id).map_err(virt)?;
    let current = read_for_edit(connect, id)?;
    let mut edit = edit.clone();
    edit.follow_rename(&current);
    let edit = &edit;
    let wanted = merge(&edit.base, &edit.to_store(), &current).map_err(conflict)?;
    check_identity(&current, &wanted)?;
    let changes = diff(&current, &wanted);
    let active = domain.is_active().map_err(virt)?;
    let persistent = domain.is_persistent().map_err(virt)?;

    let outcomes = if changes.is_empty() {
        Vec::new()
    } else if !persistent {
        create_volumes(connect, edit)?;
        let live = Live {
            domain: &domain,
            before: &current,
            wanted: &wanted,
            stored: &wanted,
            keep: &[],
        };
        let failed = |outcome| match outcome {
            // There is no next start.
            Outcome::NextStart(reason) => {
                Outcome::Failed(reason.unwrap_or_else(VcError::unsupported))
            }
            outcome => outcome,
        };
        live.apply(&changes).into_iter().map(failed).collect()
    } else {
        let volumes = create_volumes(connect, edit)?;
        let stored = store(connect, &domain, &current, &wanted, &changes, edit.validate);
        if let Err(error) = stored {
            delete_volumes(&volumes);
            return Err(error);
        }
        if active {
            after_storing(&domain, edit, &current, &wanted, &changes)
        } else if has_managed_save(&domain).unwrap_or(false) {
            // It continues with the settings that it was saved with.
            vec![Outcome::NextStart(None); changes.len()]
        } else {
            vec![Outcome::Applied; changes.len()]
        }
    };
    let mut changes: Vec<_> = changes.into_iter().zip(outcomes).collect();
    if active && persistent {
        changes.extend(take_back(&domain, edit));
    }
    let disks = edit
        .disk_sizes
        .iter()
        .map(|(target, _, bytes)| {
            let result = grow_disk(connect, &domain, &wanted, active, target, *bytes);
            let outcome = result.map_or_else(Outcome::Failed, |()| Outcome::Applied);
            (target.clone(), outcome)
        })
        .collect();
    Ok(ApplyReport { changes, disks })
}

/// Takes back what another program changed only in the running VM, as far as
/// the user wants that.
fn take_back(domain: &Domain, edit: &DomainEdit) -> Vec<(Change, Outcome)> {
    if edit.outside.is_empty() {
        return Vec::new();
    }
    let before = match definition(domain, sys::VIR_DOMAIN_XML_SECURE) {
        Ok(before) => before,
        // The rest is stored already, and this still shows as different.
        Err(error) => {
            let error = VcError::from(error);
            tracing::warn!("Could not read what other programs changed: {error}");
            return Vec::new();
        }
    };
    let after = edit.without_taken_back(&before);
    let changes = diff(&before, &after);
    let live = Live {
        domain,
        before: &before,
        wanted: &after,
        stored: &after,
        keep: &[],
    };
    let outcomes = live.apply(&changes);
    changes.into_iter().zip(outcomes).collect()
}

/// Changes the devices of a running VM right away, and its stored definition
/// with them, so that both can be different before and the rest of it stays.
/// If the running VM can't do it, nothing changes.
///
/// `change` gets each of the two, and for the stored one also what the VM ran
/// with. An error of the kind `NotFound` means that a device is not there,
/// which is fine if only the stored definition lacks it.
pub fn change_now(
    connect: &Connect,
    id: &VmId,
    change: impl Fn(&mut DomainDef, Option<&DomainDef>) -> Result<(), VcError>,
) -> Result<(), VcError> {
    let virt = |error: Error| from_virt(&error);
    let domain = lookup(connect, id).map_err(virt)?;
    if !domain.is_active().map_err(virt)? {
        return Err(VcError::new(
            ErrorKind::InvalidState,
            gettext("The virtual machine is not running"),
        ));
    }
    let before = definition(&domain, sys::VIR_DOMAIN_XML_SECURE)?;
    let mut after = before.clone();
    change(&mut after, None)?;
    change_live(&domain, &before, &after)?;
    if !domain.is_persistent().map_err(virt)? {
        return Ok(());
    }

    let current = read_for_edit(connect, id)?;
    let mut wanted = current.clone();
    match change(&mut wanted, Some(&before)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?,
    }
    let changes = diff(&current, &wanted);
    if changes.is_empty() {
        return Ok(());
    }
    // Settings that were wrong before are not the fault of this change.
    let result = store(connect, &domain, &current, &wanted, &changes, false);
    if result.is_err()
        && let Err(error) = change_live(&domain, &after, &before)
    {
        tracing::warn!("Could not take the change back: {error}");
    }
    result
}

fn change_live(domain: &Domain, before: &DomainDef, after: &DomainDef) -> Result<(), VcError> {
    let live = Live {
        domain,
        before,
        wanted: after,
        stored: after,
        keep: &[],
    };
    for outcome in live.apply(&diff(before, after)) {
        match outcome {
            Outcome::Applied | Outcome::Requested => {}
            Outcome::NextStart(reason) => return Err(reason.unwrap_or_else(VcError::unsupported)),
            Outcome::Failed(error) => return Err(error),
        }
    }
    Ok(())
}

/// All or none of them.
pub(crate) fn create_volumes(
    connect: &Connect,
    edit: &DomainEdit,
) -> Result<Vec<StorageVol>, VcError> {
    let mut created = Vec::new();
    for volume in edit.new_volumes() {
        match create_volume(connect, volume) {
            Ok(volume) => created.push(volume),
            Err(error) => {
                delete_volumes(&created);
                return Err(error);
            }
        }
    }
    Ok(created)
}

/// Fails when a volume with this name exists.
fn create_volume(connect: &Connect, volume: &NewVolume) -> Result<StorageVol, VcError> {
    let virt = |error: Error| from_virt(&error);
    let pool = connect
        .lookup_storage_pool_by_name(&volume.pool)
        .map_err(virt)?;
    let created = StorageVol::create_xml(&pool, &volume.definition.xml(), 0).map_err(virt)?;
    let path = created.path().map_err(virt);
    match path {
        Ok(path) if path == volume.path => Ok(created),
        other => {
            delete_volumes(&[created]);
            Err(other.map_or_else(
                |error| error,
                |path| VcError::internal(format!("the new disk is at {path}")),
            ))
        }
    }
}

/// Only for volumes that this call created, so that nothing is in them.
pub(crate) fn delete_volumes(volumes: &[StorageVol]) {
    for volume in volumes {
        if let Err(error) = volume.delete(0) {
            tracing::warn!("Could not delete an unused disk image: {error}");
        }
    }
}

fn conflict(Conflict(changes): Conflict) -> VcError {
    let paths: Vec<_> = changes
        .iter()
        .flat_map(|change| {
            let item = match &change.item {
                Item::Setting(name) => name.as_str(),
                Item::Metadata(namespace) => namespace,
                Item::Device { .. } => change.device_tag().unwrap_or_default(),
            };
            change
                .values
                .iter()
                .map(move |value| format!("{item} {}", value.path).trim_end().to_owned())
        })
        .collect();
    VcError::new(
        ErrorKind::Conflict,
        gettext("Another program changed the same settings of this virtual machine"),
    )
    .with_detail(virtual_commando_core::ErrorDetail {
        message: paths.join(", "),
        source: "virtual-commando".into(),
        code: "conflict".into(),
    })
}

/// With another UUID, libvirt would make a second VM.
fn check_identity(current: &DomainDef, wanted: &DomainDef) -> Result<(), VcError> {
    if current.uuid() == wanted.uuid() && current.name() == wanted.name() {
        return Ok(());
    }
    Err(VcError::new(
        ErrorKind::Unsupported,
        gettext("The name and UUID of a virtual machine cannot be changed in its settings"),
    ))
}

fn store(
    connect: &Connect,
    domain: &Domain,
    current: &DomainDef,
    wanted: &DomainDef,
    changes: &[Change],
    validate: bool,
) -> Result<(), VcError> {
    // Moving a VM to another folder should not touch the rest of it.
    if changes.iter().all(|change| is_metadata(&change.item)) {
        for change in changes {
            if let Err(error) = set_metadata(domain, wanted, &change.item, CONFIG) {
                // All or nothing, as with a new definition.
                for change in changes {
                    let _ = set_metadata(domain, current, &change.item, CONFIG);
                }
                return Err(from_virt(&error));
            }
        }
        return Ok(());
    }
    let stored = define(connect, wanted, changes, validate)?;
    let result = use_new_nvram(connect, &stored, current, wanted);
    if result.is_err() {
        // All or nothing. It worked with these before.
        let _ = connect.define_domain_xml_flags(&current.xml(), 0);
    }
    result
}

fn define(
    connect: &Connect,
    wanted: &DomainDef,
    changes: &[Change],
    validate: bool,
) -> Result<Domain, VcError> {
    let flags = if validate {
        sys::VIR_DOMAIN_DEFINE_VALIDATE
    } else {
        0
    };
    connect
        .define_domain_xml_flags(&wanted.xml(), flags)
        .map_err(|error| {
            use ErrorNumber as E;
            match error.code().known() {
                Some(
                    E::XmlError
                    | E::XmlDetail
                    | E::XmlInvalidSchema
                    | E::ConfigUnsupported
                    | E::InvalidArg
                    | E::InternalError,
                ) => VcError::new(
                    ErrorKind::Failed,
                    gettext(
                        "libvirt does not accept these settings. Its reason is under “Details”.",
                    ),
                )
                .with_detail(detail(&error)),
                Some(E::OperationFailed) => no_firmware(wanted, changes)
                    .map_or_else(|| from_virt(&error), |new| new.with_detail(detail(&error))),
                _ => from_virt(&error),
            }
        })
}

/// Stores a VM that does not exist yet, or nothing.
pub(crate) fn define_new(
    connect: &Connect,
    wanted: &DomainDef,
    validate: bool,
) -> Result<(), VcError> {
    // As if all of it was changed, so that the errors can say what is wrong.
    let firmware = Change {
        item: Item::Setting("os".into()),
        values: Vec::new(),
    };
    let stored = define(connect, wanted, &[firmware], validate)?;
    let name = wanted.name().unwrap_or_default();
    let empty = Element::new("domain").with("name", name).to_string();
    let empty = DomainDef::parse(empty).map_err(|error| VcError::internal(error.to_string()))?;
    let result = use_new_nvram(connect, &stored, &empty, wanted);
    if result.is_err()
        && let Err(error) = stored.undefine_flags(sys::VIR_DOMAIN_UNDEFINE_KEEP_NVRAM)
    {
        tracing::warn!("Could not remove the definition of a new VM: {error}");
    }
    result
}

/// Without a name for the file with the UEFI settings, libvirt takes its usual
/// one. It does not touch a file that is there from an earlier time, which can
/// be without the keys for Secure Boot. So new firmware gets another name then.
fn use_new_nvram(
    connect: &Connect,
    stored: &Domain,
    current: &DomainDef,
    wanted: &DomainDef,
) -> Result<(), VcError> {
    let has_name = |definition: &DomainDef| {
        let nvram = definition.element().find("os/nvram");
        nvram.is_some_and(|it| !it.text().trim().is_empty() || it.find("source").is_some())
    };
    let was_chosen = wanted.firmware() != current.firmware() || has_name(current);
    if has_name(wanted) || !was_chosen {
        return Ok(());
    }
    let flags = sys::VIR_DOMAIN_XML_INACTIVE | sys::VIR_DOMAIN_XML_SECURE;
    let mut definition = definition(stored, flags)?;
    let Some(path) = definition.nvram().map(str::to_owned) else {
        return Ok(());
    };
    let is_local = connect.uri().is_ok_and(|uri| uri.contains(":///"));
    let is_free = is_local
        && std::fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    // Without an answer, the file may be there.
    if is_free {
        return Ok(());
    }
    let Some(new) = new_nvram_file(&path) else {
        return Ok(());
    };
    tracing::info!("the usual file for the UEFI settings may be an old one, so it gets a new name");
    definition.set_nvram(&new);
    connect
        .define_domain_xml_flags(&definition.xml(), 0)
        .map(drop)
        .map_err(|error| from_virt(&error))
}

/// Why libvirt could not find a firmware image. It has no error code of its
/// own for that, and its message can be translated.
fn no_firmware(wanted: &DomainDef, changes: &[Change]) -> Option<VcError> {
    let is_new = changes
        .iter()
        .any(|change| change.item == Item::Setting("os".into()));
    if !is_new || wanted.element().get("os@firmware").is_none() {
        return None;
    }
    let (summary, text) = if wanted.firmware() == Some(Firmware::Uefi { secure_boot: true }) {
        (
            gettext(
                "The host has no UEFI firmware with Secure Boot keys that fits this virtual machine.",
            ),
            gettext(
                "Choose another firmware. “UEFI · No Secure Boot Keys” may work, but it starts any system until keys are added to it.",
            ),
        )
    } else {
        (
            gettext("The host has no firmware of this kind that fits this virtual machine."),
            gettext(
                "Choose another firmware, or install the package with UEFI firmware on the host.",
            ),
        )
    };
    Some(VcError::new(ErrorKind::Failed, summary).with_fix(FixIt {
        id: FIX_SETTINGS,
        text,
        page: Some("overview".into()),
    }))
}

/// What only describes a VM. QEMU knows nothing of it.
pub(crate) fn is_metadata(item: &Item) -> bool {
    match item {
        Item::Setting(name) => matches!(name.as_str(), "title" | "description"),
        Item::Metadata(_) => true,
        Item::Device { .. } => false,
    }
}

fn set_metadata(domain: &Domain, wanted: &DomainDef, item: &Item, flags: u32) -> Result<(), Error> {
    let (kind, value, key, uri) = match item {
        Item::Metadata(namespace) => {
            let prefix = wanted.metadata(namespace).map(Element::prefix);
            // libvirt cannot use an empty prefix.
            let prefix = prefix.filter(|prefix| !prefix.is_empty());
            let key = if namespace == AppData::NAMESPACE {
                AppData::PREFIX
            } else {
                prefix.unwrap_or("ns")
            };
            let value = wanted.plain_metadata(namespace);
            let key = value.is_some().then_some(key);
            let kind = sys::VIR_DOMAIN_METADATA_ELEMENT;
            (kind, value, key, Some(namespace.as_str()))
        }
        Item::Setting(name) if name == "title" => {
            let title = wanted.title().map(str::to_owned);
            (sys::VIR_DOMAIN_METADATA_TITLE, title, None, None)
        }
        _ => {
            let description = wanted.description().map(str::to_owned);
            let kind = sys::VIR_DOMAIN_METADATA_DESCRIPTION;
            (kind, description, None, None)
        }
    };
    domain.set_metadata(kind as i32, value.as_deref(), key, uri, flags)
}

/// Makes the stored changes in the running VM too.
fn after_storing(
    domain: &Domain,
    edit: &DomainEdit,
    current: &DomainDef,
    wanted: &DomainDef,
    changes: &[Change],
) -> Vec<Outcome> {
    // libvirt fills in more, such as the address of a new network card.
    let flags = sys::VIR_DOMAIN_XML_INACTIVE | sys::VIR_DOMAIN_XML_SECURE;
    let stored = match definition(domain, flags) {
        Ok(stored) => stored,
        Err(error) => {
            let reason = Some(VcError::from(error));
            return vec![Outcome::NextStart(reason); changes.len()];
        }
    };
    let keep: Vec<_> = match_devices(&edit.shown, current)
        .into_iter()
        .filter(|(base, _)| base.as_ref().is_some_and(|base| edit.keep.contains(base)))
        .filter_map(|(_, current)| current)
        .collect();
    let live = Live {
        domain,
        before: current,
        wanted,
        stored: &stored,
        keep: &keep,
    };
    live.apply(changes)
}

/// Changes a running VM.
struct Live<'a> {
    domain: &'a Domain,
    /// The definition that the changes start from.
    before: &'a DomainDef,
    /// The definition with the changes, as we wrote it.
    wanted: &'a DomainDef,
    /// The same, as libvirt stored it.
    stored: &'a DomainDef,
    /// Devices of `before` that stay until the VM shuts down.
    keep: &'a [DeviceRef],
}

/// Finds the partner of a device in the result of `match_devices`.
fn partner(
    pairs: &[(Option<DeviceRef>, Option<DeviceRef>)],
    device: &DeviceRef,
) -> Option<DeviceRef> {
    let pair = pairs.iter().find(|(from, _)| from.as_ref() == Some(device));
    pair.and_then(|(_, to)| to.clone())
}

impl Live<'_> {
    fn read(&self) -> Result<DomainDef, VcError> {
        Ok(definition(self.domain, sys::VIR_DOMAIN_XML_SECURE)?)
    }

    /// The outcomes are in the order of `changes`.
    fn apply(&self, changes: &[Change]) -> Vec<Outcome> {
        let mut order: Vec<usize> = (0..changes.len()).collect();
        // Removing first makes room, and disks need their controller.
        order.sort_by_key(|index| {
            let change = &changes[*index];
            match change.device_tag() {
                _ if change.is_removed_device() => 0,
                Some("controller") => 1,
                _ => 2,
            }
        });
        let mut outcomes = vec![Outcome::NextStart(None); changes.len()];
        for index in order {
            outcomes[index] = self
                .apply_one(&changes[index])
                .unwrap_or_else(|error| Outcome::NextStart(Some(error)));
        }
        outcomes
    }

    fn apply_one(&self, change: &Change) -> Result<Outcome, VcError> {
        match &change.item {
            item if is_metadata(item) => {
                set_metadata(self.domain, self.wanted, item, LIVE)
                    .map_err(|error| from_virt(&error))?;
                Ok(Outcome::Applied)
            }
            Item::Setting(name) => self.apply_setting(name, change),
            Item::Metadata(_) => Ok(Outcome::NextStart(None)),
            Item::Device { old, new } => self.apply_device(old.as_ref(), new.as_ref(), change),
        }
    }

    fn apply_setting(&self, name: &str, change: &Change) -> Result<Outcome, VcError> {
        let live = self.read()?;
        match name {
            "currentMemory" => {
                let bytes = self.wanted.memory().unwrap_or_default();
                if live.max_memory().is_none_or(|max| bytes > max) {
                    return Ok(Outcome::NextStart(None));
                }
                self.domain
                    .set_memory_flags(bytes / 1024, LIVE)
                    .map_err(|error| from_virt(&error))?;
                Ok(Outcome::Applied)
            }
            "vcpu" if live.max_vcpus() == self.wanted.max_vcpus() => {
                let count = self.wanted.vcpus();
                if count != live.vcpus() {
                    self.domain
                        .set_vcpus_flags(count, LIVE)
                        .map_err(|error| from_virt(&error))?;
                }
                // The rest is which host processors to use.
                Ok(if change.only_touches(&["@current"]) {
                    Outcome::Applied
                } else {
                    Outcome::NextStart(None)
                })
            }
            _ => {
                let waits = pending(self.domain, &live, self.stored)
                    .iter()
                    .any(|pending| pending.item == change.item);
                Ok(if waits {
                    Outcome::NextStart(None)
                } else {
                    Outcome::Applied
                })
            }
        }
    }

    fn apply_device(
        &self,
        old: Option<&DeviceRef>,
        new: Option<&DeviceRef>,
        change: &Change,
    ) -> Result<Outcome, VcError> {
        let live = self.read()?;
        let Some(new) = new else {
            let Some(old) = old else {
                return Ok(Outcome::Applied);
            };
            return self.detach(&live, old);
        };
        let stored = partner(&match_devices(self.wanted, self.stored), new);
        let Some(stored) = stored else {
            // libvirt merged it with something else.
            return Ok(Outcome::NextStart(None));
        };
        let waiting = pending(self.domain, &live, self.stored);
        let waits = waiting.iter().find_map(|change| match &change.item {
            Item::Device { old, new } if new.as_ref() == Some(&stored) => Some(old),
            _ => None,
        });
        let (Some(in_live), Some(element)) = (waits, self.stored.device(&stored)) else {
            // For example, because this undoes a pending change.
            return Ok(Outcome::Applied);
        };
        match in_live {
            None => {
                if !can_hot_plug(element) {
                    return Ok(Outcome::NextStart(None));
                }
                let mut element = element.clone();
                let chosen = self.wanted.device(new);
                if chosen.is_some_and(|chosen| chosen.find("address").is_none()) {
                    // It is free in the stored definition, but may not be here.
                    element.remove("address");
                }
                self.domain
                    .attach_device_flags(&element.to_string(), LIVE)
                    .map_err(|error| from_virt(&error))?;
            }
            Some(in_live) => {
                let Some(running) = live.device(in_live) else {
                    return Ok(Outcome::NextStart(None));
                };
                if !can_update(running, change) {
                    return Ok(Outcome::NextStart(None));
                }
                let updated = transplant(running, element, change);
                self.domain
                    .update_device_flags(&updated.to_string(), LIVE)
                    .map_err(|error| from_virt(&error))?;
            }
        }
        Ok(Outcome::Applied)
    }

    fn detach(&self, live: &DomainDef, old: &DeviceRef) -> Result<Outcome, VcError> {
        let find = |live: &DomainDef| {
            let device = partner(&match_devices(self.before, live), old)?;
            live.device(&device).cloned()
        };
        let Some(running) = find(live) else {
            return Ok(Outcome::Applied);
        };
        if self.keep.contains(old) || !can_hot_plug(&running) {
            return Ok(Outcome::NextStart(None));
        }
        self.domain
            .detach_device_flags(&running.to_string(), LIVE)
            .map_err(|error| from_virt(&error))?;
        // libvirt waits a few seconds for the guest, and says nothing if that
        // was not enough.
        let alias = |device: &Element| device.get("alias@name").map(str::to_owned);
        let alias_before = alias(&running);
        let gone = !self
            .read()?
            .devices()
            .any(|device| device.name() == running.name() && alias(device) == alias_before);
        Ok(if gone {
            Outcome::Applied
        } else {
            Outcome::Requested
        })
    }
}

/// Whether libvirt's QEMU driver can add and remove this kind of device while
/// the VM runs. Trying the others would only give confusing errors.
pub fn can_hot_plug(device: &Element) -> bool {
    match device.name() {
        "disk" => {
            !matches!(device.get("@device"), Some("cdrom" | "floppy"))
                && matches!(device.get("target@bus"), Some("virtio" | "scsi" | "usb"))
        }
        "controller" => device.get("@type") == Some("scsi"),
        "input" => matches!(device.get("@bus"), Some("usb" | "virtio")),
        "interface" | "hostdev" | "redirdev" | "channel" | "rng" | "filesystem" | "memory"
        | "shmem" | "watchdog" | "vsock" | "lease" => true,
        _ => false,
    }
}

/// Whether the change can be made to the device while the VM runs.
fn can_update(device: &Element, change: &Change) -> bool {
    match device.name() {
        "disk" => {
            matches!(device.get("@device"), Some("cdrom" | "floppy"))
                && change.only_touches(&["@type", "source", "driver@type", "backingStore"])
        }
        "interface" => change.only_touches(&[
            "@type",
            "source",
            "link",
            "filterref",
            "bandwidth",
            "vlan",
            "virtualport",
        ]),
        "graphics" => change.only_touches(&["@passwd", "@passwdValidTo", "@connected"]),
        _ => false,
    }
}

/// `device` with the changed parts from `new`. The rest stays as it is in the
/// running VM, where some of it can already wait for the next start.
fn transplant(device: &Element, new: &Element, change: &Change) -> Element {
    let mut result = device.clone();
    let mut done: Vec<&str> = Vec::new();
    for value in &change.values {
        if value.path.starts_with('@') {
            result.set(&value.path, new.get(&value.path));
            continue;
        }
        let end = value.path.find(['/', '@', '[']);
        let name = &value.path[..end.unwrap_or(value.path.len())];
        if done.contains(&name) {
            continue;
        }
        done.push(name);
        result.remove_all(|child| child.name() == name);
        for child in new.all(name) {
            result.push(child.clone());
        }
    }
    result
}

fn source_of(definition: &DomainDef, target: &str) -> Option<DiskSource> {
    let mut disks = definition.disks();
    disks.find(|disk| disk.target() == Some(target))?.source()
}

fn grow_disk(
    connect: &Connect,
    domain: &Domain,
    definition: &DomainDef,
    active: bool,
    target: &str,
    bytes: u64,
) -> Result<(), VcError> {
    let virt = |error: Error| from_virt(&error);
    let check = |old: u64| {
        if bytes >= old {
            return Ok(());
        }
        Err(VcError::new(
            ErrorKind::Unsupported,
            gettext("A disk cannot be made smaller, because that would destroy its data"),
        ))
    };
    if active {
        // libvirt only knows the name, which can still have another image.
        let running = source_of(&crate::domain::definition(domain, 0)?, target);
        if running.is_some() && running != source_of(definition, target) {
            return Err(VcError::new(
                ErrorKind::InvalidState,
                gettext(
                    "The running virtual machine still uses another image for this disk. It can grow after the virtual machine shuts down.",
                ),
            ));
        }
        check(domain.block_info(target, 0).map_err(virt)?.capacity)?;
        return domain
            .block_resize(target, bytes, sys::VIR_DOMAIN_BLOCK_RESIZE_BYTES)
            .map_err(virt);
    }
    let volume = match source_of(definition, target) {
        Some(DiskSource::File(path) | DiskSource::Block(path)) => {
            connect.lookup_storage_vol_by_path(&path)
        }
        Some(DiskSource::Volume { pool, volume }) => connect
            .lookup_storage_pool_by_name(&pool)
            .and_then(|pool| pool.lookup_storage_vol_by_name(&volume)),
        Some(DiskSource::Other(_)) => return Err(VcError::unsupported()),
        None => {
            return Err(VcError::new(
                ErrorKind::NotFound,
                gettext("The virtual machine does not have this disk"),
            ));
        }
    };
    let volume = volume.map_err(|error| {
        if error.code().is(ErrorNumber::NoStorageVolume) {
            VcError::new(
                ErrorKind::NotFound,
                gettext("The disk is not in a storage pool, so it can only grow while the virtual machine runs"),
            )
            .with_detail(detail(&error))
        } else {
            from_virt(&error)
        }
    })?;
    check(volume.info().map_err(virt)?.capacity)?;
    volume.resize(bytes, 0).map_err(virt)
}
