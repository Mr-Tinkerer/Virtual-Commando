// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the user has chosen for a new VM so far, without any widgets.
//! Everything that they left alone follows the operating system.

use std::collections::HashSet;

use virtual_commando_core::{check_display_name, free_internal_name};
use virtual_commando_libvirt::osinfo::{DetectedOs, OsFirmware, OsInfo, Resources};
use virtual_commando_libvirt::{DomainEdit, HostOptions, NewVolume, PoolOption};
use virtual_commando_xml::{
    DiskFormat, DiskSource, DomainCapabilities, Firmware, NewDisk, NewVm, NicSource, OsSupport,
    PoolType, VolumeDef,
};

use super::super::editor::{Image, Preset, free_file_name};

pub const MIB: u64 = 1 << 20;
pub const GIB: u64 = 1 << 30;
/// Memory changes in steps of this size.
pub const MEMORY_STEP: u64 = 512 * MIB;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// An ISO image, for an empty disk.
    #[default]
    Media,
    /// A disk with something on it.
    Disk,
}

/// The firmware that the user wants for most VMs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FirmwareChoice {
    /// Whatever fits the operating system.
    #[default]
    Recommended,
    Always(Firmware),
}

/// From the preferences.
#[derive(Clone, Debug)]
pub struct Defaults {
    /// Empty for the first one.
    pub pool: String,
    pub network: Preset,
    pub firmware: FirmwareChoice,
    pub format: DiskFormat,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            pool: String::new(),
            network: Preset::Nat,
            firmware: FirmwareChoice::Recommended,
            format: DiskFormat::Qcow2,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub host: HostOptions,
    pub defaults: Defaults,
    /// The internal names of the other VMs.
    pub taken: HashSet<String>,
    /// For a host without a running pool: the one that Create makes.
    pub planned_pool: Option<PoolOption>,

    pub source: Source,
    media: Option<Image>,
    disk: Option<Image>,
    /// What is on the ISO image.
    pub detected: Option<DetectedOs>,
    detected_os: Option<OsInfo>,
    /// The choice of the user, which can also be that they don't know it.
    chosen_os: Option<Option<OsInfo>>,

    // `None` for what follows the operating system or the host.
    name: Option<String>,
    vcpus: Option<u32>,
    memory: Option<u64>,
    disk_size: Option<u64>,
    pool: Option<String>,
    network: Option<NicSource>,
    firmware: Option<Firmware>,
    tpm: Option<bool>,
}

impl Draft {
    // The source

    pub fn image(&self) -> Option<&Image> {
        match self.source {
            Source::Media => self.media.as_ref(),
            Source::Disk => self.disk.as_ref(),
        }
    }

    /// Forgets what the old one was detected as.
    pub fn set_image(&mut self, image: Option<Image>) {
        let old = match self.source {
            Source::Media => &mut self.media,
            Source::Disk => &mut self.disk,
        };
        if *old == image {
            return;
        }
        // Without an image, the user has chosen the system for the next one.
        let is_other = old.is_some();
        *old = image;
        if self.source == Source::Media && is_other {
            self.detected = None;
            self.detected_os = None;
            self.chosen_os = None;
        }
    }

    /// What is on the image counts more than what the user chose before picking
    /// it. `systems` are all that libosinfo knows.
    pub fn set_detected(&mut self, detected: Option<DetectedOs>, systems: &[OsInfo]) {
        let id = detected.as_ref().and_then(|found| found.id.as_ref());
        self.detected_os = systems.iter().find(|os| Some(&os.id) == id).cloned();
        if self.detected_os.is_some() {
            self.chosen_os = None;
        }
        self.detected = detected;
    }

    // The operating system

    /// `None` if nobody knows it.
    pub fn os(&self) -> Option<&OsInfo> {
        match &self.chosen_os {
            Some(os) => os.as_ref(),
            None if self.source == Source::Media => self.detected_os.as_ref(),
            None => None,
        }
    }

