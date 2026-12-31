// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Deletes VMs with their files. Losing a disk that something else needs is
//! the worst this app can do, so when in doubt, a file stays.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use gettextrs::gettext;
use virt::connect::Connect;
use virt::domain::Domain;
use virt::error::{Error, ErrorNumber};
use virt::storage_pool::StoragePool;
use virt::storage_vol::StorageVol;
use virt::sys;
use virtual_commando_core::job::{JobContext, JobStep};
use virtual_commando_core::{DeletePlan, ErrorKind, KeepReason, VcError, VmFile, VmFileKind, VmId};
use virtual_commando_xml::{
    Disk, DiskSource, DomainDef, Element, PoolDef, PoolType, TpmBackend, TpmStorage, VolumeDef,
};

use crate::apply::read_for_edit;
use crate::domain::{definition, lookup};
use crate::error::{detail, from_virt, invalid_state};
use crate::rename::snapshots;

fn virt(error: Error) -> VcError {
    from_virt(&error)
}

pub fn plan(connect: &Connect, id: &VmId) -> Result<DeletePlan, VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    let definition = read_for_edit(connect, id)?;
    let mut files = Vec::new();
    let disks: Vec<_> = definition
        .disks()
        .filter(|disk| !disk.is_removable())
        .collect();
    let nvram_device = definition.nvram_device();
    let nvram = definition.nvram().or(nvram_device);
    let tpm = tpm_state(&definition, id.as_str());
    let older = SnapshotFiles::find(connect, &domain)?;
    if !disks.is_empty() || nvram.is_some() || tpm.is_some() || !older.is_empty() {
        let mut users = Users::find(connect, id)?;
        // An overlay of the first disk may be next to the last one.
        // Without a path, the plan says that the file is out of reach.
        let current: Vec<_> = disks
            .iter()
            .filter_map(|disk| {
                let target = disk.target().unwrap_or_default().to_owned();
                Some((target, source_path(connect, &disk.source()?)?))
            })
            .collect();
        for (_, path) in current.iter().chain(&older.images) {
            if let Err(error) = users.look_around(connect, path) {
                tracing::warn!("Cannot look at a folder: {}", error.full_text());
                let folder = Path::new(path).parent().unwrap_or(Path::new("/"));
                users.unknown = Some(KeepReason::UncheckedFiles(folder.display().to_string()));
            }
        }
        let images = Images::find(&users, &current, &older);
        for disk in disks {
            files.extend(plan_disk(connect, &disk, &users, &images.own));
        }
        files.extend(images.plan(connect, &users, &older));
        keep_needed(&mut files, &users);
        for path in &older.memory {
            let keep = users.reason_to_keep(path, &HashSet::new());
            files.extend(plan_older(
                connect,
                &users,
                VmFileKind::SnapshotMemory,
                path,
                keep,
            ));
        }
        let more = [
            (VmFileKind::Nvram, nvram),
            (VmFileKind::TpmState, tpm.as_deref()),
        ];
        for (kind, path) in more {
            let is_device = kind == VmFileKind::Nvram && nvram_device.is_some();
            files.extend(path.map(|path| VmFile {
                kind,
                // Without one, it is in a folder of libvirt.
                path: if path == id.as_str() { "" } else { path }.into(),
                size: None,
                keep: if is_device {
                    Some(KeepReason::HostDisk)
                } else {
                    users.reason_to_keep(path, &HashSet::new())
                },
                backing: None,
            }));
        }
        // libvirt deletes a folder that the user chose as a whole.
        let tpm = files.iter_mut().find(|it| it.kind == VmFileKind::TpmState);
        let mut storages = definition.tpms().filter_map(|tpm| tpm.storage());
        if let Some(file) = tpm
            && storages.any(|it| matches!(it, TpmStorage::Folder(path) if path == file.path))
        {
            file.keep = file
                .keep
                .take()
                .or_else(|| users.other_contents(&file.path));
            file.path = format!("{}/", file.path.trim_end_matches('/'));
        }
    }
    Ok(DeletePlan {
        files,
        snapshots: domain.num_snapshots(0).unwrap_or(0),
    })
}

/// Where the emulated TPM keeps its data. Without a path, libvirt has a folder
/// with the UUID of the VM as its name, so this is the UUID then.
fn tpm_state(definition: &DomainDef, uuid: &str) -> Option<String> {
    let mut tpms = definition.tpms();
    let tpm = tpms.find(|tpm| matches!(tpm.backend(), TpmBackend::Emulator(_)))?;
    Some(match tpm.storage() {
        Some(TpmStorage::File(path) | TpmStorage::Folder(path)) => path,
        None => uuid.into(),
    })
}

/// The files that the snapshots of a VM know.
#[derive(Default)]
struct SnapshotFiles {
    /// The targets and paths of the disks that the VM had, and of the images
    /// that the snapshots made.
    images: Vec<(String, String)>,
    memory: Vec<String>,
    shareable: HashSet<String>,
}

impl SnapshotFiles {
    fn find(connect: &Connect, domain: &Domain) -> Result<Self, VcError> {
        let mut files = Self::default();
        for (snapshot, _) in snapshots(domain)? {
            let definition = snapshot.domain();
            let disks = definition.iter().flat_map(DomainDef::disks);
            for disk in disks.filter(|disk| !disk.is_removable()) {
                let source = disk.source();
                if let Some(path) = source.and_then(|source| source_path(connect, &source)) {
                    if disk.shareable() {
                        files.shareable.insert(path.clone());
                    }
                    let target = disk.target().unwrap_or_default();
                    files.images.push((target.into(), path));
                }
            }
            for disk in snapshot.disks() {
                let path = disk.file().or(disk.element().get("source@dev"));
                if let Some(path) = path {
                    let target = disk.name().unwrap_or_default();
                    files.images.push((target.into(), path.into()));
                }
            }
            if let Some(path) = snapshot.memory_file()
                && !files.memory.iter().any(|other| other == path)
            {
                files.memory.push(path.into());
            }
        }
        Ok(files)
    }

