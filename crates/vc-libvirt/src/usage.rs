// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the volumes are and which VMs need them, for the Storage page. It only
//! reads what libvirt knows already, because it runs every few seconds. Before
//! something is deleted, `Users` in `delete.rs` looks everywhere.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use virt::connect::Connect;
use virt::domain::Domain;
use virt::error::{Error, ErrorNumber};
use virt::sys;
use virtual_commando_core::{ErrorKind, VcError, VmId};
use virtual_commando_xml::{DiskFormat, DomainDef, Element, TpmStorage, VolumeDef};

use crate::delete::{backing_paths, has_host_files, source_path};
use crate::domain::definition;
use crate::error::from_virt;
use crate::rename::snapshots;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VolumeRole {
    Disk,
    /// Other images only store their differences to it.
    BaseImage,
    /// What changed since a snapshot.
    SnapshotDisk,
    SnapshotMemory,
    /// The memory of a VM that is suspended to disk.
    SavedState,
    /// The settings of a VM's firmware.
    Nvram,
    TpmState,
    IsoImage,
    /// Sets up a cloud image on its first start.
    CloudInitSeed,
    Unknown,
}

/// Who refers to one file.
#[derive(Default)]
struct FileUse {
    vms: BTreeSet<VmId>,
    roles: HashSet<VolumeRole>,
}

/// Which VMs refer to which files, by path.
#[derive(Default)]
pub struct Usage {
    has_host_files: bool,
    files: HashMap<String, FileUse>,
    /// What each image is based on.
    bases: HashMap<String, String>,
    /// The images that a running VM writes to.
    written: HashSet<String>,
    /// Paths of saved memory without a folder, because libvirt does not tell
    /// where it is.
    saved: HashMap<String, VmId>,
}

impl Usage {
    pub fn read(connect: &Connect) -> Result<Self, VcError> {
        let mut usage = Self {
            has_host_files: has_host_files(connect),
            ..Self::default()
        };
        for domain in connect.list_all_domains(0).map_err(virt)? {
            match usage.add_vm(connect, &domain) {
                // It was deleted just now.
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                result => result?,
            }
        }
        let active = sys::VIR_CONNECT_LIST_STORAGE_POOLS_ACTIVE;
        for pool in connect.list_all_storage_pools(active).unwrap_or_default() {
            for volume in pool.list_all_volumes(0).unwrap_or_default() {
                let xml = volume.xml_desc(0).ok();
                if let Some(volume) = xml.and_then(|xml| VolumeDef::parse(xml).ok()) {
                    usage.add_volume(&volume);
                }
            }
        }
        usage.follow_chains();
        Ok(usage)
    }

    /// The same file can have several paths.
    pub fn normal(&self, path: &str) -> String {
        let real = self.has_host_files.then(|| std::fs::canonicalize(path));
        let real = real.and_then(Result::ok);
        let real = real.as_deref().and_then(Path::to_str);
        real.unwrap_or(path).to_owned()
    }

    fn add(&mut self, vm: &VmId, path: &str, role: VolumeRole) {
        let file = self.files.entry(self.normal(path)).or_default();
        file.vms.insert(vm.clone());
        file.roles.insert(role);
    }

    fn add_vm(&mut self, connect: &Connect, domain: &Domain) -> Result<(), VcError> {
        let vm = VmId::new(domain.uuid_string().map_err(virt)?);
        if domain.has_managed_save(0).unwrap_or(false) {
            let name = domain.name().map_err(virt)?;
            self.saved.insert(format!("{name}.save"), vm.clone());
        }
        if domain.is_persistent().map_err(virt)? {
            let stored = definition(domain, sys::VIR_DOMAIN_XML_INACTIVE)?;
            self.add_definition(connect, &vm, &stored);
        }
        if domain.is_active().map_err(virt)? {
            let live = definition(domain, 0)?;
            self.add_definition(connect, &vm, &live);
            for disk in live.disks().filter(|disk| !disk.read_only()) {
                let source = disk.source();
                if let Some(path) = source.and_then(|source| source_path(connect, &source)) {
                    self.written.insert(self.normal(&path));
                }
            }
        }
        if domain.num_snapshots(0).unwrap_or(0) == 0 {
            return Ok(());
        }
        for (snapshot, _) in snapshots(domain)? {
            if let Some(definition) = snapshot.domain() {
                self.add_definition(connect, &vm, &definition);
            }
            for disk in snapshot.disks() {
                if let Some(path) = disk.file().or(disk.element().get("source@dev")) {
                    self.add(&vm, path, VolumeRole::SnapshotDisk);
                }
            }
            if let Some(path) = snapshot.memory_file() {
                self.add(&vm, path, VolumeRole::SnapshotMemory);
            }
        }
        Ok(())
    }

