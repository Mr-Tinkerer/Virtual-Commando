// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The devices below the console, and what a click there does with them.

use std::sync::Arc;

use gettextrs::gettext;
use virtual_commando_core::{Connection, ErrorKind, VcError, VmId};
use virtual_commando_libvirt::LibvirtConnection;
use virtual_commando_xml::{
    DeviceRef, Disk, DiskDevice, DomainDef, Element, HostDevice, HostUsbDevice, Interface,
    UsbDevice,
};

use super::devices;
use super::editor::{Page, usb_label};
use crate::library::VcVm;
use crate::providers::{DeviceKind, QuickAction, StatusDevice, UsbChoice};

/// Everything that a user may want to look at or unplug while the VM runs.
pub fn devices(domain: &DomainDef) -> Vec<StatusDevice> {
    domain
        .device_refs()
        .filter_map(|(place, device)| status_of(&place, device))
        .collect()
}

fn status_of(place: &DeviceRef, device: &Element) -> Option<StatusDevice> {
    let (kind, id) = identify(device)?;
    let description = devices::describe(device)?;
    let (is_on, action) = match kind {
        DeviceKind::Disk => (true, None),
        DeviceKind::Removable => {
            let has_medium = Disk(device).source().is_some();
            (has_medium, has_medium.then_some(QuickAction::Eject))
        }
        DeviceKind::Network if Interface(device).link_up() => (true, Some(QuickAction::Unplug)),
        DeviceKind::Network => (false, Some(QuickAction::PlugIn)),
        DeviceKind::Usb => (true, Some(QuickAction::Remove)),
        DeviceKind::Sound => (true, None),
    };
    Some(StatusDevice {
        kind,
        activity: matches!(
            kind,
            DeviceKind::Disk | DeviceKind::Removable | DeviceKind::Network
        )
        .then(|| id.clone()),
        id,
        title: description.title,
        summary: description.summary,
        is_on,
        page: Page::device_key(place),
        action,
    })
}

/// The name that stays the same when the definition changes. For drives and
/// network cards, `DeviceActivity` has it too.
fn identify(device: &Element) -> Option<(DeviceKind, String)> {
    match device.name() {
        "disk" => {
            let disk = Disk(device);
            let kind = match disk.device_type() {
                Some(DiskDevice::CdRom | DiskDevice::Floppy) => DeviceKind::Removable,
                _ => DeviceKind::Disk,
            };
            Some((kind, disk.target()?.into()))
        }
        "interface" => Some((DeviceKind::Network, Interface(device).mac()?.into())),
        "hostdev" => {
            let usb = HostDevice(device).usb()?;
            Some((DeviceKind::Usb, devices::usb_name(&usb)))
        }
        "sound" => Some((DeviceKind::Sound, String::new())),
        _ => None,
    }
}

pub async fn quick_action(
    vm: VcVm,
    kind: DeviceKind,
    id: String,
    action: QuickAction,
) -> Result<(), VcError> {
    change(&vm, move |definition, running| {
        run_action(definition, running, kind, &id, action)
    })
    .await
}

/// With `running`, `definition` is the stored one, and `running` is what the
/// VM had before.
fn run_action(
    definition: &mut DomainDef,
    running: Option<&DomainDef>,
    kind: DeviceKind,
    id: &str,
    action: QuickAction,
) -> Result<(), VcError> {
    let find = |definition: &DomainDef| {
        let mut devices = definition.device_refs();
        let device = devices.find(|(_, it)| identify(it) == Some((kind, id.to_owned())));
        device.map(|(place, _)| place)
    };
    let place = find(definition).ok_or_else(gone)?;
    if action == QuickAction::Remove {
        definition.remove_device(&place);
        return Ok(());
    }
    let device = definition.device_mut(&place).ok_or_else(gone)?;
    if action == QuickAction::Eject
        && let Some(running) = running
    {
        // Another disc that waits for the next start stays.
        let ejected = find(running).and_then(|place| running.device(&place));
        if ejected.and_then(|it| Disk(it).source()) != Disk(&*device).source() {
            return Ok(());
        }
    }
    match action {
        QuickAction::Eject => Disk(device).set_source(None),
        QuickAction::PlugIn => Interface(device).set_link_up(true),
        QuickAction::Unplug => Interface(device).set_link_up(false),
        QuickAction::Remove => {}
    }
    Ok(())
}