    fn is_empty(&self) -> bool {
        self.images.is_empty() && self.memory.is_empty()
    }
}

/// The disk images of a VM, with those of its snapshots and all that they are
/// based on. All paths are as in `Users::normal`.
struct Images {
    own: HashSet<String>,
    /// The targets and paths of those that are not a disk of the VM now, each
    /// before its backing file.
    others: Vec<(String, String)>,
    /// Those of `others` that were made for the disks that the VM has now.
    of_disks: HashSet<String>,
}

impl Images {
    fn find(users: &Users, current: &[(String, String)], older: &SnapshotFiles) -> Self {
        let normal = |(target, path): &(String, String)| (target.clone(), users.normal(path));
        let current: Vec<_> = current.iter().map(normal).collect();
        let older: Vec<_> = older.images.iter().map(normal).collect();
        let disks: HashSet<_> = current.iter().map(|(_, path)| path.clone()).collect();

        let mut own = HashSet::new();
        let mut others = Vec::new();
        for (target, path) in current.iter().chain(&older) {
            let mut waiting = vec![path.clone()];
            while let Some(path) = waiting.pop() {
                // A chain can be a loop.
                if own.insert(path.clone()) {
                    waiting.extend(users.backing_files(&path));
                    if !disks.contains(&path) {
                        others.push((target.clone(), path));
                    }
                }
            }
        }

        // The branches of the snapshots meet in an image that they know. A
        // base image does not count, as different disks can have the same.
        let mut of_disks = disks;
        loop {
            let is_next_to = |path: &String| {
                let bases = users.backing_files(path);
                bases.iter().any(|base| of_disks.contains(base))
                    || of_disks
                        .iter()
                        .any(|other| users.backing_files(other).contains(path))
            };
            let paths = older.iter().map(|(_, path)| path);
            let more = paths.filter(|path| !of_disks.contains(*path) && is_next_to(path));
            let more: Vec<_> = more.cloned().collect();
            if more.is_empty() {
                break;
            }
            of_disks.extend(more);
        }
        Self {
            own,
            others,
            of_disks,
        }
    }

    fn plan(&self, connect: &Connect, users: &Users, older: &SnapshotFiles) -> Vec<VmFile> {
        let normal = |path: &String| users.normal(path);
        let shareable: HashSet<_> = older.shareable.iter().map(normal).collect();
        let known: HashSet<_> = older.images.iter().map(|(_, path)| normal(path)).collect();
        let files = self.others.iter().filter_map(|(target, path)| {
            let keep = users.reason_to_keep(path, &self.own).or_else(|| {
                // If it is there twice, one of them would go with the other.
                let same = self
                    .own
                    .iter()
                    .filter(|it| users.may_be_same(path, it, false));
                if let Some(other) = same.min() {
                    Some(KeepReason::Unchecked(other.clone()))
                } else if shareable.contains(path) {
                    Some(KeepReason::Shareable)
                } else if path.starts_with("/dev/") {
                    Some(KeepReason::HostDisk)
                } else if !known.contains(path) {
                    Some(KeepReason::BaseImage)
                } else if !self.of_disks.contains(path) {
                    Some(KeepReason::RemovedDisk)
                } else {
                    None
                }
            });
            plan_older(
                connect,
                users,
                VmFileKind::Image(target.clone()),
                path,
                keep,
            )
        });
        files.collect()
    }
}

/// `None` if the file is gone. That is normal after going back to a snapshot,
/// and nothing stays behind then.
fn plan_older(
    connect: &Connect,
    users: &Users,
    kind: VmFileKind,
    path: &str,
    keep: Option<KeepReason>,
) -> Option<VmFile> {
    let (size, keep) = match with_volume(connect, path, |volume| volume.info()) {
        Ok(Some(info)) => (Some(info.allocation), keep),
        // libvirt does not look for devices, and may not be allowed to read it.
        Ok(None) if path.starts_with("/dev/") || (users.is_local && Path::new(path).exists()) => {
            (None, Some(KeepReason::OutOfReach))
        }
        Ok(None) => return None,
        Err(error) => {
            tracing::warn!("Cannot look at a file of a snapshot: {}", error.full_text());
            (None, Some(KeepReason::OutOfReach))
        }
    };
    Some(VmFile {
        kind,
        path: path.into(),
        size,
        keep,
        backing: None,
    })
}

/// Notes which of these images are based on each other. What one that stays is
/// based on has to stay too.
fn keep_needed(files: &mut [VmFile], users: &Users) {
    let paths: Vec<_> = files.iter().map(|file| users.normal(&file.path)).collect();
    for index in 0..files.len() {
        let bases = users.backing_files(&paths[index]);
        let base = paths.iter().position(|path| bases.contains(path));
        files[index].backing = base.map(|base| files[base].path.clone());
    }
    loop {
        let needed = files.iter().enumerate().find_map(|(index, base)| {
            let mut overlays = files.iter();
            let overlay = overlays.find(|file| {
                base.keep.is_none()
                    && file.keep.is_some()
                    && file.backing.as_ref() == Some(&base.path)
            })?;
            let name = overlay.path.rsplit('/').next().unwrap_or_default();
            Some((index, name.to_owned()))
        });
        let Some((index, name)) = needed else {
            return;
        };
        files[index].keep = Some(KeepReason::BackingFileOf(name));
    }
}

