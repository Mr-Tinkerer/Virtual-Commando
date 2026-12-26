// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Deletes VMs with their files. Losing a disk that something else needs is
//! the worst this app can do, so when in doubt, a file stays.

use std::collections::{HashMap, HashSet};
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
    Disk, DiskSource, DomainDef, Element, PoolDef, TpmBackend, TpmStorage, VolumeDef,
};

use crate::apply::read_for_edit;
use crate::domain::{definition, lookup};
use crate::error::{detail, from_virt, invalid_state};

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
    if !disks.is_empty() {
        let mut users = Users::find(connect, id)?;
        for disk in disks {
            let path = disk
                .source()
                .and_then(|source| source_path(connect, &source));
            // Without it, the plan says that the file is out of reach.
            if let Some(path) = path
                && let Err(error) = users.look_around(connect, &path)
            {
                tracing::warn!("Cannot look at a folder: {}", error.full_text());
            }
            files.extend(plan_disk(connect, &disk, &users));
        }
    }
    if let Some(path) = definition.nvram() {
        files.push(VmFile {
            kind: VmFileKind::Nvram,
            path: path.into(),
            size: None,
            keep: None,
        });
    }
    let emulated = definition
        .tpms()
        .find(|tpm| matches!(tpm.backend(), TpmBackend::Emulator(_)));
    if let Some(tpm) = emulated {
        files.push(VmFile {
            kind: VmFileKind::TpmState,
            // Else it is in a folder of libvirt.
            path: match tpm.storage() {
                Some(TpmStorage::File(path) | TpmStorage::Folder(path)) => path,
                None => String::new(),
            },
            size: None,
            keep: None,
        });
    }
    Ok(DeletePlan {
        files,
        snapshots: domain.num_snapshots(0).unwrap_or(0),
    })
}

/// `None` for a disk without any contents.
fn plan_disk(connect: &Connect, disk: &Disk<&Element>, users: &Users) -> Option<VmFile> {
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
        });
    };
    let volume = with_volume(connect, &path, |volume| volume.info());
    let size = volume.as_ref().ok().and_then(Option::as_ref);
    let size = size.map(|info| info.allocation);
    let keep = match volume {
        Ok(Some(_)) => users.reason_to_keep(&path).or_else(|| {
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
    })
}

/// `None` when it is not a path on the host.
pub fn source_path(connect: &Connect, source: &DiskSource) -> Option<String> {
    match source {
        DiskSource::File(path) | DiskSource::Block(path) => Some(path.clone()),
        DiskSource::Volume { pool, volume } => {
            let pool = connect.lookup_storage_pool_by_name(pool).ok()?;
            pool.lookup_storage_vol_by_name(volume).ok()?.path().ok()
        }
        DiskSource::Other(_) => None,
    }
}

/// Something that stores its differences to a file.
struct Overlay {
    /// What to call it.
    name: String,
    /// `None` for a VM.
    path: Option<String>,
}

/// Who else needs which file.
#[derive(Default)]
pub struct Users {
    is_local: bool,
    /// Paths and the VMs with them.
    vms: HashMap<String, String>,
    /// Paths and what stores its differences to them.
    overlays: HashMap<String, Vec<Overlay>>,
    /// Where `look_around` was.
    folders: HashSet<PathBuf>,
    /// A VM with a disk that could not be looked at, so there may be more.
    unknown: Option<String>,
}

