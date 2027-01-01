// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Storage pools and their volumes: what the Storage page shows and does.

use std::collections::HashSet;
use std::io;

use gettextrs::gettext;
use virt::connect::Connect;
use virt::error::Error;
use virt::storage_pool::StoragePool;
use virt::storage_vol::StorageVol;
use virt::sys;
use virtual_commando_core::job::{JobHandle, JobSpec, JobStep};
use virtual_commando_core::{BoxFuture, ErrorKind, KeepReason, VcError, VmId};
use virtual_commando_xml::{DiskFormat, PoolDef, VolumeDef, VolumeType};

use crate::call::Call;
use crate::connection::LibvirtConnection;
use crate::delete::{Users, has_host_files, is_temporary_pool, with_volume};
use crate::object_error::{self, pool as virt_pool, volume as virt_volume};
use crate::usage::{Usage, VolumeRole};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolState {
    pub uuid: String,
    pub name: String,
    pub active: bool,
    /// Whether it is still there after it stops.
    pub persistent: bool,
    pub autostart: bool,
    pub definition: PoolDef,
}

impl PoolState {
    fn read(pool: &StoragePool) -> Result<Self, VcError> {
        let persistent = pool.is_persistent().map_err(virt_pool)?;
        let xml = pool.xml_desc(0).map_err(virt_pool)?;
        Ok(Self {
            uuid: pool.uuid_string().map_err(virt_pool)?,
            name: pool.name().map_err(virt_pool)?,
            active: pool.is_active().map_err(virt_pool)?,
            persistent,
            autostart: persistent && pool.autostart().map_err(virt_pool)?,
            definition: PoolDef::parse(xml)
                .map_err(|error| VcError::internal(error.to_string()))?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeState {
    pub definition: VolumeDef,
    pub role: VolumeRole,
    /// The VMs that refer to it, also through an image that is based on it.
    pub vms: Vec<VmId>,
    /// The names of the images that are based on it.
    pub overlays: Vec<String>,
    /// The name of the volume in the same pool that it is based on.
    pub base: Option<String>,
}

impl VolumeState {
    pub fn name(&self) -> &str {
        self.definition.name().unwrap_or_default()
    }

    /// Whether it has contents that the app can change, and is not a folder.
    pub fn is_file(&self) -> bool {
        matches!(
            self.definition.kind(),
            None | Some(VolumeType::File | VolumeType::Block)
        )
    }
}

pub fn lookup(connect: &Connect, uuid: &str) -> Result<StoragePool, VcError> {
    connect
        .lookup_storage_pool_by_uuid_string(uuid)
        .map_err(virt_pool)
}

pub fn lookup_volume(connect: &Connect, pool: &str, name: &str) -> Result<StorageVol, VcError> {
    lookup(connect, pool)?
        .lookup_storage_vol_by_name(name)
        .map_err(virt_volume)
}

pub fn read_volume(volume: &StorageVol) -> Result<VolumeDef, VcError> {
    let xml = volume.xml_desc(0).map_err(virt_volume)?;
    VolumeDef::parse(xml).map_err(|error| VcError::internal(error.to_string()))
}

fn list(connect: &Connect) -> Result<Vec<PoolState>, VcError> {
    let mut found = Vec::new();
    for pool in connect.list_all_storage_pools(0).map_err(virt_pool)? {
        match PoolState::read(&pool) {
            Ok(state) if is_temporary_pool(&state.name) => {}
            Ok(state) => found.push(state),
            // It was deleted just now.
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    // The one that most people have comes first.
    found.sort_by_key(|pool| {
        let name = pool.name.to_lowercase();
        (name != "default", name, pool.uuid.clone())
    });
    Ok(found)
}

/// Looks for files that other programs added or deleted.
pub fn refresh(connect: &Connect, pool: &StoragePool) -> Result<(), VcError> {
    let xml = pool.xml_desc(0).map_err(virt_pool)?;
    let definition = PoolDef::parse(xml).ok();
    let folder = definition.as_ref().and_then(PoolDef::path);
    // Such as on a drive that is not connected. libvirt would stop the pool.
    let is_gone = |folder| {
        std::fs::metadata(folder).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    };
    if has_host_files(connect) && folder.is_some_and(is_gone) {
        return Err(VcError::new(
            ErrorKind::Failed,
            gettext(
                "The folder of this storage pool is missing. It could be on a drive that is not connected.",
            ),
        ));
    }
    pool.refresh(0).map_err(virt_pool)
}

fn volumes(connect: &Connect, uuid: &str) -> Result<Vec<VolumeState>, VcError> {
    let pool = lookup(connect, uuid)?;
    if let Err(error) = refresh(connect, &pool) {
        // For example, while something is being created there. What libvirt
        // knows is still better than nothing.
        if error.kind() != ErrorKind::Conflict {
            return Err(error);
        }
    }
    let usage = Usage::read(connect)?;
    let volumes = pool.list_all_volumes(0).map_err(virt_pool)?;
    let mut found: Vec<_> = volumes
        .iter()
        // It can be deleted at any time.
        .filter_map(|volume| read_volume(volume).ok())
        .map(|definition| VolumeState {
            role: usage.role(&definition),
            vms: usage.vms(&definition),
            overlays: usage.overlays(&definition),
            base: None,
            definition,
        })
        .collect();
    let bases: Vec<_> = found
        .iter()
        .map(|volume| {
            let mut others = found.iter();
            let base = others.find(|other| usage.is_base(&other.definition, &volume.definition));
            base.map(|base| base.name().to_owned())
        })
        .collect();
    for (volume, base) in found.iter_mut().zip(bases) {
        volume.base = base;
    }
    found.sort_by_key(|volume| volume.name().to_lowercase());
    Ok(found)
}

fn create_folder(
    connect: &Connect,
    name: &str,
    path: &str,
    autostart: bool,
) -> Result<String, VcError> {
    let conflict = |text| VcError::new(ErrorKind::Conflict, text);
    // Defining it again would change the other one.
    if connect.lookup_storage_pool_by_name(name).is_ok() {
        return Err(conflict(gettext(
            "There is already a storage pool with this name",
        )));
    }
    let is_same = |pool: &PoolState| {
        let other = pool.definition.path();
        other.is_some_and(|other| other.trim_end_matches('/') == path.trim_end_matches('/'))
    };
    if list(connect)?.iter().any(is_same) {
        return Err(conflict(gettext(
            "Another storage pool already has this folder",
        )));
    }
    let definition = PoolDef::new_directory(name, path);
    let pool = connect
        .define_storage_pool_xml(&definition.xml(), 0)
        .map_err(virt_pool)?;
    let result = (|| {
        // Makes the folder if it does not exist.
        pool.build(0)?;
        pool.create(0)?;
        if autostart {
            pool.set_autostart(true)?;
        }
        pool.uuid_string()
    })();
    result.map_err(|error: Error| {
        // It would stay there without having worked once.
        let _ = pool.destroy();
        if let Err(error) = pool.undefine() {
            tracing::warn!("Could not remove a new storage pool: {error}");
        }
        virt_pool(error)
    })
}

/// The files stay.
fn delete_pool(connect: &Connect, uuid: &str) -> Result<(), VcError> {
    let pool = lookup(connect, uuid)?;
    let persistent = pool.is_persistent().map_err(virt_pool)?;
    if pool.is_active().map_err(virt_pool)? {
        pool.destroy().map_err(virt_pool)?;
    }
    if persistent {
        pool.undefine().map_err(virt_pool)?;
    }
    Ok(())
}

/// Why a volume should stay as it is. Looks at everything on the host, which
/// can take a moment.
fn reason_to_keep(
    connect: &Connect,
    definition: &VolumeDef,
) -> Result<Option<KeepReason>, VcError> {
    let usage = Usage::read(connect)?;
    if let Some(vm) = usage.vms(definition).first() {
        let domain = connect.lookup_domain_by_uuid_string(vm.as_str());
        let name = domain.and_then(|domain| domain.name());
        return Ok(Some(KeepReason::UsedBy(
            name.unwrap_or_else(|_| vm.to_string()),
        )));
    }
    if let Some(overlay) = usage.overlays(definition).first() {
        return Ok(Some(KeepReason::BackingFileOf(overlay.clone())));
    }
    let Some(path) = definition.path() else {
        return Ok(Some(KeepReason::OutOfReach));
    };
    // Every VM counts as another one.
    let users = Users::find(connect, &VmId::new(""))?;
    Ok(users.reason_to_keep(path, &HashSet::new()))
}

/// Fails if there is another reason to keep the volume than the one that the
/// user has seen.
fn check_reason(
    connect: &Connect,
    definition: &VolumeDef,
    accepted: Option<&KeepReason>,
) -> Result<(), VcError> {
    let reason = reason_to_keep(connect, definition)?;
    let is_needed = matches!(
        reason,
        Some(KeepReason::UsedBy(_) | KeepReason::BackingFileOf(_))
    );
    if is_needed || reason.as_ref() != accepted {
        return Err(VcError::new(
            ErrorKind::Conflict,
            gettext("Something else needs this volume by now. Nothing was changed."),
        ));
    }
    Ok(())
}

/// Fails while a VM can change the volume.
fn check_off(usage: &Usage, definition: &VolumeDef) -> Result<(), VcError> {
    if usage.is_written(definition) {
        return Err(VcError::new(
            ErrorKind::InvalidState,
            object_error::is_running(),
        ));
    }
    Ok(())
}

fn create(
    connect: &Connect,
    pool: &str,
    definition: &VolumeDef,
    flags: u32,
) -> Result<(), VcError> {
    if let Some(base) = definition.backing_path() {
        let xml = with_volume(connect, base, |volume| volume.xml_desc(0))?;
        let base = xml.and_then(|xml| VolumeDef::parse(xml).ok());
        // The new volume would be damaged with the next write.
        if let Some(base) = base {
            check_off(&Usage::read(connect)?, &base)?;
        }
    }
    let pool = lookup(connect, pool)?;
    StorageVol::create_xml(&pool, &definition.xml(), flags).map_err(virt_volume)?;
    Ok(())
}

fn resize(connect: &Connect, pool: &str, name: &str, capacity: u64) -> Result<(), VcError> {
    let volume = lookup_volume(connect, pool, name)?;
    let definition = read_volume(&volume)?;
    let usage = Usage::read(connect)?;
    check_off(&usage, &definition)?;
    if let Some(overlay) = usage.overlays(&definition).first() {
        let text = gettext("“{file}” is based on this volume, so its size can't change");
        return Err(VcError::new(
            ErrorKind::Conflict,
            text.replace("{file}", overlay),
        ));
    }
    // That would cut off the end of the guest's data.
    if definition.capacity().is_some_and(|old| capacity < old) {
        return Err(VcError::new(
            ErrorKind::Unsupported,
            gettext("A volume can only grow"),
        ));
    }
    volume.resize(capacity, 0).map_err(virt_volume)
}

/// The formats that libvirt can make. Others, such as those of ISO images, are
/// copied as they are.
fn format_of_copy(source: &VolumeDef) -> DiskFormat {
    let format = source.format().unwrap_or(DiskFormat::Raw);
    match format {
        DiskFormat::Qcow2
        | DiskFormat::Qed
        | DiskFormat::Vmdk
        | DiskFormat::Vdi
        | DiskFormat::Vpc => format,
        _ => DiskFormat::Raw,
    }
}

fn clone(connect: &Connect, pool: &str, name: &str, new_name: &str) -> Result<(), VcError> {
    let source = lookup_volume(connect, pool, name)?;
    let definition = read_volume(&source)?;
    // A copy of a disk that changes meanwhile would be damaged.
    check_off(&Usage::read(connect)?, &definition)?;
    let capacity = definition.capacity().unwrap_or(0);
    let copy = VolumeDef::new(new_name, capacity, &format_of_copy(&definition));
    let pool = lookup(connect, pool)?;
    StorageVol::create_xml_from(&pool, &copy.xml(), &source, 0).map_err(virt_volume)?;
    Ok(())
}

fn wipe(connect: &Connect, pool: &str, volume: &StorageVol) -> Result<(), VcError> {
    let definition = read_volume(volume)?;
    volume.wipe(0).map_err(virt_volume)?;
    let format = format_of_copy(&definition);
    if format == DiskFormat::Raw {
        return Ok(());
    }
    // Now there are only zeros in it, and not even a header, so no VM could
    // use it.
    let capacity = definition.capacity().unwrap_or(0);
    let name = definition.name().unwrap_or_default();
    let mut empty = VolumeDef::new(name, capacity, &format);
    if let Some(permissions) = definition.element().find("target/permissions") {
        let target = empty.element_mut().find_or_add("target");
        target.push(permissions.clone());
    }
    let pool = lookup(connect, pool)?;
    volume.delete(0).map_err(virt_volume)?;
    StorageVol::create_xml(&pool, &empty.xml(), 0).map_err(virt_volume)?;
    Ok(())
}

type Answer<T> = BoxFuture<'static, Result<T, VcError>>;

/// Storage pools and volumes. Pools have events, see `ObjectKind::StoragePool`,
/// but not for autostart, and there are none for volumes.
impl LibvirtConnection {
    /// All pools, also those that are not running. `pools` is only for choosing
    /// one.
    pub fn storage_pools(&self) -> Answer<Vec<PoolState>> {
        self.call(Call::poll("list storage pools"), list)
    }

    /// What is in a running pool now.
    pub fn pool_volumes(&self, pool: &str) -> Answer<Vec<VolumeState>> {
        let pool = pool.to_owned();
        self.call(Call::poll("list pool volumes"), move |connect| {
            volumes(connect, &pool)
        })
    }

    /// Makes a pool for a folder, and the folder if it does not exist. Returns
    /// its UUID. If it does not start, it is not there afterwards.
    pub fn create_folder_pool(&self, name: &str, path: &str, autostart: bool) -> Answer<String> {
        let (name, path) = (name.to_owned(), path.to_owned());
        self.call(Call::change("create pool"), move |connect| {
            create_folder(connect, &name, &path, autostart)
        })
    }

    pub fn start_pool(&self, uuid: &str) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("start pool"), move |connect| {
            lookup(connect, &uuid)?.create(0).map_err(virt_pool)
        })
    }

    /// Running VMs keep the files that they have open.
    pub fn stop_pool(&self, uuid: &str) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("stop pool"), move |connect| {
            lookup(connect, &uuid)?.destroy().map_err(virt_pool)
        })
    }

    pub fn refresh_pool(&self, uuid: &str) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("refresh pool"), move |connect| {
            refresh(connect, &lookup(connect, &uuid)?)
        })
    }

