// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the app shows about libvirt's domains.

mod devices;
mod editor;
mod new_vm;
mod objects;
mod review;
mod status;

use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use virtual_commando_core::{BoxFuture, VcError, VmSummary};
pub use virtual_commando_libvirt::setup;
use virtual_commando_libvirt::{DomainState, LibvirtConnection, PoolOption};
use virtual_commando_xml::{DomainDef, VideoModel};

use self::devices::Description;
use super::{HardwareRow, ObjectPage, ProviderUi, QuickAction, StatusDevice, UsbChoice, Work};
use crate::library::{Library, VcConnection, VcVm};
use crate::main_view::VcMainView;

pub struct LibvirtUi;

impl ProviderUi for LibvirtUi {
    fn hardware(&self, vm: &VmSummary) -> Vec<HardwareRow> {
        definition(vm).map(hardware).unwrap_or_default()
    }

    fn firmware(&self, vm: &VmSummary) -> Option<String> {
        definition(vm)?.firmware().map(devices::firmware_name)
    }

    fn has_outside_changes(&self, vm: &VmSummary) -> bool {
        editor::has_outside_changes(vm)
    }

    fn edit_settings(&self, parent: &gtk::Widget, vm: &VcVm, page: Option<&str>) {
        editor::open(parent, vm, page);
    }

    fn status_devices(&self, vm: &VmSummary) -> Vec<StatusDevice> {
        definition(vm).map(status::devices).unwrap_or_default()
    }

    fn refresh_devices(&self, vm: &VcVm) {
        status::refresh(vm);
    }

    fn quick_action(&self, vm: &VcVm, device: &StatusDevice, action: QuickAction) -> Work<()> {
        let (kind, id) = (device.kind, device.id.clone());
        Box::pin(status::quick_action(vm.clone(), kind, id, action))
    }

    fn usb_devices(&self, vm: &VcVm) -> Work<Vec<UsbChoice>> {
        Box::pin(status::usb_devices(vm.clone()))
    }

    fn set_usb(&self, vm: &VcVm, choice: &UsbChoice, is_connected: bool) -> Work<()> {
        Box::pin(status::set_usb(vm.clone(), choice.clone(), is_connected))
    }

    fn storage_page(&self, connection: &VcConnection, library: &Rc<Library>) -> ObjectPage {
        let page = objects::VcStoragePage::new(connection, library);
        ObjectPage {
            start: Some(page.start_widget()),
            end: Some(page.end_widget()),
            add: Rc::new(glib::clone!(
                #[weak]
                page,
                move || page.add()
            )),
            content: page.upcast(),
        }
    }

    fn new_vm(&self, view: &VcMainView, connection: &VcConnection) {
        new_vm::open(view, connection);
    }

    fn pool_names(&self, connection: &VcConnection) -> Work<Vec<String>> {
        let pools = call(connection, LibvirtConnection::pools);
        Box::pin(async move {
            let pools = pools.await?;
            let pools = pools.into_iter().filter(PoolOption::has_files);
            Ok(pools.map(|pool| pool.name).collect())
        })
    }

    fn networks_page(&self, connection: &VcConnection) -> ObjectPage {
        let page = objects::VcNetworksPage::new(connection);
        ObjectPage {
            start: None,
            end: None,
            add: Rc::new(glib::clone!(
                #[weak]
                page,
                move || page.add()
            )),
            content: page.upcast(),
        }
    }
}

/// Asks libvirt for something. It starts at once.
fn call<T: Send + 'static>(
    connection: &VcConnection,
    call: impl FnOnce(&LibvirtConnection) -> BoxFuture<'static, Result<T, VcError>>,
) -> BoxFuture<'static, Result<T, VcError>> {
    let provider = connection.provider();
    let libvirt = provider
        .as_ref()
        .and_then(|provider| provider.as_any().downcast_ref::<LibvirtConnection>());
    match libvirt {
        Some(libvirt) => call(libvirt),
        None => Box::pin(std::future::ready(Err(VcError::connection_lost()))),
    }
}

fn definition(vm: &VmSummary) -> Option<&DomainDef> {
    vm.data.get::<DomainState>()?.definition()
}

fn hardware(domain: &DomainDef) -> Vec<HardwareRow> {
    let row = |page: &str, description: Description| HardwareRow {
        icon: description.icon,
        title: description.title,
        summary: description.summary,
        page: page.into(),
    };
    let mut rows = vec![row("cpu", devices::processor(domain))];
    rows.extend(devices::memory(domain).map(|memory| row("memory", memory)));
    let mut others = Vec::new();
    for (place, device) in domain
        .device_refs()
        .filter(|(_, device)| devices::is_important(device))
    {
        let drives = matches!(device.name(), "disk" | "interface");
        let list = if drives { &mut rows } else { &mut others };
        let page = editor::Page::device_key(&place);
        list.extend(devices::describe(device).map(|description| row(&page, description)));
    }
    let screen = domain.graphics().next().map_or("video 0", |_| "graphics 0");
    rows.extend(display(domain).map(|display| row(screen, display)));
    rows.extend(others);
    rows
}

/// The screens and the graphics card in one line.
fn display(domain: &DomainDef) -> Option<Description> {
    let screens: Vec<_> = domain
        .graphics()
        .filter_map(|graphics| graphics.kind())
        .map(|kind| devices::graphics_name(&kind))
        .collect();
    let video = domain
        .videos()
        .filter_map(|video| video.model())
        .find(|model| *model != VideoModel::None);
    if screens.is_empty() && video.is_none() {
        return None;
    }
    Some(Description {
        icon: "video-display-symbolic",
        title: gettextrs::gettext("Display"),
        summary: devices::join(vec![
            Some(screens.join(", ")),
            video.map(|model| devices::video_name(&model)),
        ]),
    })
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
                ("Network", "default · virtio · unplugged"),
                ("Display", "SPICE · VirtIO"),
                ("TPM", "2.0 · emulated · tpm-crb"),
                ("Shared Folder", "/srv/share · virtiofs"),
                ("USB Device", "046d:c52b"),
            ]
        );
        let pages: Vec<_> = rows.iter().map(|row| row.page.as_str()).collect();
        assert_eq!(
            pages,
            [
                "cpu",
                "memory",
                "disk 0",
                "disk 1",
                "interface 0",
                "graphics 0",
                "tpm 0",
                "filesystem 0",
                "hostdev 0",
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