    pub fn is_detected(&self) -> bool {
        self.source == Source::Media
            && self.detected_os.is_some()
            && self.os().map(|os| &os.id) == self.detected_os.as_ref().map(|os| &os.id)
    }

    pub fn choose_os(&mut self, os: Option<OsInfo>) {
        if self.os().map(|os| &os.id) != os.as_ref().map(|os| &os.id) {
            self.chosen_os = Some(os);
        }
    }

    /// Windows 11 only installs with Secure Boot and a TPM.
    pub fn is_windows_11(&self) -> bool {
        self.os()
            .is_some_and(|os| os.id == "http://microsoft.com/win/11")
    }

    // The name

    pub fn name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.suggested_name())
    }

    /// Such as "Fedora Linux 44", or "Fedora Linux 44 (2)" for the next one.
    fn suggested_name(&self) -> String {
        let name = match self.os() {
            Some(os) => os.name.clone(),
            None => gettextrs::gettext("New VM"),
        };
        let name = name.strip_prefix("Microsoft ").unwrap_or(&name).to_owned();
        let is_free = |name: &str| {
            let plain = free_internal_name(name, |_| false);
            !self.taken.contains(&plain)
        };
        if is_free(&name) {
            return name;
        }
        (2..)
            .map(|number| format!("{name} ({number})"))
            .find(|name| is_free(name))
            .expect("there are enough numbers")
    }

    pub fn set_name(&mut self, name: &str) {
        if self.name() != name {
            self.name = Some(name.into());
        }
    }

    pub fn name_problem(&self) -> Option<String> {
        check_display_name(&self.name())
            .err()
            .map(|problem| problem.text())
    }

    pub fn internal_name(&self) -> String {
        free_internal_name(&self.name(), |name| self.taken.contains(name))
    }

    // Resources

    /// What the operating system should have, on a host of any size.
    pub fn recommended(&self) -> Resources {
        let known = self.os().map(|os| os.recommended);
        let resources = known.unwrap_or(Resources::UNKNOWN);
        let or = |value: u64, other| if value == 0 { other } else { value };
        Resources {
            vcpus: resources.vcpus.max(1),
            memory: or(resources.memory, Resources::UNKNOWN.memory),
            disk: or(resources.disk, Resources::UNKNOWN.disk),
        }
    }

    pub fn max_vcpus(&self) -> u32 {
        let limit = self
            .capabilities()
            .and_then(DomainCapabilities::max_vcpus)
            .unwrap_or(255);
        // More than the host has only make a VM slower.
        self.host
            .cpu_threads
            .map_or(limit, |threads| threads.min(limit))
            .max(1)
    }

    pub fn vcpus(&self) -> u32 {
        let wanted = self.vcpus.unwrap_or(self.recommended().vcpus);
        wanted.min(self.max_vcpus())
    }

    pub fn set_vcpus(&mut self, vcpus: u32) {
        if self.vcpus() != vcpus {
            self.vcpus = Some(vcpus);
        }
    }

    /// In bytes, like everything about memory and disks.
    pub fn max_memory(&self) -> u64 {
        let host = self.host.memory.unwrap_or(1024 * GIB);
        (host / MEMORY_STEP * MEMORY_STEP).max(MEMORY_STEP)
    }

    /// Without a choice, the host keeps at least half of its memory, unless
    /// the system needs more.
    pub fn memory(&self) -> u64 {
        if let Some(memory) = self.memory {
            return memory;
        }
        let max = self.max_memory();
        let half = (max / 2 / MEMORY_STEP * MEMORY_STEP).max(MEMORY_STEP);
        let needs = self.os().map_or(0, |os| os.needs.memory);
        self.recommended().memory.min(half.max(needs)).min(max)
    }

    pub fn set_memory(&mut self, memory: u64) {
        if self.memory() != memory {
            self.memory = Some(memory);
        }
    }

    pub fn disk_size(&self) -> u64 {
        let size = self.disk_size.unwrap_or(self.recommended().disk);
        size.div_ceil(GIB) * GIB
    }

    pub fn set_disk_size(&mut self, size: u64) {
        if self.disk_size() != size {
            self.disk_size = Some(size);
        }
    }

    /// Those that can have a new disk.
    pub fn pools(&self) -> Vec<&PoolOption> {
        let pools = self.host.pools.iter().filter(|pool| pool.has_files());
        let pools: Vec<_> = pools.collect();
        if pools.is_empty() {
            return self.planned_pool.iter().collect();
        }
        pools
    }

    pub fn pool(&self) -> Option<&PoolOption> {
        let pools = self.pools();
        let find = |name: &str| pools.iter().find(|pool| pool.name == name);
        self.pool
            .as_deref()
            .and_then(find)
            .or_else(|| find(&self.defaults.pool))
            .or_else(|| find("default"))
            .or_else(|| pools.first())
            .copied()
    }

    /// Whether Create has to make the pool first.
    pub fn is_pool_planned(&self) -> bool {
        self.source == Source::Media
            && self.pool().is_some()
            && self.pool() == self.planned_pool.as_ref()
            && !self.host.pools.iter().any(PoolOption::has_files)
    }

    pub fn set_pool(&mut self, name: &str) {
        self.pool = Some(name.into());
    }

    // Network and firmware

    /// Those that the host has.
    pub fn presets(&self) -> Vec<Preset> {
        Preset::ALL
            .into_iter()
            .filter(|preset| !preset.sources(&self.host).is_empty())
            .collect()
    }

    /// `None` only on a host without any network.
    pub fn network(&self) -> Option<NicSource> {
        self.network.clone().or_else(|| {
            [
                self.defaults.network,
                Preset::Nat,
                Preset::Bridged,
                Preset::User,
            ]
            .into_iter()
            .find_map(|preset| preset.first(&self.host))
        })
    }

    pub fn set_network(&mut self, network: NicSource) {
        if self.network() != Some(network.clone()) {
            self.network = Some(network);
        }
    }

    fn capabilities(&self) -> Option<&DomainCapabilities> {
        self.host.capabilities.as_ref()
    }

    fn has(&self, firmware: Firmware) -> bool {
        let Some(host) = self.capabilities() else {
            return true;
        };
        let is_known = match firmware {
            Firmware::Bios => true,
            Firmware::Uefi { secure_boot: false } => host.has_uefi(),
            _ => host.has_secure_boot(),
        };
        is_known && host.has_firmware(firmware) != Some(false)
    }

    /// Without a choice, that is what the operating system starts with, even if
    /// the preferences say something else.
    pub fn firmware(&self) -> Firmware {
        if let Some(firmware) = self.firmware {
            return firmware;
        }
        const PLAIN: Firmware = Firmware::Uefi { secure_boot: false };
        const SECURE: Firmware = Firmware::Uefi { secure_boot: true };
        let kind = self.os().map(|os| os.firmware);
        let wanted = match (self.defaults.firmware, kind) {
            (FirmwareChoice::Always(Firmware::Bios), Some(OsFirmware::OnlyUefi)) => PLAIN,
            (FirmwareChoice::Always(Firmware::Uefi { .. }), Some(OsFirmware::Bios)) => {
                Firmware::Bios
            }
            (FirmwareChoice::Always(firmware), _) => firmware,
            (FirmwareChoice::Recommended, Some(OsFirmware::Both | OsFirmware::OnlyUefi)) => PLAIN,
            (FirmwareChoice::Recommended, _) => Firmware::Bios,
        };
        let wanted = if self.is_windows_11() { SECURE } else { wanted };
        [wanted, PLAIN]
            .into_iter()
            .find(|firmware| self.has(*firmware))
            .unwrap_or(Firmware::Bios)
    }

    pub fn set_firmware(&mut self, firmware: Firmware) {
        if self.firmware() != firmware {
            self.firmware = Some(firmware);
        }
    }

    pub fn can_have_tpm(&self) -> bool {
        self.capabilities()
            .is_none_or(|host| host.tpm_backends().contains(&"emulator"))
    }

    pub fn tpm(&self) -> bool {
        self.can_have_tpm() && self.tpm.unwrap_or_else(|| self.is_windows_11())
    }

    pub fn set_tpm(&mut self, tpm: bool) {
        if self.tpm() != tpm {
            self.tpm = Some(tpm);
        }
    }

    // The result

    /// The new disk, for a pool with the files `existing`. `None` if the VM
    /// gets one that is there already.
    pub fn volume(&self, existing: &[VolumeDef]) -> Option<NewVolume> {
        if self.source == Source::Disk {
            return None;
        }
        let pool = self.pool()?;
        let format = &self.defaults.format;
        let name = free_file_name(&self.internal_name(), format, |name| {
            existing.iter().any(|volume| volume.name() == Some(name))
        });
        Some(NewVolume {
            path: format!("{}/{name}", pool.path),
            definition: VolumeDef::new(&name, self.disk_size(), format),
            pool: pool.name.clone(),
        })
    }

    /// `is_on_ssd` is about the disk. `None` if something is missing.
    pub fn edit(&self, volume: Option<NewVolume>, is_on_ssd: bool) -> Option<DomainEdit> {
        let image = self.image()?;
        let (source, format) = match &volume {
            Some(volume) => (
                DiskSource::File(volume.path.clone()),
                volume.definition.format()?,
            ),
            None if self.source == Source::Disk => (image.source.clone(), image.format.clone()),
            None => return None,
        };
        let (name, title) = (self.internal_name(), self.name().trim().to_owned());
        let new = NewVm {
            title: (title != name).then_some(title),
            name,
            os: self
                .os()
                .map_or_else(OsSupport::unknown, |os| os.support.clone()),
            vcpus: self.vcpus(),
            memory: self.memory(),
            firmware: self.firmware(),
            tpm: self.tpm(),
            disk: Some(NewDisk {
                source,
                format,
                discard: is_on_ssd,
            }),
            cdrom: (self.source == Source::Media).then(|| image.source.clone()),
            network: self.network(),
        };
        let mut edit = DomainEdit::for_new_vm(new.definition(self.capabilities()?));
        if let Some(volume) = volume {
            edit.create_volume(volume);
        }
        Some(edit)
    }
}