fn gone() -> VcError {
    VcError::new(
        ErrorKind::NotFound,
        gettext("The virtual machine no longer has this device"),
    )
}

/// The USB devices of the host, and which of them the VM has.
pub async fn usb_devices(vm: VcVm) -> Result<Vec<UsbChoice>, VcError> {
    let options = with_libvirt(&vm, LibvirtConnection::host_options)?.await?;
    let used: Vec<_> = vm.with(|vm| {
        let definition = super::definition(vm);
        let devices = definition.into_iter().flat_map(DomainDef::device_refs);
        devices.filter_map(|(_, device)| usb_of(device)).collect()
    });
    Ok(choices(&options.usb_devices, &used))
}

fn usb_of(device: &Element) -> Option<UsbDevice> {
    (device.name() == "hostdev")
        .then(|| HostDevice(device).usb())
        .flatten()
}

fn choices(hosts: &[HostUsbDevice], used: &[UsbDevice]) -> Vec<UsbChoice> {
    let id = |host: &HostUsbDevice| UsbDevice::Id {
        vendor: host.vendor,
        product: host.product,
    };
    let address = |host: &HostUsbDevice| UsbDevice::Address {
        bus: host.bus,
        device: host.device,
    };
    hosts
        .iter()
        .map(|host| {
            let is_only_one = hosts.iter().filter(|other| id(other) == id(host)).count() == 1;
            let current = used
                .iter()
                .find(|usb| **usb == address(host) || (is_only_one && **usb == id(host)));
            // The address only lasts until it is plugged in again, but the
            // rest cannot tell two equal devices apart.
            let device = current.cloned().unwrap_or_else(|| match is_only_one {
                true => id(host),
                false => address(host),
            });
            let mut title = usb_label(host);
            if !is_only_one {
                title = format!("{title} · {}", devices::usb_name(&address(host)));
            }
            UsbChoice {
                title,
                id: devices::usb_name(&device),
                is_connected: current.is_some(),
                data: virtual_commando_core::ProviderData::new(Arc::new(device)),
            }
        })
        .collect()
}

pub async fn set_usb(vm: VcVm, choice: UsbChoice, is_connected: bool) -> Result<(), VcError> {
    let Some(usb) = choice.data.get::<UsbDevice>().cloned() else {
        return Err(VcError::unsupported());
    };
    change(&vm, move |definition, _| {
        let place = definition
            .device_refs()
            .find(|(_, device)| usb_of(device).as_ref() == Some(&usb))
            .map(|(place, _)| place);
        match (place, is_connected) {
            (Some(place), false) => {
                definition.remove_device(&place);
            }
            (None, true) => {
                let mut device = HostDevice::new_usb(&usb);
                // Otherwise the VM would not start without it.
                device.set_startup_policy(Some("optional"));
                definition.add_device(device.0);
            }
            _ => {}
        }
        Ok(())
    })
    .await
}

/// Changes the running VM, and the stored definition as far as it has the
/// same device. The menus show what runs, and both can be different.
async fn change(
    vm: &VcVm,
    change: impl Fn(&mut DomainDef, Option<&DomainDef>) -> Result<(), VcError> + Send + 'static,
) -> Result<(), VcError> {
    with_libvirt(vm, |libvirt, id| libvirt.change_now(id, change))?.await
}

/// The status bar asks for this when a menu opens.
pub fn refresh(vm: &VcVm) {
    if let Err(error) = with_libvirt(vm, LibvirtConnection::refresh) {
        tracing::debug!("Could not read the devices again: {error}");
    }
}

