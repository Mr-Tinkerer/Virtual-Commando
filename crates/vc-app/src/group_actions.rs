// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the user can do with several VMs at once: those of a folder, or those
//! that are selected in the sidebar. The actions are called `group.…`, and are
//! only there while the menu is.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use tracing::Instrument;
use virtual_commando_core::{PowerAction, VcError};

use crate::detached::Place;
use crate::guest_wait::PATIENCE;
use crate::library::{VcConnection, VcVm};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;
use crate::{errors, folders, settings, vm_actions};

#[derive(Clone, Debug)]
pub struct VmGroup {
    /// `None` for selected VMs.
    pub folder: Option<(VcConnection, String)>,
    /// Those of a folder are the ones that the sidebar shows in it.
    pub vms: Vec<VcVm>,
}

/// `Start` stands for whatever gets a VM going, as in `vm_actions::run_action`.
const POWER: [(&str, PowerAction); 6] = [
    ("start", PowerAction::Start),
    ("shut-down", PowerAction::ShutDown),
    ("reboot", PowerAction::Reboot),
    ("save", PowerAction::Save),
    ("force-off", PowerAction::ForceOff),
    ("force-reset", PowerAction::ForceReset),
];

fn step(action: PowerAction, group: &VmGroup) -> Step {
    let (name, title) = match action {
        PowerAction::ShutDown => ("vms.shut-down", N_("Shut down several VMs")),
        PowerAction::Reboot => ("vms.reboot", N_("Reboot several VMs")),
        PowerAction::Save => ("vms.save", N_("Suspend several VMs to disk")),
        PowerAction::ForceOff => ("vms.force-off", N_("Force off several VMs")),
        PowerAction::ForceReset => ("vms.force-reset", N_("Force reset several VMs")),
        _ => ("vms.start", N_("Start several VMs")),
    };
    about(Step::new(name, title), group)
}

fn about(step: Step, group: &VmGroup) -> Step {
    match &group.folder {
        Some((_, folder)) => step.target(folder),
        None => step,
    }
}

pub fn menu(group: &VmGroup) -> gio::Menu {
    let power = gio::Menu::new();
    let graceful = gio::Menu::new();
    graceful.append(Some(&gettext("S_tart All")), Some("group.start"));
    graceful.append(Some(&gettext("_Shut Down All")), Some("group.shut-down"));
    graceful.append(Some(&gettext("_Reboot All")), Some("group.reboot"));
    graceful.append(Some(&gettext("Suspend All to _Disk")), Some("group.save"));
    power.append_section(None, &graceful);
    let forceful = gio::Menu::new();
    forceful.append(Some(&gettext("_Force Off All")), Some("group.force-off"));
    forceful.append(
        Some(&gettext("Force R_eset All")),
        Some("group.force-reset"),
    );
    power.append_section(None, &forceful);

    let menu = gio::Menu::new();
    let all = gio::Menu::new();
    all.append_submenu(Some(&gettext("_Power")), &power);
    let folder = gio::Menu::new();
    let title = if group.folder.is_some() {
        folder.append(Some(&gettext("Re_name…")), Some("group.rename"));
        folder.append(Some(&gettext("_Ungroup")), Some("group.ungroup"));
        None
    } else {
        folder.append(
            Some(&gettext("_Group in New Folder…")),
            Some("group.move-to-new-folder"),
        );
        folder.append_submenu(
            Some(&gettext("_Move to Folder")),
            &folders::list(&group.vms, "group"),
        );
        let count = group.vms.len();
        let title = ngettext("{n} VM", "{n} VMs", count as u32);
        Some(title.replace("{n}", &count.to_string()))
    };
    menu.append_section(title.as_deref(), &all);
    menu.append_section(None, &folder);
    menu
}

type React = Box<dyn Fn(&VcMainView, &VmGroup)>;

