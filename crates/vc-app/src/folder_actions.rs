// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the user can do with all VMs of a folder at once. The actions are
//! called `folder.…`, and are only there while the menu of the folder is.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use tracing::Instrument;
use virtual_commando_core::{PowerAction, VcError};

use crate::detached::Place;
use crate::guest_wait::PATIENCE;
use crate::library::VcVm;
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;
use crate::{errors, settings, vm_actions};

/// A folder, and its VMs as the sidebar shows them.
#[derive(Clone, Debug)]
pub struct Folder {
    pub name: String,
    pub vms: Vec<VcVm>,
}

const ACTIONS: [(&str, PowerAction); 5] = [
    ("shut-down", PowerAction::ShutDown),
    ("reboot", PowerAction::Reboot),
    ("save", PowerAction::Save),
    ("force-off", PowerAction::ForceOff),
    ("force-reset", PowerAction::ForceReset),
];

fn step(action: PowerAction, folder: &Folder) -> Step {
    let (name, title) = match action {
        PowerAction::Reboot => ("folder.reboot", N_("Reboot a folder")),
        PowerAction::Save => ("folder.save", N_("Suspend a folder to disk")),
        PowerAction::ForceOff => ("folder.force-off", N_("Force off a folder")),
        PowerAction::ForceReset => ("folder.force-reset", N_("Force reset a folder")),
        _ => ("folder.shut-down", N_("Shut down a folder")),
    };
    Step::new(name, title).target(&folder.name)
}

pub fn menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let graceful = gio::Menu::new();
    graceful.append(Some(&gettext("_Shut Down All")), Some("folder.shut-down"));
    graceful.append(Some(&gettext("_Reboot All")), Some("folder.reboot"));
    graceful.append(Some(&gettext("Suspend All to _Disk")), Some("folder.save"));
    menu.append_section(None, &graceful);
    let forceful = gio::Menu::new();
    forceful.append(Some(&gettext("_Force Off All")), Some("folder.force-off"));
    forceful.append(
        Some(&gettext("Force R_eset All")),
        Some("folder.force-reset"),
    );
    menu.append_section(None, &forceful);
    menu
}

/// Each action is for the VMs that can do it, and grey if none can.
pub fn group(folder: &Folder, view: &VcMainView) -> gio::SimpleActionGroup {
    let group = gio::SimpleActionGroup::new();
    for (name, power) in ACTIONS {
        let action = gio::SimpleAction::new(name, None);
        action.set_enabled(!that_can(folder, power).is_empty());
        action.connect_activate(glib::clone!(
            #[weak]
            view,
            #[strong]
            folder,
            move |_, _| step(power, &folder).run(|| ask_and_power(&view, &folder, power))
        ));
        group.add_action(&action);
    }
    group
}

fn that_can(folder: &Folder, action: PowerAction) -> Vec<VcVm> {
    let vms = folder.vms.iter();
    vms.filter(|vm| vm_actions::can_power(vm, action))
        .cloned()
        .collect()
}