/// The pool that virt-manager and other tools also make on a new host.
pub fn default_pool(is_session: bool) -> Option<PoolOption> {
    let path = if is_session {
        let data = gtk::glib::user_data_dir().join("libvirt/images");
        data.to_str()?.to_owned()
    } else {
        "/var/lib/libvirt/images".into()
    };
    Some(PoolOption {
        name: "default".into(),
        kind: Some(PoolType::Directory),
        path,
        available: None,
    })
}

#[cfg(test)]
mod tests {
    use virtual_commando_libvirt::NetworkOption;
    use virtual_commando_xml::{DiskDevice, ForwardMode};

    use super::*;

    const HOST: &str = include_str!("../../../../../vc-xml/tests/new_vm/host.xml");

    fn os(id: &str, name: &str, firmware: OsFirmware) -> OsInfo {
        OsInfo {
            id: id.into(),
            name: name.into(),
            keywords: String::new(),
            released: None,
            is_supported: true,
            firmware,
            needs: Resources {
                vcpus: 1,
                memory: 2 * GIB,
                disk: 10 * GIB,
            },
            recommended: Resources {
                vcpus: 2,
                memory: 4 * GIB,
                disk: 20 * GIB,
            },
            support: OsSupport {
                id: Some(id.into()),
                virtio_disk: true,
                virtio_network: true,
                ..OsSupport::unknown()
            },
        }
    }

