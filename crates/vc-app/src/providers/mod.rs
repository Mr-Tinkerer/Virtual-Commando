// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The parts of the UI that depend on the provider (doc 04, section 3.6).

mod libvirt;

use std::pin::Pin;
use std::rc::Rc;

use gtk::prelude::*;
use virtual_commando_core::{ProviderData, ProviderId, ProviderRegistry, VcError, VmSummary};

pub use libvirt::setup;

use crate::errors;
use crate::library::{Library, VcConnection, VcVm};
use crate::main_view::VcMainView;

/// A line in the hardware list of a VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareRow {
    pub icon: &'static str,
    pub title: String,
    pub summary: String,
    /// What `ProviderUi::edit_settings` opens for it.
    pub page: String,
}

/// The icons in the status bar of the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Disk,
    /// CD, DVD and floppy drives.
    Removable,
    Network,
    Usb,
    Sound,
}

/// What one click does with a device of a running VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickAction {
    Eject,
    /// The cable of a network card.
    PlugIn,
    Unplug,
    /// Gives a USB device back to the host.
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusDevice {
    pub kind: DeviceKind,
    /// For `ProviderUi::quick_action`.
    pub id: String,
    pub title: String,
    pub summary: String,
    /// Not an empty drive or a card without a cable.
    pub is_on: bool,
    /// Its name in `DeviceActivity` if the provider can measure it.
    pub activity: Option<String>,
    /// What `ProviderUi::edit_settings` opens for it.
    pub page: String,
    pub action: Option<QuickAction>,
}

/// A USB device that is plugged into the host.
#[derive(Clone, Debug)]
pub struct UsbChoice {
    pub title: String,
    /// Short, for the log.
    pub id: String,
    /// Whether the VM has it.
    pub is_connected: bool,
    /// Only for the provider.
    pub data: ProviderData,
}

/// A page for something that a host has besides its VMs.
#[derive(Clone)]
pub struct ObjectPage {
    pub content: gtk::Widget,
    /// For the start of the header bar.
    pub start: Option<gtk::Widget>,
    /// For the end of the header bar.
    pub end: Option<gtk::Widget>,
    /// Opens the dialog that adds another one.
    pub add: Rc<dyn Fn()>,
}

/// Work for the thread of the UI. It starts when it is first polled.
pub type Work<T> = Pin<Box<dyn Future<Output = Result<T, VcError>>>>;

pub trait ProviderUi {
    /// Every device worth a line, in the order to show them.
    fn hardware(&self, vm: &VmSummary) -> Vec<HardwareRow>;

    /// Such as "UEFI · Secure Boot".
    fn firmware(&self, vm: &VmSummary) -> Option<String>;

    /// Whether another program changed something that the user has not looked
    /// at yet. Afterwards, the VM emits `outside-seen`.
    fn has_outside_changes(&self, vm: &VmSummary) -> bool;

    /// Opens a dialog with all settings of the VM, at the `page` of a
    /// `HardwareRow`.
    fn edit_settings(&self, parent: &gtk::Widget, vm: &VcVm, page: Option<&str>);

    /// The devices of a running VM that the status bar of its console shows.
    fn status_devices(&self, vm: &VmSummary) -> Vec<StatusDevice>;

    /// Reads them again, because nothing may have told about a change.
    fn refresh_devices(&self, vm: &VcVm);

    /// If it does not work, the VM stays as it was.
    fn quick_action(&self, vm: &VcVm, device: &StatusDevice, action: QuickAction) -> Work<()>;

    fn usb_devices(&self, vm: &VcVm) -> Work<Vec<UsbChoice>>;

    /// Gives a device of `usb_devices` to a running VM, or back to the host.
    fn set_usb(&self, vm: &VcVm, choice: &UsbChoice, is_connected: bool) -> Work<()>;

    /// Opens the wizard for new VMs, for a host with `Capabilities::create`.
    fn new_vm(&self, view: &VcMainView, connection: &VcConnection);

    /// Those of the storage pools that can have the disks of new VMs.
    fn pool_names(&self, connection: &VcConnection) -> Work<Vec<String>>;

    /// The virtual networks of a host.
    fn networks_page(&self, connection: &VcConnection) -> ObjectPage;

    /// The storage pools of a host. Its jobs go into the library.
    fn storage_page(&self, connection: &VcConnection, library: &Rc<Library>) -> ObjectPage;
}

pub fn register(registry: &mut ProviderRegistry) {
    registry.register(std::sync::Arc::new(
        virtual_commando_libvirt::LibvirtProvider,
    ));
}

/// `None` for the fake provider of the tests.
pub fn ui(provider: ProviderId) -> Option<&'static dyn ProviderUi> {
    match provider {
        virtual_commando_libvirt::PROVIDER_ID => Some(&libvirt::LibvirtUi),
        _ => None,
    }
}

/// Runs the fix that an error offered, and tells how it went. Returns whether
/// it worked.
pub async fn run_fix(parent: &gtk::Widget, id: &'static str) -> bool {
    let result = match setup::find_fix(id).await {
        Ok(Some(fix)) => fix.run().await.map(|()| fix.afterwards),
        // Someone else solved it in the meantime, or it needs more than a
        // command. The first-run page knows.
        Ok(None) => {
            let _ = parent.activate_action("win.check-computer", None);
            return false;
        }
        Err(error) => Err(error),
    };
    match result {
        Ok(afterwards) => {
            if let Some(text) = afterwards {
                let _ = parent.activate_action("win.toast", Some(&text.to_variant()));
            }
            true
        }
        Err(error) => {
            errors::show(parent, &error);
            false
        }
    }
}