    pub fn set_pool_autostart(&self, uuid: &str, autostart: bool) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("set pool autostart"), move |connect| {
            let pool = lookup(connect, &uuid)?;
            pool.set_autostart(autostart).map_err(virt_pool)
        })
    }

    /// Removes it from libvirt. Its folder and files stay.
    pub fn delete_pool(&self, uuid: &str) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("delete pool"), move |connect| {
            delete_pool(connect, &uuid)
        })
    }

    /// Finds the image that a new volume can be based on.
    pub fn volume_at(&self, path: &str) -> Answer<Option<VolumeDef>> {
        let path = path.to_owned();
        self.call(Call::read("find a volume"), move |connect| {
            let xml = with_volume(connect, &path, |volume| volume.xml_desc(0))?;
            let volume = xml.and_then(|xml| VolumeDef::parse(xml).ok());
            Ok(volume.filter(|volume| volume.kind() != Some(VolumeType::Directory)))
        })
    }

    /// With an image that it is based on, it only stores what is different.
    pub fn create_volume(&self, pool: &str, definition: VolumeDef) -> Answer<()> {
        let pool = pool.to_owned();
        self.call(Call::change("create volume"), move |connect| {
            create(connect, &pool, &definition, 0)
        })
    }

    /// The same, but the new volume takes up all of its space from the start.
    /// Some file systems can only do that by writing everything.
    pub fn create_full_volume(&self, pool: &str, mut definition: VolumeDef) -> JobHandle {
        let name = definition.name().unwrap_or_default().to_owned();
        let text = |text: String| text.replace("{name}", &name);
        let spec = JobSpec {
            title: text(gettext("Making {name}")),
            done: text(gettext("{name} is ready")),
            can_cancel: false,
        };
        let pool = pool.to_owned();
        definition.set_allocation(definition.capacity().unwrap_or(0));
        let flags = match definition.format() {
            Some(DiskFormat::Qcow2) => sys::VIR_STORAGE_VOL_CREATE_PREALLOC_METADATA,
            _ => 0,
        };
        self.object_job(spec, move |connect, job| {
            job.plan(vec![step(&name, None)]);
            create(connect, &pool, &definition, flags)
        })
    }

    /// Makes a volume bigger. No VM may run with it.
    pub fn resize_volume(&self, pool: &str, name: &str, capacity: u64) -> Answer<()> {
        let (pool, name) = (pool.to_owned(), name.to_owned());
        self.call(Call::change("resize volume"), move |connect| {
            resize(connect, &pool, &name, capacity)
        })
    }

    /// Why a volume should not be deleted or wiped. With `UsedBy` and
    /// `BackingFileOf`, both are refused. Everything else is only a doubt.
    pub fn reason_to_keep(&self, pool: &str, name: &str) -> Answer<Option<KeepReason>> {
        let (pool, name) = (pool.to_owned(), name.to_owned());
        self.call(Call::read("find users of a volume"), move |connect| {
            let volume = lookup_volume(connect, &pool, &name)?;
            reason_to_keep(connect, &read_volume(&volume)?)
        })
    }

    /// `accepted` is the doubt that the user knows about. Fails before changing
    /// anything if there is a new one.
    pub fn delete_volume(&self, pool: &str, name: &str, accepted: Option<KeepReason>) -> JobHandle {
        let text = |text: String| text.replace("{name}", name);
        let spec = JobSpec {
            title: text(gettext("Deleting {name}")),
            done: text(gettext("{name} was deleted")),
            can_cancel: false,
        };
        let (pool, name) = (pool.to_owned(), name.to_owned());
        self.object_job(spec, move |connect, job| {
            let volume = lookup_volume(connect, &pool, &name)?;
            let definition = read_volume(&volume)?;
            job.plan(vec![step(&name, definition.path())]);
            check_reason(connect, &definition, accepted.as_ref())?;
            volume.delete(0).map_err(virt_volume)
        })
    }

    /// Overwrites a volume with zeros. An image with a format is empty and as
    /// big as before afterwards. For `accepted`, see `delete_volume`.
    pub fn wipe_volume(&self, pool: &str, name: &str, accepted: Option<KeepReason>) -> JobHandle {
        let text = |text: String| text.replace("{name}", name);
        let spec = JobSpec {
            title: text(gettext("Wiping {name}")),
            done: text(gettext("{name} was wiped")),
            can_cancel: false,
        };
        let (pool, name) = (pool.to_owned(), name.to_owned());
        self.object_job(spec, move |connect, job| {
            let volume = lookup_volume(connect, &pool, &name)?;
            let definition = read_volume(&volume)?;
            job.plan(vec![step(&name, definition.path())]);
            check_reason(connect, &definition, accepted.as_ref())?;
            wipe(connect, &pool, &volume)
        })
    }

    /// Makes a full copy in the same pool, which does not need the files that
    /// the original is based on.
    pub fn clone_volume(&self, pool: &str, name: &str, new_name: &str) -> JobHandle {
        let text = |text: String| text.replace("{new}", new_name).replace("{name}", name);
        let spec = JobSpec {
            title: text(gettext("Copying {name}")),
            done: text(gettext("{new} is ready")),
            // libvirt has no way to stop it.
            can_cancel: false,
        };
        let (pool, name, new_name) = (pool.to_owned(), name.to_owned(), new_name.to_owned());
        self.object_job(spec, move |connect, job| {
            job.plan(vec![step(&new_name, None)]);
            clone(connect, &pool, &name, &new_name)
        })
    }
}

pub fn step(name: &str, path: Option<&str>) -> JobStep {
    JobStep {
        title: name.into(),
        detail: path.unwrap_or_default().into(),
    }
}
