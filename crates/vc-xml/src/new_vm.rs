// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Makes the definition of a new VM from what the user chose, what its
//! operating system can work with, and what the host has.

use crate::device::{
    Channel, DiscardMode, Disk, DiskBus, DiskDevice, DiskFormat, DiskSource, Graphics, Input,
    InputBus, InputKind, Interface, NicModel, NicSource, Rng, RngBackend, Sound, SoundModel, Tpm,
    TpmBackend, TpmModel, TpmVersion, Video, VideoModel, random_serial,
};
use crate::domain::{CpuModel, DomainDef, Firmware, Topology, USB3_PORTS};
use crate::host::DomainCapabilities;
use crate::tree::Element;

/// How many more devices with a PCI address can be added while the VM runs.
/// virt-install does the same.
const SPARE_PORTS: usize = 14;

/// What makes Windows faster. Those that depend on others come after them.
const HYPERV: [&str; 10] = [
    "relaxed",
    "vapic",
    "spinlocks",
    "vpindex",
    "runtime",
    "synic",
    "stimer",
    "frequencies",
    "tlbflush",
    "ipi",
];

/// What an operating system can work with right after it is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsSupport {
    /// The libosinfo ID. `None` when the user does not know it.
    pub id: Option<String>,
    pub is_windows: bool,
    /// Whether it can start on the Q35 chipset, which has SATA and PCI
    /// Express. Anything from the last 15 years can.
    pub q35: bool,
    pub virtio_disk: bool,
    pub virtio_network: bool,
    pub virtio_graphics: bool,
    pub virtio_rng: bool,
    pub qxl: bool,
}

impl OsSupport {
    /// What most systems can work with, without any driver of their own.
    pub fn unknown() -> Self {
        Self {
            id: None,
            is_windows: false,
            q35: true,
            virtio_disk: false,
            virtio_network: false,
            virtio_graphics: false,
            virtio_rng: false,
            qxl: false,
        }
    }
}

/// The disk of a new VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDisk {
    pub source: DiskSource,
    pub format: DiskFormat,
    /// Whether deleted data gives its space back to the host.
    pub discard: bool,
}

/// What the user chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewVm {
    /// The internal name.
    pub name: String,
    /// What the user calls it, if that is different.
    pub title: Option<String>,
    pub os: OsSupport,
    pub vcpus: u32,
    /// In bytes.
    pub memory: u64,
    pub firmware: Firmware,
    pub tpm: bool,
    pub disk: Option<NewDisk>,
    /// The image of the installation medium, which starts as long as the disk
    /// is empty.
    pub cdrom: Option<DiskSource>,
    pub network: Option<NicSource>,
}

impl NewVm {
    /// `host` is for a VM of the same kind. Its emulator, architecture and
    /// hypervisor are what the VM gets.
    pub fn definition(&self, host: &DomainCapabilities) -> DomainDef {
        let arch = host.architecture().unwrap_or("x86_64");
        let is_x86 = matches!(arch, "x86_64" | "i686");
        let q35 = is_x86 && self.os.q35;
        let hypervisor = host.hypervisor().unwrap_or("kvm");
        let mut root = Element::new("domain")
            .with("@type", hypervisor)
            .with("name", &self.name);
        if let Some(title) = &self.title {
            root = root.with("title", title);
        }
        let machine = match (is_x86, self.os.q35) {
            (true, true) => "q35",
            (true, false) => "pc",
            (false, _) => "virt",
        };
        let os = Element::new("os")
            .with("type", "hvm")
            .with("type@arch", arch)
            .with("type@machine", machine);
        let mut vm = DomainDef::parse(root.with_child(os).to_string()).expect("it has a name");

        vm.set_os_id(self.os.id.as_deref());
        vm.set_memory(self.memory, self.memory);
        vm.set_vcpus(self.vcpus, self.vcpus);
        let is_kvm = hypervisor == "kvm";
        vm.set_cpu(&if is_kvm && host.has_cpu_mode("host-passthrough") {
            CpuModel::HostPassthrough
        } else if host.has_cpu_mode("maximum") {
            CpuModel::Maximum
        } else {
            CpuModel::HostModel
        });
        // libvirt would make a socket of each vCPU, and Windows for PCs only
        // uses two sockets.
        vm.set_topology(Some(Topology {
            sockets: 1,
            cores: self.vcpus,
            threads: 1,
        }));
        vm.set_firmware(self.firmware);

        let root = vm.element_mut();
        root.push(self.features(host, is_x86, is_kvm));
        root.push(self.clock(is_x86, is_kvm));
        root.push(
            Element::new("pm")
                .with("suspend-to-mem@enabled", "no")
                .with("suspend-to-disk@enabled", "no"),
        );
        self.add_devices(&mut vm, host, is_x86, q35);
        vm
    }

    fn features(&self, host: &DomainCapabilities, is_x86: bool, is_kvm: bool) -> Element {
        let mut features = Element::new("features").with_child(Element::new("acpi"));
        if !is_x86 {
            return features;
        }
        features.push(Element::new("apic"));
        if self.os.is_windows && self.os.q35 && is_kvm {
            let usable = host.hyperv_features();
            let usable: Vec<_> = HYPERV.iter().filter(|name| usable.contains(name)).collect();
            if !usable.is_empty() {
                let mut hyperv = Element::new("hyperv").with("@mode", "custom");
                for name in usable {
                    let mut feature = Element::new(name).with("@state", "on");
                    if *name == "spinlocks" {
                        feature.set_attribute("retries", "8191");
                    }
                    hyperv.push(feature);
                }
                features.push(hyperv);
            }
        }
        features.push(Element::new("vmport").with("@state", "off"));
        features
    }