    fn add_definition(&mut self, connect: &Connect, vm: &VmId, definition: &DomainDef) {
        for disk in definition.disks() {
            let source = disk.source();
            if let Some(path) = source.and_then(|source| source_path(connect, &source)) {
                let role = match disk.is_removable() {
                    true => VolumeRole::IsoImage,
                    false => VolumeRole::Disk,
                };
                self.add(vm, &path, role);
            }
            for path in backing_paths(disk.element()) {
                self.add(vm, &path, VolumeRole::BaseImage);
            }
        }
        if let Some(path) = definition.nvram().or(definition.nvram_device()) {
            self.add(vm, path, VolumeRole::Nvram);
        }
        for tpm in definition.tpms() {
            if let Some(TpmStorage::File(path) | TpmStorage::Folder(path)) = tpm.storage() {
                self.add(vm, &path, VolumeRole::TpmState);
            }
        }
        // Anything else, such as a kernel or a shared folder.
        let parts = definition.element().elements();
        for part in parts.filter(|part| matches!(part.name(), "os" | "devices")) {
            let mut paths = Vec::new();
            all_paths(part, &mut paths);
            for path in paths {
                let path = self.normal(path);
                self.files.entry(path).or_default().vms.insert(vm.clone());
            }
        }
    }

    fn add_volume(&mut self, volume: &VolumeDef) {
        if let Some((path, base)) = volume.path().zip(volume.backing_path()) {
            self.bases.insert(self.normal(path), self.normal(base));
        }
    }

    /// Whoever needs an image also needs all that it is based on.
    fn follow_chains(&mut self) {
        let vms: Vec<_> = self
            .files
            .iter()
            .filter(|(path, _)| self.bases.contains_key(*path))
            .map(|(path, file)| (path.clone(), file.vms.clone()))
            .collect();
        for (path, vms) in vms {
            let mut seen = HashSet::from([path.clone()]);
            let mut next = self.bases.get(&path);
            // A chain can be a loop.
            while let Some(base) = next.filter(|base| seen.insert((*base).clone())) {
                let file = self.files.entry(base.clone()).or_default();
                file.vms.extend(vms.iter().cloned());
                next = self.bases.get(base);
            }
        }
        for base in self.bases.values() {
            let file = self.files.entry(base.clone()).or_default();
            file.roles.insert(VolumeRole::BaseImage);
        }
    }

    pub fn vms(&self, volume: &VolumeDef) -> Vec<VmId> {
        let path = self.normal(volume.path().unwrap_or_default());
        let mut vms = BTreeSet::new();
        if let Some(file) = self.files.get(&path) {
            vms.extend(file.vms.iter().cloned());
        }
        vms.extend(self.saved_by(&path).cloned());
        vms.into_iter().collect()
    }

    /// The names of the images that are based on it.
    pub fn overlays(&self, volume: &VolumeDef) -> Vec<String> {
        let path = self.normal(volume.path().unwrap_or_default());
        let overlays = self.bases.iter().filter(|(_, base)| **base == path);
        let names = overlays.map(|(path, _)| path.rsplit('/').next().unwrap_or(path));
        let mut names: Vec<_> = names.map(str::to_owned).collect();
        names.sort();
        names
    }

    /// Whether `volume` is directly based on `base`.
    pub fn is_base(&self, base: &VolumeDef, volume: &VolumeDef) -> bool {
        let Some((base, path)) = base.path().zip(volume.path()) else {
            return false;
        };
        let found = self.bases.get(&self.normal(path));
        found.is_some_and(|found| *found == self.normal(base))
    }

    /// Whether it can change at any time, because a VM is running with it.
    pub fn is_written(&self, volume: &VolumeDef) -> bool {
        let path = volume.path().unwrap_or_default();
        self.written.contains(&self.normal(path))
    }

    /// Whose memory it is.
    fn saved_by(&self, path: &str) -> Option<&VmId> {
        let (folder, name) = path.rsplit_once('/')?;
        // Where libvirt keeps it for the system and for a user.
        let is_known = folder.ends_with("/qemu/save");
        self.saved.get(name).filter(|_| is_known)
    }