fn with_libvirt<T>(
    vm: &VcVm,
    call: impl FnOnce(&LibvirtConnection, &VmId) -> T,
) -> Result<T, VcError> {
    let provider: Option<Arc<dyn Connection>> =
        vm.connection().and_then(|connection| connection.provider());
    let libvirt = provider.as_ref().and_then(|it| it.as_any().downcast_ref());
    libvirt
        .map(|libvirt| call(libvirt, &vm.id()))
        .ok_or_else(VcError::connection_lost)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r"<domain><devices>
      <disk type='file' device='disk'><source file='/a.qcow2'/><target dev='vda' bus='virtio'/></disk>
      <disk type='file' device='cdrom'><source file='/a.iso'/><target dev='sda' bus='sata'/></disk>
      <disk type='file' device='cdrom'><target dev='sdb' bus='sata'/></disk>
      <interface type='user'><mac address='52:54:00:00:00:01'/></interface>
      <interface type='user'><mac address='52:54:00:00:00:02'/><link state='down'/></interface>
      <hostdev mode='subsystem' type='usb'>
        <source><vendor id='0x046d'/><product id='0xc52b'/></source>
      </hostdev>
      <hostdev mode='subsystem' type='pci'/>
      <sound model='ich9'/>
      <video><model type='virtio'/></video>
    </devices></domain>";

    #[test]
    fn devices_offer_what_makes_sense() {
        let found: Vec<_> = devices(&DomainDef::parse(XML).unwrap())
            .into_iter()
            .map(|device| (device.id, device.is_on, device.action))
            .collect();
        let expected = [
            ("vda", true, None),
            ("sda", true, Some(QuickAction::Eject)),
            ("sdb", false, None),
            ("52:54:00:00:00:01", true, Some(QuickAction::Unplug)),
            ("52:54:00:00:00:02", false, Some(QuickAction::PlugIn)),
            ("046d:c52b", true, Some(QuickAction::Remove)),
            ("", true, None),
        ];
        assert_eq!(
            found,
            expected.map(|(id, is_on, action)| (id.to_owned(), is_on, action))
        );
    }

    #[test]
    fn a_disc_that_waits_for_the_next_start_is_not_ejected() {
        let running = DomainDef::parse(XML).unwrap();
        let disc = |definition: &DomainDef| definition.disks().nth(1).unwrap().source();
        let eject = |stored: &mut DomainDef| {
            let kind = DeviceKind::Removable;
            run_action(stored, Some(&running), kind, "sda", QuickAction::Eject).unwrap();
        };
        let mut same = running.clone();
        eject(&mut same);
        assert_eq!(disc(&same), None);
        let mut other = DomainDef::parse(XML.replace("/a.iso", "/b.iso")).unwrap();
        let before = other.clone();
        eject(&mut other);
        assert_eq!(other, before);
    }

    #[test]
    fn equal_usb_devices_are_told_apart() {
        let host = |device, product| HostUsbDevice {
            bus: 1,
            device,
            vendor: 0x1234,
            product,
            vendor_name: "Maker".into(),
            product_name: "Stick".into(),
        };
        let hosts = [host(2, 1), host(3, 1), host(4, 2)];
        let by_id = |product| UsbDevice::Id {
            vendor: 0x1234,
            product,
        };
        let second = UsbDevice::Address { bus: 1, device: 3 };
        let found = choices(&hosts, &[second, by_id(2)]);
        let connected: Vec<_> = found.iter().map(|choice| choice.is_connected).collect();
        assert_eq!(connected, [false, true, true]);
        let picked: Vec<_> = found
            .iter()
            .map(|choice| choice.data.get::<UsbDevice>().unwrap().clone())
            .collect();
        assert_eq!(picked[0], UsbDevice::Address { bus: 1, device: 2 });
        assert_eq!(picked[2], by_id(2));
        assert_ne!(found[0].title, found[1].title);
        assert_eq!(found[2].title, "Maker Stick (1234:0002)");
    }
}