/// `None` for a disk without any contents. `own` is for `reason_to_keep`.
fn plan_disk(
    connect: &Connect,
    disk: &Disk<&Element>,
    users: &Users,
    own: &HashSet<String>,
) -> Option<VmFile> {
    let kind = VmFileKind::Disk(disk.target().unwrap_or_default().into());
    let source = disk.source()?;
    let Some(path) = source_path(connect, &source) else {
        let path = match source {
            DiskSource::Volume { pool, volume } => format!("{pool}/{volume}"),
            _ => String::new(),
        };
        return Some(VmFile {
            kind,
            path,
            size: None,
            keep: Some(KeepReason::OutOfReach),
            backing: None,
        });
    };
    let volume = with_volume(connect, &path, |volume| volume.info());
    let size = volume.as_ref().ok().and_then(Option::as_ref);
    let size = size.map(|info| info.allocation);
    let keep = match volume {
        Ok(Some(_)) => users.reason_to_keep(&path, own).or_else(|| {
            if disk.shareable() {
                Some(KeepReason::Shareable)
            } else if matches!(source, DiskSource::Block(_)) {
                Some(KeepReason::HostDisk)
            } else {
                None
            }
        }),
        Ok(None) if matches!(source, DiskSource::File(_)) => Some(KeepReason::Missing),
        Ok(None) => Some(KeepReason::OutOfReach),
        Err(error) => {
            tracing::warn!("Cannot look at a disk: {}", error.full_text());
            Some(KeepReason::OutOfReach)
        }
    };
    Some(VmFile {
        kind,
        path,
        size,
        keep,
        backing: None,
    })
}

/// Whether the app can look at the files of the host itself.
pub fn has_host_files(connect: &Connect) -> bool {
    // The host of the test driver is made up.
    let uri = connect.uri();
    uri.is_ok_and(|uri| uri.contains(":///") && !uri.starts_with("test:"))
}

/// `None` when it is not a path on the host.
pub fn source_path(connect: &Connect, source: &DiskSource) -> Option<String> {
    match source {
        DiskSource::File(path) | DiskSource::Block(path) => Some(path.clone()),
        DiskSource::Volume { pool, volume } => {
            let pool = connect.lookup_storage_pool_by_name(pool).ok()?;
            let known = pool.lookup_storage_vol_by_name(volume);
            let path = known.and_then(|volume| volume.path()).ok();
            path.or_else(|| path_in_folder(&pool, volume))
        }
        DiskSource::Other(_) => None,
    }
}

/// Where a volume is that libvirt does not know now, because the pool is not
/// running or the file is new. `None` if the volumes are not files in a folder,
/// or if the folder is not mounted now.
fn path_in_folder(pool: &StoragePool, volume: &str) -> Option<String> {
    let definition = PoolDef::parse(pool.xml_desc(0).ok()?).ok()?;
    let has_files = match definition.kind()? {
        PoolType::Directory => true,
        PoolType::FileSystem | PoolType::NetworkFileSystem => pool.is_active().ok()?,
        _ => false,
    };
    let folder = definition.path().filter(|_| has_files)?;
    Some(format!("{}/{volume}", folder.trim_end_matches('/')))
}

/// Something that stores its differences to a file.
struct Overlay {
    /// What to call it.
    name: String,
    /// `None` for a VM.
    path: Option<String>,
}

/// What tells files apart if the app can't resolve links in their paths.
struct FileState {
    size: Option<u64>,
    /// The time of the last change, in nanoseconds. libvirt follows links.
    changed: Option<String>,
}

/// Who else needs which file.
#[derive(Default)]
pub struct Users {
    is_local: bool,
    /// Paths and the VMs with them, also those of the firmware and the TPM.
    vms: HashMap<String, String>,
    /// Paths and what stores its differences to them.
    overlays: HashMap<String, Vec<Overlay>>,
    /// Where `look_around` was.
    folders: HashSet<PathBuf>,
    /// The volumes that were read.
    known: HashMap<String, FileState>,
    /// The names of the VMs that run, so their files can change at any time.
    active: HashSet<String>,
    /// What could not be looked at, so there may be more.
    unknown: Option<KeepReason>,
}

