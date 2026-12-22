// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the app shows about libvirt's domains.

use gettextrs::gettext;
use virtual_commando_core::VmSummary;
use virtual_commando_libvirt::DomainState;
pub use virtual_commando_libvirt::setup;
use virtual_commando_xml::{
    CpuModel, DiskBus, DiskDevice, DiskSource, DomainDef, Element, FilesystemDriver, Firmware,
    GraphicsType, HostDevice, Interface, NicSource, TpmBackend, UsbDevice, VideoModel,
};

use super::{HardwareRow, ProviderUi};
use crate::format;

pub struct LibvirtUi;

impl ProviderUi for LibvirtUi {
    fn hardware(&self, vm: &VmSummary) -> Vec<HardwareRow> {
        definition(vm).map(hardware).unwrap_or_default()
    }

    fn firmware(&self, vm: &VmSummary) -> Option<String> {
        Some(match definition(vm)?.firmware()? {
            Firmware::Bios => "BIOS".into(),
            Firmware::Uefi { secure_boot: true } => gettext("UEFI · Secure Boot"),
            Firmware::Uefi { secure_boot: false } => "UEFI".into(),
        })
    }
}

fn definition(vm: &VmSummary) -> Option<&DomainDef> {
    vm.data.get::<DomainState>()?.definition()
}

fn hardware(domain: &DomainDef) -> Vec<HardwareRow> {
    let mut rows = vec![processor(domain)];
    let mut add = |icon, title: String, parts: Vec<Option<String>>| {
        rows.push(HardwareRow {
            icon,
            title,
            summary: join(parts),
        });
    };
    if let Some(memory) = domain.memory() {
        let max = domain.max_memory().filter(|&max| max > memory);
        let max = max.map(|max| gettext("up to {size}").replace("{size}", &format::bytes(max)));
        add(
            "vc-memory-symbolic",
            gettext("Memory"),
            vec![Some(format::bytes(memory)), max],
        );
    }
    for disk in domain.disks() {
        let (icon, title) = match disk.device_type() {
            Some(DiskDevice::CdRom) => ("drive-optical-symbolic", gettext("CD/DVD")),
            Some(DiskDevice::Floppy) => ("media-floppy-symbolic", gettext("Floppy")),
            _ => ("drive-harddisk-symbolic", gettext("Hard Disk")),
        };
        let source = match disk.source() {
            Some(source) => source_name(&source),
            None => gettext("Empty"),
        };
        let format = disk.format().filter(|_| !disk.is_removable());
        add(
            icon,
            title,
            vec![
                Some(source),
                disk.bus().map(|bus| bus_name(&bus)),
                format.map(|format| format.to_string()),
            ],
        );
    }
    for interface in domain.interfaces() {
        let unplugged = (!interface.link_up()).then(|| gettext("unplugged"));
        add(
            "network-wired-symbolic",
            gettext("Network"),
            vec![
                Some(network_name(&interface)),
                interface.model().map(|model| model.to_string()),
                unplugged,
            ],
        );
    }
    let screens: Vec<_> = domain
        .graphics()
        .filter_map(|graphics| graphics.kind())
        .map(|kind| graphics_name(&kind))
        .collect();
    let video = domain
        .videos()
        .filter_map(|video| video.model())
        .find(|model| *model != VideoModel::None);
    if !screens.is_empty() || video.is_some() {
        add(
            "video-display-symbolic",
            gettext("Display"),
            vec![
                (!screens.is_empty()).then(|| screens.join(", ")),
                video.map(|model| model.to_string()),
            ],
        );
    }
    for tpm in domain.tpms() {
        let (version, backend) = match tpm.backend() {
            TpmBackend::Emulator(version) => (version, gettext("emulated")),
            TpmBackend::Passthrough(device) => (None, device),
            TpmBackend::External(_) => (None, gettext("external")),
            TpmBackend::Other(kind) => (None, kind),
        };
        add(
            "security-high-symbolic",
            "TPM".into(),
            vec![
                version.map(|version| version.to_string()),
                Some(backend),
                tpm.model().map(|model| model.to_string()),
            ],
        );
    }
    for folder in domain.filesystems() {
        let driver = match folder.driver() {
            FilesystemDriver::Path => "9p".into(),
            driver => driver.to_string(),
        };
        add(
            "folder-publicshare-symbolic",
            gettext("Shared Folder"),
            vec![folder.source().map(str::to_owned), Some(driver)],
        );
    }
    for device in domain.host_devices() {
        let (icon, title, name) = host_device(&device);
        add(icon, title, vec![Some(name)]);
    }
    rows
}