    fn systems() -> Vec<OsInfo> {
        vec![
            os(
                "http://fedoraproject.org/fedora/44",
                "Fedora Linux 44",
                OsFirmware::Both,
            ),
            os(
                "http://microsoft.com/win/11",
                "Microsoft Windows 11",
                OsFirmware::OnlyUefi,
            ),
            os(
                "http://microsoft.com/win/xp",
                "Microsoft Windows XP",
                OsFirmware::Bios,
            ),
        ]
    }

    fn pool(name: &str) -> PoolOption {
        PoolOption {
            name: name.into(),
            kind: Some(PoolType::Directory),
            path: format!("/{name}"),
            available: Some(100 * GIB),
        }
    }

    fn iso(path: &str) -> Image {
        Image {
            source: DiskSource::File(path.into()),
            format: DiskFormat::Raw,
        }
    }

    /// With an ISO image of the system at this place in `systems`.
    fn draft(system: usize) -> Draft {
        let network = |name: &str, mode| NetworkOption {
            name: name.into(),
            mode,
            active: true,
        };
        let mut draft = Draft {
            host: HostOptions {
                capabilities: Some(DomainCapabilities::parse(HOST).unwrap()),
                cpu_threads: Some(8),
                memory: Some(16 * GIB - 200 * MIB),
                networks: vec![
                    network("lab", None),
                    network("default", Some(ForwardMode::Nat)),
                ],
                pools: vec![pool("isos"), pool("default")],
                ..HostOptions::default()
            },
            ..Draft::default()
        };
        draft.set_image(Some(iso("/isos/a.iso")));
        let found = DetectedOs {
            id: Some(systems()[system].id.clone()),
            architecture: Some("x86_64".into()),
            is_bootable: true,
        };
        draft.set_detected(Some(found), &systems());
        draft
    }