impl Users {
    /// Looks at every VM except `id`, and at every volume of the host.
    pub fn find(connect: &Connect, id: &VmId) -> Result<Self, VcError> {
        let mut users = Self {
            is_local: connect.uri().is_ok_and(|uri| uri.contains(":///")),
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
        let mut known = HashSet::new();
        for pool in connect.list_all_storage_pools(active).unwrap_or_default() {
            for volume in pool.list_all_volumes(0).unwrap_or_default() {
                if let Ok(Some((path, backing))) = read_volume(&volume) {
                    known.insert(users.normal(&path));
                    users.add_overlay(&path, backing);
                }
            }
        }
        for path in others {
            let normal = users.normal(&path);
            let vm = users.vms.get(&normal).cloned().unwrap_or_default();
            if known.contains(&normal) {
                continue;
            }
            match with_volume(connect, &path, read_volume) {
                Ok(Some(Some((path, backing)))) => users.add_overlay(&path, backing),
                // Without a file, it has no backing file.
                Ok(None) => {}
                Ok(Some(None)) => users.unknown = Some(vm),
                Err(error) => {
                    tracing::warn!("Cannot look at a disk of {vm}: {}", error.full_text());
                    users.unknown = Some(vm);
                }
            }
        }
        Ok(users)
    }

    /// Looks at the other files in the folder of `path`, which may not be in a
    /// pool.
    pub fn look_around(&mut self, connect: &Connect, path: &str) -> Result<(), VcError> {
        let folder = Path::new(path).parent().map(Path::to_owned);
        if !folder.is_some_and(|folder| self.folders.insert(folder)) {
            return Ok(());
        }
        let files = with_volume(connect, path, |volume| {
            let volumes = volume.lookup_storage_pool()?.list_all_volumes(0)?;
            Ok(volumes
                .iter()
                .filter_map(|volume| read_volume(volume).ok()?)
                .collect::<Vec<_>>())
        })?;
        for (path, backing) in files.unwrap_or_default() {
            self.add_overlay(&path, backing);
        }
        Ok(())
    }

    /// Returns the paths of its disks.
    fn add_vm(&mut self, connect: &Connect, domain: &Domain) -> Result<Vec<String>, VcError> {
        let mut definitions = Vec::new();
        if domain.is_persistent().map_err(virt)? {
            definitions.push(definition(domain, sys::VIR_DOMAIN_XML_INACTIVE)?);
        }
        if domain.is_active().map_err(virt)? {
            definitions.push(definition(domain, 0)?);
        }
        let mut paths = Vec::new();
        for definition in definitions {
            let name = name_of(&definition);
            for disk in definition.disks() {
                let source = disk.source();
                if let Some(path) = source.and_then(|source| source_path(connect, &source)) {
                    self.vms.insert(self.normal(&path), name.clone());
                    paths.push(path);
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

    /// The same text for the same file, even through a symbolic link.
    pub fn normal(&self, path: &str) -> String {
        if self.is_local
            && let Ok(path) = std::fs::canonicalize(path)
            && let Some(path) = path.to_str()
        {
            return path.into();
        }
        path.into()
    }

    fn reason_to_keep(&self, path: &str) -> Option<KeepReason> {
        let path = self.normal(path);
        if let Some(vm) = self.vms.get(&path) {
            return Some(KeepReason::UsedBy(vm.clone()));
        }
        if let Some(overlay) = self.overlays.get(&path).and_then(|all| all.first()) {
            return Some(KeepReason::BackingFileOf(overlay.name.clone()));
        }
        self.unknown.clone().map(KeepReason::Unchecked)
    }

    /// Whether anything apart from the VM and its files at `own` may need it.
    pub fn is_needed_outside(&self, path: &str, own: &HashSet<String>) -> bool {
        let path = self.normal(path);
        let is_own = |overlay: &Overlay| overlay.path.as_ref().is_some_and(|it| own.contains(it));
        let overlays = self.overlays.get(&path);
        self.unknown.is_some()
            || self.vms.contains_key(&path)
            || overlays.is_some_and(|all| !all.iter().all(is_own))
    }
}

fn name_of(definition: &DomainDef) -> String {
    let name = definition.title().or(definition.name());
    name.unwrap_or_default().into()
}

/// The files in every `<backingStore>` of a disk.
fn backing_paths(disk: &Element) -> Vec<String> {
    let mut paths = Vec::new();
    let mut next = disk.find("backingStore");
    while let Some(store) = next {
        let path = store.get("source@file").or(store.get("source@dev"));
        paths.extend(path.map(str::to_owned));
        next = store.find("backingStore");
    }
    paths
}

/// The path of a volume and of its backing file. `None` if libvirt's
/// description makes no sense.
fn read_volume(volume: &StorageVol) -> Result<Option<(String, Option<String>)>, Error> {
    let xml = volume.xml_desc(0)?;
    Ok(VolumeDef::parse(xml).ok().and_then(|volume| {
        let backing = volume.backing_path().map(str::to_owned);
        Some((volume.path()?.to_owned(), backing))
    }))
}

/// Calls `work` with the volume at `path`, or returns `None` if there is no
/// such file. libvirt only knows volumes in active pools, so this may have to
/// start a pool for the folder, which is gone again afterwards.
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

/// Makes the files of a folder known to libvirt until it is dropped.
struct TemporaryPool {
    /// libvirt refuses a second pool for the same folder.
    _only: MutexGuard<'static, ()>,
    /// `None` if it was active before.
    stop: Option<StoragePool>,
}

impl TemporaryPool {
    fn open(connect: &Connect, folder: &str) -> Result<Self, Error> {
        static ONLY: Mutex<()> = Mutex::new(());
        // It protects no data that a panic could leave half done.
        let only = ONLY.lock().unwrap_or_else(PoisonError::into_inner);
        let stop = match connect.lookup_storage_pool_by_target_path(folder) {
            Ok(pool) if pool.is_active()? => {
                // The file may be newer than what libvirt knows.
                pool.refresh(0)?;
                None
            }
            Ok(pool) => {
                pool.create(0)?;
                Some(pool)
            }
            // The test driver cannot look for pools by folder.
            Err(error)
                if error.code().is(ErrorNumber::NoStoragePool)
                    || error.code().is(ErrorNumber::NoSupport) =>
            {
                let id = std::process::id();
                let name = format!("virtual-commando-{id}-{}", next_number());
                let definition = PoolDef::new_directory(&name, folder);
                let pool = connect.create_storage_pool_xml(&definition.xml(), 0)?;
                Some(pool)
            }
            Err(error) => return Err(error),
        };
        Ok(Self { stop, _only: only })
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
            VmFileKind::Disk(target) => gettext("Disk {name}").replace("{name}", target),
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
        .filter(|file| matches!(file.kind, VmFileKind::Disk(_)))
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
        if now.is_none_or(|now| now.keep != file.keep || !now.can_delete()) {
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
