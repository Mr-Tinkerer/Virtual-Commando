// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The parts of the UI that depend on the provider (doc 04, section 3.6).

mod libvirt;

use gtk::prelude::*;
use virtual_commando_core::{ProviderId, ProviderRegistry, VmSummary};

pub use libvirt::setup;

use crate::errors;
use crate::library::VcVm;

/// A line in the hardware list of a VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareRow {
    pub icon: &'static str,
    pub title: String,
    pub summary: String,
    /// What `ProviderUi::edit_settings` opens for it.
    pub page: String,
}

pub trait ProviderUi {
    /// Every device worth a line, in the order to show them.
    fn hardware(&self, vm: &VmSummary) -> Vec<HardwareRow>;

    /// Such as "UEFI · Secure Boot".
    fn firmware(&self, vm: &VmSummary) -> Option<String>;

    /// Opens a dialog with all settings of the VM, at the `page` of a
    /// `HardwareRow`.
    fn edit_settings(&self, parent: &gtk::Widget, vm: &VcVm, page: Option<&str>);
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