impl Users {
    /// Looks at every VM except `id`, and at every volume of the host.
    pub fn find(connect: &Connect, id: &VmId) -> Result<Self, VcError> {
        let mut users = Self {
            is_local: has_host_files(connect),
            ..Self::default()
        };
        // The other VMs' disks outside of the pools.
        let mut others = Vec::new();
        for domain in connect.list_all_domains(0).map_err(virt)? {
            if domain.uuid_string().is_ok_and(|uuid| uuid == id.as_str()) {
                continue;
            }
            match users.add_vm(connect, &domain) {
                Ok(paths) => others.extend(paths),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }

        let active = sys::VIR_CONNECT_LIST_STORAGE_POOLS_ACTIVE;
        let pools = connect.list_all_storage_pools(active);
        let pools = pools.unwrap_or_else(|error| {
            tracing::warn!("Cannot look at the storage pools: {error}");
            users.unknown = Some(KeepReason::OutOfReach);
            Vec::new()
        });
        for pool in pools {
            match users.add_pool(&pool) {
                Ok(()) => {}
                // It was stopped just now, such as a temporary one.
                Err(error)
                    if error.code().is(ErrorNumber::NoStoragePool)
                        || error.code().is(ErrorNumber::OperationInvalid) => {}
                Err(error) => {
                    tracing::warn!("Cannot look at a storage pool: {error}");
                    let name = pool.name().unwrap_or_default();
                    users.unknown = Some(KeepReason::UncheckedFiles(name));
                }
            }
        }
        users.add_stopped_pools(connect);
        for path in others {
            let normal = users.normal(&path);
            let vm = users.vms.get(&normal).cloned().unwrap_or_default();
            if users.known.contains_key(&normal) {
                continue;
            }
            match users.read_file(connect, &path) {
                Ok(Some(Some((path, backing, state)))) => {
                    users.known.insert(normal, state);
                    users.add_overlay(&path, backing);
                }
                // Without a file, it has no backing file.
                Ok(None) => {}
                Ok(Some(None)) => users.unknown = Some(KeepReason::Unchecked(vm)),
                Err(error) => {
                    tracing::warn!("Cannot look at a disk of {vm}: {}", error.full_text());
                    users.unknown = Some(KeepReason::Unchecked(vm));
                }
            }
        }
        users.follow_chains(connect);
        Ok(users)
    }

    /// Reads the backing files that were not read yet, because each of them
    /// can have another one, anywhere on the host.
    fn follow_chains(&mut self, connect: &Connect) {
        // Not `known`, which would say that they have no size.
        let mut unreadable = HashSet::new();
        loop {
            let paths = self.overlays.keys();
            let paths = paths.filter(|path| {
                !self.known.contains_key(*path) && !unreadable.contains(*path) && !is_remote(path)
            });
            let mut paths: Vec<_> = paths.cloned().collect();
            if paths.is_empty() {
                return;
            }
            // `delete` expects the same reasons as in the plan before.
            paths.sort();
            for path in paths {
                match self.read_file(connect, &path) {
                    Ok(Some(Some((file, backing, state)))) => {
                        // A chain can be a loop.
                        self.known.insert(path, state);
                        self.add_overlay(&file, backing);
                        continue;
                    }
                    // It may be on a drive that is not connected.
                    Ok(_) => tracing::warn!("Cannot find a backing file or read what it is"),
                    Err(error) => {
                        tracing::warn!("Cannot look at a backing file: {}", error.full_text());
                    }
                }
                let folder = Path::new(&path).parent().unwrap_or(Path::new("/"));
                let reason = KeepReason::UncheckedFiles(folder.display().to_string());
                self.unknown.get_or_insert(reason);
                unreadable.insert(path);
            }
        }
    }

    fn read_file(&self, connect: &Connect, path: &str) -> Result<Option<Volume>, VcError> {
        with_volume(connect, path, read_volume)
    }

    /// Looks at the other files in the folder of `path`, which may not be in a
    /// pool.
    pub fn look_around(&mut self, connect: &Connect, path: &str) -> Result<(), VcError> {
        let folder = Path::new(path).parent().map(Path::to_owned);
        if !folder.is_some_and(|folder| self.folders.insert(folder)) {
            return Ok(());
        }
        with_volume(connect, path, |volume| {
            self.add_volumes(&volume.lookup_storage_pool()?)
        })?;
        self.follow_chains(connect);
        Ok(())
    }

    /// Reads an active pool as it is now.
    fn add_pool(&mut self, pool: &StoragePool) -> Result<(), Error> {
        let definition = PoolDef::parse(pool.xml_desc(0)?).ok();
        let folder = definition.as_ref().and_then(PoolDef::path);
        // Such as that of a drive that is not connected. libvirt would stop
        // the pool, and then nothing would tell of its files the next time.
        let is_gone = |folder| {
            std::fs::metadata(folder).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        };
        if self.is_local && folder.is_some_and(is_gone) {
            let name = pool.name().unwrap_or_default();
            self.unknown = Some(KeepReason::UncheckedFiles(name));
        } else {
            // libvirt does not notice the files that other programs make. It
            // refuses while a volume is being created there.
            pool.refresh(0)?;
        }
        self.add_volumes(pool)
    }

    /// Reads the pools that are not running, because a file there can be an
    /// overlay too. Each one runs for that moment.
    fn add_stopped_pools(&mut self, connect: &Connect) {
        let inactive = sys::VIR_CONNECT_LIST_STORAGE_POOLS_INACTIVE;
        let pools = match connect.list_all_storage_pools(inactive) {
            Ok(pools) => pools,
            Err(error) => {
                tracing::warn!("Cannot look at the stopped storage pools: {error}");
                self.unknown.get_or_insert(KeepReason::OutOfReach);
                return;
            }
        };
        let names = pools.iter().map(|pool| pool.name().unwrap_or_default());
        let mut pools: Vec<_> = names.zip(&pools).collect();
        // `delete` expects the same reasons as in the plan before.
        pools.sort_by(|(one, _), (other, _)| one.cmp(other));
        for (name, pool) in pools {
            match self.add_stopped_pool(pool) {
                Ok(()) => {}
                // It was removed just now.
                Err(error) if error.code().is(ErrorNumber::NoStoragePool) => {}
                Err(error) => {
                    tracing::warn!("Cannot look at a stopped storage pool: {error}");
                    self.unknown.get_or_insert(KeepReason::UncheckedFiles(name));
                }
            }
        }
    }

    fn add_stopped_pool(&mut self, pool: &StoragePool) -> Result<(), Error> {
        let definition = PoolDef::parse(pool.xml_desc(0)?).ok();
        match definition.and_then(|definition| definition.kind()) {
            Some(PoolType::Directory) => {
                let _pool = TemporaryPool::start(pool)?;
                self.add_volumes(pool)
            }
            // Starting it would mount something, which can take long, ask for a
            // password, or change what the user sees in the folder.
            Some(PoolType::FileSystem | PoolType::NetworkFileSystem) => {
                let name = pool.name()?;
                self.unknown.get_or_insert(KeepReason::UncheckedFiles(name));
                Ok(())
            }
            // libvirt does not say either which backing files the volumes of
            // the other types have while they run.
            _ => Ok(()),
        }
    }

    /// Reads all that libvirt knows in a pool. If it can't read one of them,
    /// it still reads the others.
    fn add_volumes(&mut self, pool: &StoragePool) -> Result<(), Error> {
        let mut result = Ok(());
        let mut names = HashSet::new();
        for volume in pool.list_all_volumes(0)? {
            names.extend(volume.name());
            match read_volume(&volume) {
                Ok(Some((path, backing, state))) => {
                    self.known.insert(self.normal(&path), state);
                    self.add_overlay(&path, backing);
                }
                Ok(None) => {
                    let name = pool.name().unwrap_or_default();
                    self.unknown = Some(KeepReason::UncheckedFiles(name));
                }
                // It was deleted just now.
                Err(error) if error.code().is(ErrorNumber::NoStorageVolume) => {}
                Err(error) => result = Err(error),
            }
        }
        let definition = PoolDef::parse(pool.xml_desc(0)?).ok();
        if let Some(folder) = definition.as_ref().and_then(PoolDef::path)
            && let Some(path) = self.left_out(Path::new(folder), &names)
        {
            tracing::warn!("libvirt leaves out a file that it can't read");
            self.unknown = Some(KeepReason::Unchecked(path));
        }
        result
    }

    /// A file in the folder of a pool that is not among the `names` of its
    /// volumes. libvirt says nothing about files that it may not read, and one
    /// of them can be an overlay. Always the same one, because `delete`
    /// compares the plans.
    fn left_out(&self, folder: &Path, names: &HashSet<String>) -> Option<String> {
        // libvirt has no way to list all files on another host.
        if !self.is_local {
            return None;
        }
        // If only the app can't look into it, as is normal for the images of
        // system VMs, that is no reason for a doubt: root can read them all.
        let entries = std::fs::read_dir(folder).ok()?.flatten();
        let others = entries.filter(|entry| {
            let name = entry.file_name();
            !names.contains(&*name.to_string_lossy())
                // libvirt follows links too. It also leaves out sockets and
                // links to nowhere, and an empty file is no overlay.
                && match std::fs::metadata(entry.path()) {
                    Ok(file) => file.is_file() && file.len() > 0,
                    Err(error) => error.kind() == io::ErrorKind::PermissionDenied,
                }
        });
        let first = others.map(|entry| entry.path()).min()?;
        Some(first.to_string_lossy().into_owned())
    }

    /// Returns the paths of its disks only, because the rest has no backing files.
    fn add_vm(&mut self, connect: &Connect, domain: &Domain) -> Result<Vec<String>, VcError> {
        let uuid = domain.uuid_string().map_err(virt)?;
        let mut definitions = Vec::new();
        if domain.is_persistent().map_err(virt)? {
            definitions.push(definition(domain, sys::VIR_DOMAIN_XML_INACTIVE)?);
        }
        let is_active = domain.is_active().map_err(virt)?;
        if is_active {
            definitions.push(definition(domain, 0)?);
        }
        let mut paths = Vec::new();
        for definition in definitions {
            let name = name_of(&definition);
            if is_active {
                self.active.insert(name.clone());
            }
            let mut more = Vec::new();
            if let Some(os) = definition.element().find("os") {
                add_paths(os, &mut more);
            }
            more.extend(tpm_state(&definition, &uuid));
            for path in more {
                self.vms.insert(self.normal(&path), name.clone());
            }
            for disk in definition.disks() {
                let source = disk.source();
                let path = source.as_ref().and_then(|it| source_path(connect, it));
                if let Some(path) = path {
                    self.vms.insert(self.normal(&path), name.clone());
                    paths.push(path);
                } else if matches!(source, Some(DiskSource::Volume { .. })) {
                    // It could be any file.
                    tracing::warn!("Cannot tell where a volume of {name} is");
                    self.unknown = Some(KeepReason::Unchecked(name.clone()));
                }
                // While it runs, libvirt lists all its backing files.
                for path in backing_paths(disk.element()) {
                    let overlay = Overlay {
                        name: name.clone(),
                        path: None,
                    };
                    let path = self.normal(&path);
                    self.overlays.entry(path).or_default().push(overlay);
                }
            }
        }
        Ok(paths)
    }

    fn add_overlay(&mut self, path: &str, backing: Option<String>) {
        if let Some(backing) = backing {
            let overlay = Overlay {
                name: path.rsplit('/').next().unwrap_or(path).to_owned(),
                path: Some(self.normal(path)),
            };
            let backing = self.normal(&backing);
            self.overlays.entry(backing).or_default().push(overlay);
        }
    }

    /// The same text for the same file, even through a symbolic link. On another
    /// computer, the app can't resolve links, see `may_be_same`.
    pub fn normal(&self, path: &str) -> String {
        if self.is_local
            && let Ok(path) = std::fs::canonicalize(path)
            && let Some(path) = path.to_str()
        {
            return path.into();
        }
        path.into()
    }

    /// The VM that has the file or folder, something in it, or a folder around
    /// it. The path of a TPM can be a folder, or the UUID from `tpm_state`.
    fn vm_with(&self, path: &str) -> Option<&String> {
        let is_in = |path: &str, folder: &str| {
            Path::new(path).starts_with(folder) || path.split('/').any(|part| part == folder)
        };
        let mut vms = self.vms.iter();
        vms.find(|(other, _)| is_in(other, path) || is_in(path, other))
            .map(|(_, vm)| vm)
    }

    /// Whether two different paths could lead to the same file through a link
    /// that `normal` can't see. `is_changing` is for files that something may
    /// have written to after the app read the state of one of them.
    fn may_be_same(&self, path: &str, other: &str, is_changing: bool) -> bool {
        if path == other {
            return false;
        }
        let states = self.known.get(path).zip(self.known.get(other));
        let seems_same = match states {
            Some((one, two)) if one.size != two.size => false,
            Some((one, two)) if one.changed.is_some() && one.changed == two.changed => true,
            Some((one, two)) if one.changed.is_some() && two.changed.is_some() && !is_changing => {
                false
            }
            _ => Path::new(path).file_name() == Path::new(other).file_name(),
        };
        let is_resolved = |path: &str| {
            let error = std::fs::canonicalize(path).err();
            self.is_local && error.is_none_or(|error| error.kind() == io::ErrorKind::NotFound)
        };
        seems_same && !(is_resolved(path) && is_resolved(other))
    }

    /// If something apart from the files at `own` may need the file by another
    /// path. Always the same one, because `delete` compares the plans.
    fn reason_to_doubt(&self, path: &str, own: &HashSet<String>) -> Option<KeepReason> {
        let vms = self.vms.iter().filter(|(other, vm)| {
            let is_changing = self.active.contains(*vm);
            self.may_be_same(path, other, is_changing)
        });
        if let Some(vm) = vms.map(|(_, vm)| vm).min() {
            return Some(KeepReason::Unchecked(vm.clone()));
        }
        let bases = self.overlays.iter();
        let bases = bases.filter(|(base, _)| self.may_be_same(path, base, false));
        let overlays = bases.flat_map(|(_, overlays)| overlays);
        let others = overlays.filter(|overlay| {
            let other = overlay.path.as_ref();
            other.is_none_or(|other| other != path && !own.contains(other))
        });
        let overlay = others.min_by_key(|overlay| (&overlay.path, &overlay.name))?;
        Some(match &overlay.path {
            Some(path) => {
                let folder = Path::new(path).parent().unwrap_or(Path::new("/"));
                KeepReason::UncheckedFiles(folder.display().to_string())
            }
            None => KeepReason::Unchecked(overlay.name.clone()),
        })
    }

    /// The files that the image at `path` is based on, without those of other
    /// hosts.
    fn backing_files(&self, path: &str) -> Vec<String> {
        let bases = self.overlays.iter().filter(|(base, overlays)| {
            let mut overlays = overlays.iter();
            base.starts_with('/') && overlays.any(|it| it.path.as_deref() == Some(path))
        });
        bases.map(|(base, _)| base.clone()).collect()
    }

    /// `own` are the images that are in the plan too, see `keep_needed`.
    pub fn reason_to_keep(&self, path: &str, own: &HashSet<String>) -> Option<KeepReason> {
        let path = self.normal(path);
        if let Some(vm) = self.vm_with(&path) {
            return Some(KeepReason::UsedBy(vm.clone()));
        }
        let is_other = |overlay: &&Overlay| {
            let path = overlay.path.as_ref();
            path.is_none_or(|path| !own.contains(path))
        };
        let mut overlays = self.overlays.get(&path).into_iter().flatten();
        if let Some(overlay) = overlays.find(is_other) {
            return Some(KeepReason::BackingFileOf(overlay.name.clone()));
        }
        let doubt = self.reason_to_doubt(&path, &HashSet::new());
        doubt.or_else(|| self.unknown.clone())
    }

    /// Whether the folder of a TPM has anything else in it. Only what swtpm is
    /// known to write there belongs to the TPM.
    fn other_contents(&self, folder: &str) -> Option<KeepReason> {
        // libvirt has no way to list all files on another host.
        if !self.is_local {
            return Some(KeepReason::OtherContents(None));
        }
        let read = || -> io::Result<Vec<String>> {
            let mut others = Vec::new();
            for entry in std::fs::read_dir(folder)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !entry.file_type()?.is_file() || !is_of_swtpm(&name) {
                    others.push(name);
                }
            }
            Ok(others)
        };
        match read() {
            // Always the same one, because the plan is compared later.
            Ok(others) => {
                let first = others.into_iter().min()?;
                Some(KeepReason::OtherContents(Some(first)))
            }
            // Also if it is missing. The host may not be this computer after
            // all, such as with a forwarded socket.
            Err(error) => {
                tracing::warn!("Cannot look into the folder of a TPM: {error}");
                Some(KeepReason::OtherContents(None))
            }
        }
    }

