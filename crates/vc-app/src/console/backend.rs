// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Which console shows a VM: the one for SPICE, or the faster one for
//! libmks (Beta), which only works for VMs on this computer (doc 04,
//! section 7.2).

use virtual_commando_console::{ConsoleView, SpiceConsole};
use virtual_commando_core::{Connection, ConsoleKind, PowerAction};

use gtk::prelude::*;

use crate::library::VcVm;
use crate::settings;

/// The setting for the default of all local VMs.
pub const SETTING: &str = "console-backend";

/// Distros without the libraries for libmks (Beta) build the app without it.
pub fn is_built_in() -> bool {
    cfg!(feature = "libmks")
}

/// What VMs use that have no choice of their own.
pub fn app_default() -> ConsoleKind {
    if is_built_in() && settings::app().string(SETTING) == "libmks" {
        ConsoleKind::DBus
    } else {
        ConsoleKind::Spice
    }
}

fn is_local(vm: &VcVm) -> bool {
    vm.connection()
        .is_some_and(|connection| connection.is_local())
}

/// What the user wants to see it with. It may not have such a display yet.
fn wanted(vm: &VcVm) -> ConsoleKind {
    if !is_built_in() || !is_local(vm) {
        return ConsoleKind::Spice;
    }
    vm.with(|vm| vm.console).unwrap_or_else(app_default)
}

/// The display that the app shows right now. `None` if it can show none.
pub fn choose(vm: &VcVm) -> Option<ConsoleKind> {
    let has = |kind| vm.with(|vm| vm.displays.contains(&kind));
    let wanted = wanted(vm);
    if has(wanted) {
        return Some(wanted);
    }
    // The other one is better than nothing.
    if has(ConsoleKind::Spice) {
        return Some(ConsoleKind::Spice);
    }
    let is_possible = is_built_in() && is_local(vm) && has(ConsoleKind::DBus);
    is_possible.then_some(ConsoleKind::DBus)
}

pub fn create(kind: ConsoleKind) -> ConsoleView {
    match kind {
        #[cfg(feature = "libmks")]
        ConsoleKind::DBus => virtual_commando_console::MksConsole::default().upcast(),
        _ => SpiceConsole::default().upcast(),
    }
}

/// Before a VM starts, it gets the display for libmks (Beta) if the user wants
/// that one and it has none yet. If that fails, it starts with what it has.
pub fn prepare(
    vm: &VcVm,
    provider: &dyn Connection,
    action: PowerAction,
) -> Option<impl Future<Output = ()> + use<>> {
    let starts = matches!(
        action,
        PowerAction::Start | PowerAction::StartPaused | PowerAction::StartWithNewNvram
    );
    let is_off = vm.with(|vm| {
        // A saved state only works with the displays from before.
        !vm.state.is_active() && !vm.has_saved_state && vm.persistent
    });
    let kind = wanted(vm);
    let is_missing = kind == ConsoleKind::DBus && vm.with(|vm| !vm.displays.contains(&kind));
    let is_possible = provider.capabilities().consoles.contains(&kind);
    if !starts || !is_off || !is_missing || !is_possible {
        return None;
    }
    let adding = provider.add_display(&vm.id(), kind);
    Some(async move {
        match adding.await {
            Ok(()) => tracing::info!("added a display for libmks (Beta) before the start"),
            Err(error) => {
                tracing::warn!(
                    "starting without a display for libmks (Beta)\n{}",
                    error.log_text()
                );
            }
        }
    })
}