fn ask_and_power(view: &VcMainView, folder: &Folder, action: PowerAction) {
    const SETTING: &str = "ask-force-off";
    let vms = that_can(folder, action);
    let count = vms.len() as u32;
    let (heading, mut body, button, question) = match action {
        PowerAction::ForceOff => (
            ngettext("Force Off {n} VM?", "Force Off {n} VMs?", count),
            gettext(
                "This is like pulling the power plug. Anything that is not saved inside these VMs is lost:",
            ),
            gettext("_Force Off"),
            N_("Question: force off a folder?"),
        ),
        PowerAction::ForceReset => (
            ngettext("Force Reset {n} VM?", "Force Reset {n} VMs?", count),
            gettext(
                "This is like pressing the reset button. Anything that is not saved inside these VMs is lost:",
            ),
            gettext("_Force Reset"),
            N_("Question: force reset a folder?"),
        ),
        _ => return power(view, vms, action),
    };
    if vms.is_empty() || !settings::app().boolean(SETTING) {
        return power(view, vms, action);
    }
    let names: Vec<_> = vms.iter().map(VcVm::display_name).collect();
    body = format!("{body}\n{}", names.join(", "));
    if vms.iter().any(VcVm::is_restarting) {
        body.push_str("\n\n");
        body.push_str(&match action {
            PowerAction::ForceOff => gettext(
                "Those that are restarting for their new settings then start again.",
            ),
            _ => gettext(
                "This also cancels restarts for new settings, which keep waiting until the VM shuts down.",
            ),
        });
    }
    let dont_ask = gtk::CheckButton::builder()
        .label(gettext("Don't _ask again"))
        .use_underline(true)
        .halign(gtk::Align::Center)
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading(heading.replace("{n}", &count.to_string()))
        .body(body)
        .extra_child(&dont_ask)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("go", &button);
    dialog.set_response_appearance("go", adw::ResponseAppearance::Destructive);
    // The answer is only for what the user sees now.
    let vms: Vec<_> = vms.into_iter().map(|vm| (vm.runs(), vm)).collect();
    let answers = glib::clone!(
        #[weak]
        view,
        move |answer: &str| {
            if answer != "go" {
                return;
            }
            if dont_ask.is_active()
                && let Err(error) = settings::app().set_boolean(SETTING, false)
            {
                tracing::warn!(setting = SETTING, "could not save: {error}");
            }
            let same = vms.iter();
            let same = same.filter(|(runs, vm)| vm.runs() == *runs);
            let same = same.map(|(_, vm)| vm.clone()).collect();
            power(&view, same, action);
        }
    );
    let step = Step::new(step(action, folder).name(), question).target(&folder.name);
    steps::on_answer(&dialog, step, answers);
    dialog.present(Some(view));
}

/// Asks the host for all of them at once, and tells about them together.
fn power(view: &VcMainView, vms: Vec<VcVm>, action: PowerAction) {
    let requests: Vec<_> = vms
        .into_iter()
        // It may have turned off by itself meanwhile.
        .filter(|vm| vm_actions::can_power(vm, action))
        .map(|vm| {
            let part = steps::part("power");
            let request = part.in_scope(|| vm_actions::request(&vm, action));
            (vm, glib::spawn_future_local(request.instrument(part)))
        })
        .collect();
    let place = Place::new(view);
    steps::spawn(async move {
        let mut asked = Vec::new();
        let mut failed: Vec<(VcVm, VcError)> = Vec::new();
        for (vm, request) in requests {
            match request.await {
                Ok(Ok(wait)) => asked.push((vm, wait)),
                Ok(Err(Some(error))) => failed.push((vm, error)),
                _ => {}
            }
        }
        let count = asked.len() as u32;
        let text = match action {
            PowerAction::ShutDown => ngettext(
                "Asked {n} VM to shut down",
                "Asked {n} VMs to shut down",
                count,
            ),
            PowerAction::Reboot => {
                ngettext("Asked {n} VM to restart", "Asked {n} VMs to restart", count)
            }
            // The sidebar shows it.
            _ => String::new(),
        };
        if let Some((vm, _)) = asked.first()
            && !text.is_empty()
            && let Some(view) = place.view(vm)
        {
            view.show_toast(&text.replace("{n}", &count.to_string()));
        }
        for (vm, wait) in asked {
            if let Some(wait) = wait {
                vm_actions::watch_guest(place.clone(), &vm, action, wait, PATIENCE);
            }
        }
        show_errors(&place, action, failed);
    });
}

/// One dialog for all that failed for the same reason, such as a lost
/// connection.
fn show_errors(place: &Place, action: PowerAction, mut failed: Vec<(VcVm, VcError)>) {
    while let Some((vm, error)) = failed.first().cloned() {
        let (same, others): (Vec<_>, Vec<_>) = failed
            .into_iter()
            .partition(|(_, other)| other.summary() == error.summary());
        failed = others;
        let Some(view) = place.view(&vm) else {
            return;
        };
        let names: Vec<_> = same.iter().map(|(vm, _)| vm.display_name()).collect();
        let heading = vm_actions::failed_text(action).replace("{vm}", &names.join("”, “"));
        if same.len() == 1 {
            errors::show_for_vm(&view, &vm, &heading, &error);
        } else {
            errors::show_with_heading(&view, &heading, &error);
        }
    }
}