    /// The images that are based on the one at `path`.
    pub fn overlays(&self, path: &str) -> Vec<String> {
        let overlays = self.overlays.get(&self.normal(path));
        let overlays = overlays.into_iter().flatten();
        let mut paths: Vec<_> = overlays.filter_map(|it| it.path.clone()).collect();
        paths.sort();
        paths.dedup();
        paths
    }

    /// Whether anything apart from the VM and its files at `own` may need it.
    pub fn is_needed_outside(&self, path: &str, own: &HashSet<String>) -> bool {
        let path = self.normal(path);
        let is_own = |overlay: &Overlay| overlay.path.as_ref().is_some_and(|it| own.contains(it));
        let overlays = self.overlays.get(&path);
        self.unknown.is_some()
            || self.vm_with(&path).is_some()
            || overlays.is_some_and(|all| !all.iter().all(is_own))
            || self.reason_to_doubt(&path, own).is_some()
    }
}

/// The names of the files that swtpm makes for the TPM of a VM.
fn is_of_swtpm(name: &str) -> bool {
    let states = ["tpm-00.", "tpm2-00.", "TMP-00.", "TMP2-00."];
    let state = states.iter().find_map(|start| name.strip_prefix(start));
    name == ".lock" || matches!(state, Some("permall" | "volatilestate" | "savestate"))
}