    #[test]
    fn an_image_counts_more_than_an_earlier_choice() {
        let fedora = draft(0).detected;
        let mut draft = Draft::default();
        draft.choose_os(Some(systems()[1].clone()));
        draft.set_image(Some(iso("/isos/a.iso")));
        draft.set_detected(None, &systems());
        assert_eq!(draft.os(), Some(&systems()[1]));
        draft.set_detected(fedora, &systems());
        assert!(draft.is_detected());
        assert_eq!(draft.os(), Some(&systems()[0]));
    }

    #[test]
    fn everything_follows_the_system_until_it_is_chosen() {
        let mut draft = draft(0);
        assert!(draft.is_detected());
        assert_eq!(draft.name(), "Fedora Linux 44");
        assert_eq!(draft.internal_name(), "Fedora_Linux_44");
        assert_eq!((draft.vcpus(), draft.memory()), (2, 4 * GIB));
        assert_eq!(draft.disk_size(), 20 * GIB);
        assert_eq!(draft.pool().unwrap().name, "default");
        assert_eq!(draft.network(), Some(NicSource::Network("default".into())));
        assert_eq!(draft.firmware(), Firmware::Uefi { secure_boot: false });
        assert!(!draft.tpm());

        // What a widget shows already is no choice.
        draft.set_name("Fedora Linux 44");
        draft.set_memory(4 * GIB);
        draft.set_tpm(false);
        draft.set_vcpus(6);
        draft.choose_os(Some(systems()[1].clone()));
        assert!(!draft.is_detected());
        assert_eq!(draft.name(), "Windows 11");
        assert_eq!(draft.vcpus(), 6);
        assert_eq!(draft.firmware(), Firmware::Uefi { secure_boot: true });
        assert!(draft.tpm());

        draft.choose_os(None);
        assert_eq!(draft.name(), "New VM");
        assert_eq!(draft.firmware(), Firmware::Bios);
        // Another medium is another system.
        draft.set_image(Some(iso("/isos/b.iso")));
        assert!(draft.os().is_none() && draft.detected.is_none());
    }

    #[test]
    fn a_small_host_keeps_half_of_its_memory() {
        let mut draft = draft(0);
        draft.host.memory = Some(6 * GIB);
        draft.host.cpu_threads = Some(1);
        assert_eq!((draft.vcpus(), draft.memory()), (1, 3 * GIB));
        draft.host.memory = Some(3 * GIB);
        assert_eq!(draft.memory(), 2 * GIB);
        draft.set_memory(3 * GIB);
        assert_eq!(draft.memory(), 3 * GIB);
    }