fn processor(domain: &DomainDef) -> HardwareRow {
    let (vcpus, max) = (domain.vcpus(), domain.max_vcpus());
    let max = (max > vcpus).then(|| gettext("up to {n}").replace("{n}", &max.to_string()));
    let model = match domain.cpu() {
        CpuModel::Default => None,
        CpuModel::HostPassthrough => Some("host-passthrough".into()),
        CpuModel::HostModel => Some("host-model".into()),
        CpuModel::Maximum => Some("maximum".into()),
        CpuModel::Custom(name) => Some(name),
    };
    HardwareRow {
        icon: "vc-cpu-symbolic",
        title: gettext("Processor"),
        summary: join(vec![Some(format::vcpus(vcpus)), max, model]),
    }
}

fn join(parts: Vec<Option<String>>) -> String {
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    parts.join(" · ")
}

/// The file name is enough to tell disks apart.
fn source_name(source: &DiskSource) -> String {
    match source {
        DiskSource::File(path) => path.rsplit('/').next().unwrap_or(path).into(),
        DiskSource::Block(device) => device.clone(),
        DiskSource::Volume { pool, volume } => format!("{pool}/{volume}"),
        DiskSource::Other(kind) => kind.clone(),
    }
}

fn bus_name(bus: &DiskBus) -> String {
    match bus {
        DiskBus::Virtio => "VirtIO".into(),
        DiskBus::Fdc => "FDC".into(),
        DiskBus::Nvme => "NVMe".into(),
        other => other.as_str().to_uppercase(),
    }
}

fn network_name(interface: &Interface<&Element>) -> String {
    match interface.source() {
        NicSource::Network(name) => gettext("Virtual network “{name}”").replace("{name}", &name),
        NicSource::Bridge(name) => gettext("Bridge {name}").replace("{name}", &name),
        NicSource::User(_) => gettext("User mode"),
        NicSource::Other(kind) => kind,
    }
}

fn graphics_name(kind: &GraphicsType) -> String {
    match kind {
        GraphicsType::DBus => "D-Bus".into(),
        GraphicsType::EglHeadless => "EGL".into(),
        other => other.as_str().to_uppercase(),
    }
}

fn host_device(device: &HostDevice<&Element>) -> (&'static str, String, String) {
    match device.usb() {
        Some(UsbDevice::Id { vendor, product }) => (
            "media-removable-symbolic",
            gettext("USB Device"),
            format!("{vendor:04x}:{product:04x}"),
        ),
        Some(UsbDevice::Address { bus, device }) => (
            "media-removable-symbolic",
            gettext("USB Device"),
            gettext("Bus {bus}, device {device}")
                .replace("{bus}", &bus.to_string())
                .replace("{device}", &device.to_string()),
        ),
        None => (
            "audio-card-symbolic",
            gettext("Host Device"),
            device.kind().unwrap_or_default().to_uppercase(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r"<domain type='kvm'>
  <name>web</name>
  <memory unit='GiB'>12</memory>
  <currentMemory unit='GiB'>8</currentMemory>
  <vcpu current='2'>4</vcpu>
  <os firmware='efi'><type>hvm</type></os>
  <cpu mode='host-passthrough'/>
  <devices>
    <disk type='file' device='disk'>
      <driver name='qemu' type='qcow2'/>
      <source file='/images/web.qcow2'/>
      <target dev='vda' bus='virtio'/>
    </disk>
    <disk type='file' device='cdrom'>
      <driver name='qemu' type='raw'/>
      <target dev='sda' bus='sata'/>
    </disk>
    <interface type='network'>
      <source network='default'/>
      <model type='virtio'/>
      <link state='down'/>
    </interface>
    <graphics type='spice'/>
    <video><model type='virtio'/></video>
    <tpm model='tpm-crb'><backend type='emulator' version='2.0'/></tpm>
    <filesystem type='mount'>
      <driver type='virtiofs'/>
      <source dir='/srv/share'/>
      <target dir='share'/>
    </filesystem>
    <hostdev mode='subsystem' type='usb'>
      <source><vendor id='0x046d'/><product id='0xc52b'/></source>
    </hostdev>
  </devices>
</domain>";

    #[test]
    fn every_device_gets_a_line() {
        let rows = hardware(&DomainDef::parse(XML).unwrap());
        let lines: Vec<_> = rows
            .iter()
            .map(|row| (row.title.as_str(), row.summary.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                ("Processor", "2 vCPUs · up to 4 · host-passthrough"),
                ("Memory", "8 GiB · up to 12 GiB"),
                ("Hard Disk", "web.qcow2 · VirtIO · qcow2"),
                ("CD/DVD", "Empty · SATA"),
                ("Network", "Virtual network “default” · virtio · unplugged"),
                ("Display", "SPICE · virtio"),
                ("TPM", "2.0 · emulated · tpm-crb"),
                ("Shared Folder", "/srv/share · virtiofs"),
                ("USB Device", "046d:c52b"),
            ]
        );
    }

    #[test]
    fn a_minimal_vm_has_a_processor() {
        let rows = hardware(&DomainDef::parse("<domain/>").unwrap());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].summary, "1 vCPU");
    }
}