fn name_of(definition: &DomainDef) -> String {
    let name = definition.title().or(definition.name());
    name.unwrap_or_default().into()
}

/// Every path in `<os>`. The settings of the firmware can be in the text of
/// `<nvram>` or in a `<source>`, and a file can also be the template for them.
fn add_paths(element: &Element, paths: &mut Vec<String>) {
    let values = element.attributes().map(|(_, value)| value);
    let values = values.chain([element.text()]);
    paths.extend(values.filter(|it| it.starts_with('/')).map(str::to_owned));
    for child in element.elements() {
        add_paths(child, paths);
    }
}

/// The files in every `<backingStore>` of a disk.
pub fn backing_paths(disk: &Element) -> Vec<String> {
    let mut paths = Vec::new();
    let mut next = disk.find("backingStore");
    while let Some(store) = next {
        let path = store.get("source@file").or(store.get("source@dev"));
        paths.extend(path.map(str::to_owned));
        next = store.find("backingStore");
    }
    paths
}

/// Whether a backing file is a URL such as `nbd://host/disk`, and not a file of
/// the host.
fn is_remote(path: &str) -> bool {
    path.split_once("://").is_some_and(|(scheme, _)| {
        scheme != "file"
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+')
    })
}

/// The path of a volume, that of its backing file, and its state. `None` if
/// libvirt's description makes no sense.
type Volume = Option<(String, Option<String>, FileState)>;