    #[test]
    fn the_preferences_count_unless_the_system_cannot_start() {
        let always = |firmware| Defaults {
            firmware: FirmwareChoice::Always(firmware),
            network: Preset::HostOnly,
            pool: "isos".into(),
            format: DiskFormat::Raw,
        };
        let mut xp = draft(2);
        assert_eq!(xp.firmware(), Firmware::Bios);
        xp.defaults = always(Firmware::Uefi { secure_boot: true });
        assert_eq!(xp.firmware(), Firmware::Bios);
        let mut fedora = draft(0);
        fedora.defaults = always(Firmware::Bios);
        assert_eq!(fedora.firmware(), Firmware::Bios);
        assert_eq!(fedora.network(), Some(NicSource::Network("lab".into())));
        assert_eq!(fedora.pool().unwrap().name, "isos");
        let volume = fedora.volume(&[]).unwrap();
        assert_eq!(volume.path, "/isos/Fedora_Linux_44.raw");
        let mut windows = draft(1);
        windows.defaults = always(Firmware::Bios);
        assert_eq!(windows.firmware(), Firmware::Uefi { secure_boot: true });
    }

    #[test]
    fn names_and_files_of_others_stay_free() {
        let mut draft = draft(0);
        draft.taken.insert("Fedora_Linux_44".into());
        assert_eq!(draft.name(), "Fedora Linux 44 (2)");
        assert_eq!(draft.internal_name(), "Fedora_Linux_44_2");
        draft.set_name("Fedora Linux 44");
        assert_eq!(draft.internal_name(), "Fedora_Linux_44_2");
        draft.set_name(" ");
        assert!(draft.name_problem().is_some());
        draft.set_name("web");
        assert!(draft.name_problem().is_none());
        let there = VolumeDef::new("web.qcow2", GIB, &DiskFormat::Qcow2);
        let volume = draft.volume(&[there]).unwrap();
        assert_eq!(volume.path, "/default/web-2.qcow2");
    }

    #[test]
    fn a_host_without_a_pool_gets_one() {
        let mut draft = draft(0);
        draft.host.pools.clear();
        assert!(draft.pool().is_none());
        draft.planned_pool = default_pool(false);
        assert!(draft.is_pool_planned());
        let volume = draft.volume(&[]).unwrap();
        assert_eq!(volume.path, "/var/lib/libvirt/images/Fedora_Linux_44.qcow2");
        draft.source = Source::Disk;
        assert!(!draft.is_pool_planned());
    }

    #[test]
    fn the_definition_has_all_of_it() {
        let mut media = draft(1);
        media.set_name("Büro");
        let volume = media.volume(&[]);
        let edit = media.edit(volume, true).unwrap();
        assert_eq!(edit.new_volumes().count(), 1);
        let domain = &edit.definition;
        assert_eq!(domain.title(), Some("Büro"));
        assert_eq!(domain.name(), Some(&*media.internal_name()));
        assert_eq!(domain.firmware(), Some(media.firmware()));
        let disks: Vec<_> = domain
            .disks()
            .map(|disk| (disk.device_type(), disk.source()))
            .collect();
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[1].1, Some(DiskSource::File("/isos/a.iso".into())));

        let mut existing = draft(0);
        existing.source = Source::Disk;
        assert!(existing.edit(None, false).is_none());
        assert!(existing.os().is_none());
        let image = Image {
            source: DiskSource::File("/default/old.vmdk".into()),
            format: DiskFormat::from("vmdk"),
        };
        existing.set_image(Some(image.clone()));
        // The ISO image is still there when the user goes back.
        existing.source = Source::Media;
        assert!(existing.is_detected());
        existing.source = Source::Disk;
        let edit = existing.edit(existing.volume(&[]), false).unwrap();
        assert_eq!(edit.new_volumes().count(), 0);
        let disks: Vec<_> = edit.definition.disks().collect();
        assert_eq!(disks[0].source(), Some(image.source));
        assert_eq!(disks[0].format(), Some(image.format));
        assert_eq!(disks[1].device_type(), Some(DiskDevice::CdRom));
        assert_eq!(disks[1].source(), None);
    }
}