    fn clock(&self, is_x86: bool, is_kvm: bool) -> Element {
        let offset = if self.os.is_windows {
            "localtime"
        } else {
            "utc"
        };
        let mut clock = Element::new("clock").with("@offset", offset);
        if !is_x86 {
            return clock;
        }
        let timer = |name| Element::new("timer").with("@name", name);
        clock.push(timer("rtc").with("@tickpolicy", "catchup"));
        clock.push(timer("pit").with("@tickpolicy", "delay"));
        clock.push(timer("hpet").with("@present", "no"));
        if self.os.is_windows && is_kvm {
            clock.push(timer("hypervclock").with("@present", "yes"));
        }
        clock
    }

    fn add_devices(&self, vm: &mut DomainDef, host: &DomainCapabilities, is_x86: bool, q35: bool) {
        // libvirt refuses to put a port before the root, which it adds.
        if q35 || !is_x86 {
            vm.add_device(pci("pcie-root"));
            for _ in 0..SPARE_PORTS {
                vm.add_device(pci("pcie-root-port"));
            }
            let usb = Element::new("controller")
                .with("@type", "usb")
                .with("@model", "qemu-xhci")
                .with("@ports", &USB3_PORTS.to_string());
            vm.add_device(usb);
        }
        let plain_bus = match (is_x86, q35) {
            (true, true) => DiskBus::Sata,
            (true, false) => DiskBus::Ide,
            (false, _) => DiskBus::Scsi,
        };
        let mut boot = Vec::new();
        if let Some(new) = &self.disk {
            let bus = if self.os.virtio_disk || !is_x86 {
                DiskBus::Virtio
            } else {
                plain_bus.clone()
            };
            let mut disk = Disk::new(DiskDevice::Disk, bus, new.format.clone());
            disk.set_source(Some(&new.source));
            disk.set_serial(Some(&random_serial()));
            if new.discard {
                disk.set_discard(Some(DiscardMode::Unmap));
            }
            boot.push(vm.add_disk(disk));
        }
        // It is there without an image too, to insert one later.
        let mut cdrom = Disk::new(DiskDevice::CdRom, plain_bus, DiskFormat::Raw);
        cdrom.set_source(self.cdrom.as_ref());
        let cdrom = vm.add_disk(cdrom);
        if self.cdrom.is_some() {
            boot.push(cdrom);
        }
        if let Some(network) = &self.network {
            vm.add_device(Interface::new(network, self.network_model(q35, is_x86)).0);
        }
        vm.add_device(Element::new("console").with("@type", "pty"));
        vm.add_device(Channel::guest_agent().0);
        if host.graphics_types().contains(&"spice") {
            vm.add_device(Channel::spice_agent().0);
        }
        vm.add_device(Input::new(&InputKind::Tablet, &InputBus::Usb).0);
        if !is_x86 {
            vm.add_device(Input::new(&InputKind::Keyboard, &InputBus::Usb).0);
        }
        if self.tpm {
            let models = host.tpm_models();
            let model = if models.contains(&TpmModel::Crb) || models.is_empty() {
                TpmModel::Crb
            } else {
                TpmModel::Tis
            };
            let backend = TpmBackend::Emulator(Some(TpmVersion::V2));
            vm.add_device(Tpm::new(model, &backend).0);
        }
        if host.graphics_types().contains(&"spice") {
            vm.add_device(Graphics::spice().0);
        } else {
            vm.add_device(
                Element::new("graphics")
                    .with("@type", "vnc")
                    .with("listen@type", "none"),
            );
        }
        if is_x86 {
            let model = if q35 {
                SoundModel::Ich9
            } else {
                SoundModel::Ac97
            };
            vm.add_device(Sound::new(&model).0);
        }
        vm.add_device(Video::new(self.video_model(host, is_x86)).0);
        if self.os.virtio_rng {
            vm.add_device(Rng::new(&RngBackend::Random("/dev/urandom".into())).0);
        }
        vm.set_boot_order(&boot);
    }

    fn network_model(&self, q35: bool, is_x86: bool) -> NicModel {
        if self.os.virtio_network || !is_x86 {
            NicModel::Virtio
        } else if q35 {
            NicModel::E1000e
        } else {
            NicModel::Rtl8139
        }
    }

    fn video_model(&self, host: &DomainCapabilities, is_x86: bool) -> VideoModel {
        let usable = host.video_models();
        let has = |model| usable.is_empty() || usable.contains(&model);
        if (self.os.virtio_graphics || !is_x86) && has(VideoModel::Virtio) {
            VideoModel::Virtio
        } else if self.os.qxl && usable.contains(&VideoModel::Qxl) {
            VideoModel::Qxl
        } else {
            VideoModel::Vga
        }
    }
}

fn pci(model: &str) -> Element {
    Element::new("controller")
        .with("@type", "pci")
        .with("@model", model)
}