fn read_volume(volume: &StorageVol) -> Result<Volume, Error> {
    let xml = volume.xml_desc(0)?;
    Ok(VolumeDef::parse(xml).ok().and_then(|volume| {
        let backing = volume.backing_path().map(str::to_owned);
        let times = volume.element().find("target/timestamps");
        let state = FileState {
            size: volume.capacity(),
            changed: times.and_then(|it| it.get("ctime")).map(str::to_owned),
        };
        Some((volume.path()?.to_owned(), backing, state))
    }))
}

/// Calls `work` with the volume at `path`, or returns `None` if there is no
/// such file. libvirt only knows volumes in active pools, so this may have to
/// start a pool for the folder, which is stopped again afterwards.
pub fn with_volume<T>(
    connect: &Connect,
    path: &str,
    work: impl FnOnce(&StorageVol) -> Result<T, Error>,
) -> Result<Option<T>, VcError> {
    let find = || match connect.lookup_storage_vol_by_path(path) {
        Ok(volume) => Ok(Some(volume)),
        Err(error) if error.code().is(ErrorNumber::NoStorageVolume) => Ok(None),
        Err(error) => Err(virt(error)),
    };
    if let Some(volume) = find()? {
        return work(&volume).map(Some).map_err(virt);
    }
    let folder = Path::new(path).parent().and_then(Path::to_str);
    let Some(folder) = folder.filter(|folder| folder.starts_with('/') && folder.len() > 1) else {
        return Err(VcError::unsupported());
    };
    // Devices are not files, and a pool of them would be confusing.
    if folder == "/dev" || folder.starts_with("/dev/") {
        return Ok(None);
    }
    let _pool = TemporaryPool::open(connect, folder).map_err(virt)?;
    match find()? {
        Some(volume) => work(&volume).map(Some).map_err(virt),
        None => Ok(None),
    }
}

/// Whether the app made a pool with this name for a moment only.
pub fn is_temporary_pool(name: &str) -> bool {
    let numbers = name
        .strip_prefix(TEMPORARY)
        .and_then(|it| it.split_once('-'));
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|it| it.is_ascii_digit());
    numbers.is_some_and(|(process, number)| is_number(process) && is_number(number))
}

/// How the name of such a pool starts.
const TEMPORARY: &str = "virtual-commando-";

/// Makes the files of a folder known to libvirt until it is dropped.
struct TemporaryPool {
    /// libvirt refuses a second pool for the same folder.
    _only: MutexGuard<'static, ()>,
    /// `None` if it was active before.
    stop: Option<StoragePool>,
}

impl TemporaryPool {
    fn lock() -> MutexGuard<'static, ()> {
        static ONLY: Mutex<()> = Mutex::new(());
        // It protects no data that a panic could leave half done.
        ONLY.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a pool of the user, if it does not run by now.
    fn start(pool: &StoragePool) -> Result<Self, Error> {
        let only = Self::lock();
        let stop = if pool.is_active()? {
            pool.refresh(0)?;
            None
        } else {
            pool.create(0)?;
            Some(pool.clone())
        };
        Ok(Self { stop, _only: only })
    }

    fn open(connect: &Connect, folder: &str) -> Result<Self, Error> {
        let only = Self::lock();
        let stop = match connect.lookup_storage_pool_by_target_path(folder) {
            // libvirt only finds active pools like this.
            Ok(pool) => {
                // The file may be newer than what libvirt knows.
                pool.refresh(0)?;
                None
            }
            // The test driver cannot look for pools by folder.
            Err(error)
                if error.code().is(ErrorNumber::NoStoragePool)
                    || error.code().is(ErrorNumber::NoSupport) =>
            {
                if let Some(pool) = Self::stopped(connect, folder)? {
                    pool.create(0)?;
                    Some(pool)
                } else {
                    let id = std::process::id();
                    let name = format!("{TEMPORARY}{id}-{}", next_number());
                    let definition = PoolDef::new_directory(&name, folder);
                    Some(connect.create_storage_pool_xml(&definition.xml(), 0)?)
                }
            }
            Err(error) => return Err(error),
        };
        Ok(Self { stop, _only: only })
    }

    /// The pool of the user for this folder that is not running. Other types
    /// than a plain folder are left out, because starting them mounts
    /// something.
    fn stopped(connect: &Connect, folder: &str) -> Result<Option<StoragePool>, Error> {
        let inactive = sys::VIR_CONNECT_LIST_STORAGE_POOLS_INACTIVE;
        let mut pools = connect.list_all_storage_pools(inactive)?.into_iter();
        Ok(pools.find(|pool| {
            let xml = pool.xml_desc(0).ok();
            let definition = xml.and_then(|xml| PoolDef::parse(xml).ok());
            definition.is_some_and(|it| {
                it.kind() == Some(PoolType::Directory)
                    && it.path().map(Path::new) == Some(Path::new(folder))
            })
        }))
    }
}

impl Drop for TemporaryPool {
    fn drop(&mut self) {
        // This only stops the pool. The files stay.
        if let Some(pool) = &self.stop
            && let Err(error) = pool.destroy()
        {
            tracing::warn!("Could not stop a temporary storage pool: {error}");
        }
    }
}

fn next_number() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The title of a file in the list of steps.
fn step(file: &VmFile) -> JobStep {
    JobStep {
        title: match &file.kind {
            VmFileKind::Disk(target) | VmFileKind::Image(target) => {
                gettext("Disk {name}").replace("{name}", target)
            }
            VmFileKind::SnapshotMemory => gettext("Memory of a snapshot"),
            VmFileKind::Nvram => gettext("Firmware settings"),
            VmFileKind::TpmState => gettext("TPM state"),
        },
        detail: file.path.clone(),
    }
}