    pub fn role(&self, volume: &VolumeDef) -> VolumeRole {
        let path = self.normal(volume.path().unwrap_or_default());
        let name = volume.name().unwrap_or_default().to_lowercase();
        if self.saved_by(&path).is_some() {
            return VolumeRole::SavedState;
        }
        let known = self.files.get(&path).and_then(|file| {
            // The first one that fits says the most.
            [
                VolumeRole::Nvram,
                VolumeRole::TpmState,
                VolumeRole::SnapshotMemory,
                VolumeRole::SnapshotDisk,
                VolumeRole::Disk,
                VolumeRole::IsoImage,
                VolumeRole::BaseImage,
            ]
            .into_iter()
            .find(|role| file.roles.contains(role))
        });
        match known {
            Some(VolumeRole::IsoImage) if is_seed(&name) => VolumeRole::CloudInitSeed,
            Some(role) => role,
            None => guess(&name, volume.format().as_ref()),
        }
    }
}

fn virt(error: Error) -> VcError {
    if error.code().is(ErrorNumber::NoDomain) {
        VcError::vm_not_found()
    } else {
        from_virt(&error)
    }
}

/// Every value that is a path.
pub fn all_paths<'a>(element: &'a Element, paths: &mut Vec<&'a str>) {
    let values = element.attributes().map(|(_, value)| value);
    let values = values.chain([element.text()]);
    paths.extend(values.filter(|it| it.starts_with('/')));
    for child in element.elements() {
        all_paths(child, paths);
    }
}

/// The usual names of the images that tools make for cloud-init.
fn is_seed(name: &str) -> bool {
    ["cloud-init", "cloudinit", "cidata", "nocloud"]
        .iter()
        .any(|part| name.contains(part))
        || name
            .split(['-', '_', '.'])
            .any(|part| matches!(part, "seed" | "ci"))
}

/// What a file is that nothing refers to. `name` is in lower case.
fn guess(name: &str, format: Option<&DiskFormat>) -> VolumeRole {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    let is_image = format.is_some_and(|format| *format != DiskFormat::Raw);
    match ending {
        Some("iso") if is_seed(name) => VolumeRole::CloudInitSeed,
        Some("iso") => VolumeRole::IsoImage,
        Some("save") => VolumeRole::SavedState,
        Some("permall") => VolumeRole::TpmState,
        _ if name.contains("_vars.") || name.ends_with(".nvram") => VolumeRole::Nvram,
        _ if format.is_some_and(|format| format.as_str() == "iso") => VolumeRole::IsoImage,
        // Everything without a known header is raw for libvirt.
        Some("img" | "raw" | "qcow2" | "vmdk" | "vdi" | "vhd" | "vhdx") => VolumeRole::Disk,
        _ if is_image => VolumeRole::Disk,
        _ => VolumeRole::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_that_nothing_refers_to_are_guessed_by_name() {
        let raw = Some(DiskFormat::Raw);
        for (name, format, role) in [
            ("debian-13.iso", &raw, VolumeRole::IsoImage),
            ("web-seed.iso", &raw, VolumeRole::CloudInitSeed),
            ("cidata.iso", &raw, VolumeRole::CloudInitSeed),
            ("seedling.iso", &raw, VolumeRole::IsoImage),
            (
                "image",
                &Some(DiskFormat::from("iso")),
                VolumeRole::IsoImage,
            ),
            ("old.img", &raw, VolumeRole::Disk),
            ("web", &Some(DiskFormat::Qcow2), VolumeRole::Disk),
            ("web.save", &raw, VolumeRole::SavedState),
            ("web_vars.fd", &raw, VolumeRole::Nvram),
            (
                "web_vars.qcow2",
                &Some(DiskFormat::Qcow2),
                VolumeRole::Nvram,
            ),
            ("tpm2-00.permall", &raw, VolumeRole::TpmState),
            ("notes.txt", &raw, VolumeRole::Unknown),
            ("notes", &None, VolumeRole::Unknown),
        ] {
            assert_eq!(guess(name, format.as_ref()), role, "{name}");
        }
    }

    #[test]
    fn a_chain_can_be_a_loop() {
        let mut usage = Usage::default();
        let vm = VmId::new("one");
        usage.add(&vm, "/a", VolumeRole::Disk);
        for (path, base) in [("/a", "/b"), ("/b", "/c"), ("/c", "/a")] {
            usage.bases.insert(path.into(), base.into());
        }
        usage.follow_chains();
        let mut volume = VolumeDef::new("c", 1, &DiskFormat::Qcow2);
        volume.set_path(Some("/c"));
        assert_eq!(usage.vms(&volume), [vm]);
        assert_eq!(usage.role(&volume), VolumeRole::BaseImage);
        assert_eq!(usage.overlays(&volume), ["b"]);
        let mut base = VolumeDef::new("a", 1, &DiskFormat::Qcow2);
        base.set_path(Some("/a"));
        assert!(usage.is_base(&base, &volume));
        assert!(!usage.is_base(&volume, &base));
    }
}