/// Each power action is for the VMs that can do it, and grey if none can.
pub fn actions(group: &VmGroup, view: &VcMainView) -> gio::SimpleActionGroup {
    let actions = gio::SimpleActionGroup::new();
    let add = |name: &str, enabled: bool, react: React| {
        let action = gio::SimpleAction::new(name, None);
        action.set_enabled(enabled);
        action.connect_activate(glib::clone!(
            #[weak]
            view,
            #[strong]
            group,
            move |_, _| react(&view, &group)
        ));
        actions.add_action(&action);
    };
    for (name, power) in POWER {
        let react = move |view: &VcMainView, group: &VmGroup| {
            step(power, group).run(|| ask_and_power(view, group, power));
        };
        add(name, !that_can(group, power).is_empty(), Box::new(react));
    }
    if let Some((connection, folder)) = &group.folder {
        // The search can hide some of its VMs, which move too.
        let is_ready = folders::vms_in(connection, folder)
            .iter()
            .all(vm_actions::is_ready);
        let (host, name) = (connection.clone(), folder.clone());
        let rename = move |view: &VcMainView, group: &VmGroup| {
            let step = Step::new("folder.ask-name", N_("Ask for the name of a folder"));
            about(step, group).run(|| folders::ask_for_name(view, &host, &name));
        };
        add("rename", is_ready, Box::new(rename));
        let (host, name) = (connection.clone(), folder.clone());
        let ungroup = move |view: &VcMainView, group: &VmGroup| {
            let step = Step::new("folder.ungroup", N_("Take all VMs out of a folder"));
            about(step, group).run(|| folders::move_to(view, &folders::vms_in(&host, &name), ""));
        };
        add("ungroup", is_ready, Box::new(ungroup));
    } else {
        let is_ready = group.vms.iter().all(vm_actions::is_ready);
        let ask = |view: &VcMainView, group: &VmGroup| {
            let step = Step::new("vms.move-to-new-folder", N_("Ask for a new folder"));
            step.run(|| folders::ask_for_new(view, &group.vms));
        };
        add("move-to-new-folder", is_ready, Box::new(ask));
        let choose = folders::action(&group.vms, view);
        choose.set_enabled(is_ready);
        actions.add_action(&choose);
    }
    actions
}

/// What `action` is for this VM, if it can do that.
fn fitting(vm: &VcVm, action: PowerAction) -> Option<PowerAction> {
    let action = match action {
        PowerAction::Start => vm_actions::run_action(vm)?,
        action => action,
    };
    vm_actions::can_power(vm, action).then_some(action)
}

fn that_can(group: &VmGroup, action: PowerAction) -> Vec<VcVm> {
    let vms = group.vms.iter();
    vms.filter(|vm| fitting(vm, action).is_some())
        .cloned()
        .collect()
}

fn ask_and_power(view: &VcMainView, group: &VmGroup, action: PowerAction) {
    const SETTING: &str = "ask-force-off";
    let vms = that_can(group, action);
    let count = vms.len() as u32;
    let (heading, mut body, button, question) = match action {
        PowerAction::ForceOff => (
            ngettext("Force Off {n} VM?", "Force Off {n} VMs?", count),
            gettext(
                "This is like pulling the power plug. Anything that is not saved inside these VMs is lost:",
            ),
            gettext("_Force Off"),
            N_("Question: force off several VMs?"),
        ),
        PowerAction::ForceReset => (
            ngettext("Force Reset {n} VM?", "Force Reset {n} VMs?", count),
            gettext(
                "This is like pressing the reset button. Anything that is not saved inside these VMs is lost:",
            ),
            gettext("_Force Reset"),
            N_("Question: force reset several VMs?"),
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
    let step = about(Step::new(step(action, group).name(), question), group);
    steps::on_answer(&dialog, step, answers);
    dialog.present(Some(view));
}

/// Asks the host for all of them at once, and tells about them together.
fn power(view: &VcMainView, vms: Vec<VcVm>, action: PowerAction) {
    let requests: Vec<_> = vms
        .into_iter()
        // It may have turned off by itself meanwhile.
        .filter_map(|vm| {
            let action = fitting(&vm, action)?;
            let part = steps::part("power");
            let request = part.in_scope(|| vm_actions::request(&vm, action));
            Some((vm, glib::spawn_future_local(request.instrument(part))))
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
        show_errors(&place, &vm_actions::failed_text(action), failed);
    });
}

/// One dialog for all that failed for the same reason, such as a lost
/// connection. `heading` has a "{vm}" for the names.
pub fn show_errors(place: &Place, heading: &str, mut failed: Vec<(VcVm, VcError)>) {
    while let Some((vm, error)) = failed.first().cloned() {
        let (same, others): (Vec<_>, Vec<_>) = failed
            .into_iter()
            .partition(|(_, other)| other.summary() == error.summary());
        failed = others;
        let Some(view) = place.view(&vm) else {
            return;
        };
        let names: Vec<_> = same.iter().map(|(vm, _)| vm.display_name()).collect();
        let heading = heading.replace("{vm}", &names.join("”, “"));
        if same.len() == 1 {
            errors::show_for_vm(&view, &vm, &heading, &error);
        } else {
            errors::show_with_heading(&view, &heading, &error);
        }
    }
}