/// `files` are those to delete, as they were in the plan.
pub fn delete(
    connect: &Connect,
    id: &VmId,
    files: &[VmFile],
    job: &mut JobContext,
) -> Result<(), VcError> {
    let domain = lookup(connect, id).map_err(virt)?;
    if domain.is_active().map_err(virt)? {
        return Err(invalid_state());
    }
    let disks: Vec<&VmFile> = files
        .iter()
        // The others go with the definition.
        .filter(|file| !matches!(file.kind, VmFileKind::Nvram | VmFileKind::TpmState))
        .collect();
    let mut steps = vec![JobStep {
        title: gettext("Virtual machine"),
        detail: domain.name().unwrap_or_default(),
    }];
    steps.extend(disks.iter().map(|file| step(file)));
    job.plan(steps);

    // The user may have looked at the list for a long time.
    let plan = plan(connect, id)?;
    for file in files {
        let now = plan
            .files
            .iter()
            .find(|now| now.kind == file.kind && now.path == file.path);
        // Such as an image of a new snapshot.
        let is_needed = plan.files.iter().any(|now| {
            let mut files = files.iter();
            now.backing.as_ref() == Some(&file.path) && !files.any(|file| file.path == now.path)
        });
        if is_needed || now.is_none_or(|now| now.keep != file.keep || !now.can_delete()) {
            return Err(VcError::new(
                ErrorKind::Conflict,
                gettext("The files of this virtual machine have changed. Nothing was deleted."),
            ));
        }
    }

    undefine(connect, &domain, id, files, &plan)?;

    let mut failed = Vec::new();
    for (index, file) in disks.iter().enumerate() {
        job.step(index + 1);
        let error = match with_volume(connect, &file.path, |volume| volume.delete(0)) {
            // Someone else deleted it already.
            Ok(_) => continue,
            Err(error) => error,
        };
        tracing::warn!("Could not delete a disk: {}", error.full_text());
        failed.push((file.path.clone(), error));
    }
    let Some((_, first)) = failed.first() else {
        return Ok(());
    };
    // With quotes, a report finds the end of a path with spaces.
    let paths: Vec<_> = failed.iter().map(|(path, _)| format!("“{path}”")).collect();
    let text = gettext("The virtual machine is deleted, but these files are still there:");
    let error = VcError::new(ErrorKind::Failed, format!("{text}\n{}", paths.join("\n")));
    Err(match first.detail() {
        Some(detail) => error.with_detail(detail.clone()),
        None => error,
    })
}

fn undefine(
    connect: &Connect,
    domain: &Domain,
    id: &VmId,
    files: &[VmFile],
    plan: &DeletePlan,
) -> Result<(), VcError> {
    let backup = read_for_edit(connect, id)?;
    let mut flags = sys::VIR_DOMAIN_UNDEFINE_MANAGED_SAVE;
    if plan.snapshots > 0 {
        flags |= sys::VIR_DOMAIN_UNDEFINE_SNAPSHOTS_METADATA;
    }
    if connect.driver_type().is_ok_and(|driver| driver == "QEMU") {
        flags |= sys::VIR_DOMAIN_UNDEFINE_CHECKPOINTS_METADATA;
    }
    // libvirt refuses to guess what should happen to these.
    for (kind, delete, keep) in [
        (
            VmFileKind::Nvram,
            sys::VIR_DOMAIN_UNDEFINE_NVRAM,
            sys::VIR_DOMAIN_UNDEFINE_KEEP_NVRAM,
        ),
        (
            VmFileKind::TpmState,
            sys::VIR_DOMAIN_UNDEFINE_TPM,
            sys::VIR_DOMAIN_UNDEFINE_KEEP_TPM,
        ),
    ] {
        if plan.files.iter().any(|file| file.kind == kind) {
            let is_wanted = files.iter().any(|file| file.kind == kind);
            flags |= if is_wanted { delete } else { keep };
        }
    }
    domain.undefine_flags(flags).map_err(virt)?;

    // If it was started just now, it still runs, only without a definition.
    // Its disks must not be deleted then.
    match lookup(connect, id) {
        Err(error) if error.code().is(ErrorNumber::NoDomain) => Ok(()),
        Err(error) => Err(virt(error)),
        Ok(_) => {
            connect
                .define_domain_xml(&backup.xml())
                .map_err(|error| from_virt(&error).with_detail(detail(&error)))?;
            Err(invalid_state())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_temporary_pools_have_such_names() {
        assert!(is_temporary_pool(&format!("{TEMPORARY}{}-0", 4711)));
        for name in [
            "default",
            "virtual-commando-images",
            "virtual-commando-1-",
            "",
        ] {
            assert!(!is_temporary_pool(name), "{name}");
        }
    }

    #[test]
    fn the_folder_of_a_tpm_may_have_other_files() {
        let folder = std::env::temp_dir().join(format!("vc-tpm-folder-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.to_str().unwrap();
        let mut users = Users {
            is_local: true,
            ..Users::default()
        };
        let other = |name: &str| Some(KeepReason::OtherContents(Some(name.into())));
        for name in [".lock", "tpm2-00.permall", "tpm-00.volatilestate"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        assert_eq!(users.other_contents(path), None);
        std::fs::write(folder.join("tpm2-00.permall.qcow2"), "").unwrap();
        assert_eq!(users.other_contents(path), other("tpm2-00.permall.qcow2"));
        // A folder with such a name is not of swtpm.
        std::fs::create_dir(folder.join("TMP2-00.permall")).unwrap();
        assert_eq!(users.other_contents(path), other("TMP2-00.permall"));

        users.is_local = false;
        let unknown = Some(KeepReason::OtherContents(None));
        assert_eq!(users.other_contents(path), unknown);
        std::fs::remove_dir_all(&folder).unwrap();
        users.is_local = true;
        assert_eq!(users.other_contents(path), unknown);
    }
}
