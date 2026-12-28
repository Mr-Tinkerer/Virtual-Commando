// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Deletes a VM and those of its files that the user picks (doc 03, section
//! 4.5). It always asks.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;
use virtual_commando_core::{DeletePlan, KeepReason, PowerAction, VmFile, VmFileKind};

use crate::guest_wait::TICK;
use crate::library::{Status, VcVm, watch};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;
use crate::{errors, format, vm_actions};

pub fn ask(view: &VcMainView, vm: &VcVm) {
    if vm.with(|vm| vm.state.is_active()) {
        ask_to_turn_off(view, vm);
    } else {
        ask_what(view, vm);
    }
}

fn new_dialog(heading: &str, vm: &VcVm) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::builder()
        .heading(heading.replace("{vm}", &vm.display_name()))
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    watch(vm, "removed", &dialog, |dialog| {
        dialog.force_close();
    });
    dialog
}

fn ask_to_turn_off(view: &VcMainView, vm: &VcVm) {
    let dialog = new_dialog(&gettext("“{vm}” Is Still On"), vm);
    dialog.set_body(&gettext(
        "Only a VM that is off can be deleted. Forcing it off is like pulling the power plug. After that, you can choose what to delete.",
    ));
    dialog.add_response("force-off", &gettext("_Force Off"));
    dialog.set_response_appearance("force-off", adw::ResponseAppearance::Destructive);
    // The answer is only for the run that the user sees now.
    let runs = vm.runs();
    let step = Step::new("vm.delete", N_("Question: force off before deleting?"));
    steps::on_answer(
        &dialog,
        step.vm(vm),
        glib::clone!(
            #[weak]
            view,
            #[strong]
            vm,
            move |answer| {
                if answer == "force-off" {
                    steps::spawn(turn_off_and_ask(view.clone(), vm.clone(), runs));
                }
            }
        ),
    );
    dialog.present(Some(view));
}

async fn turn_off_and_ask(view: VcMainView, vm: VcVm, runs: u32) {
    let is_on = || vm.with(|vm| vm.state.is_active());
    // It may have turned off by itself meanwhile.
    if is_on() {
        let action = PowerAction::ForceOff;
        if !vm_actions::can_power(&vm, action) {
            return;
        }
        if vm.runs() != runs {
            tracing::info!("the VM may have been started anew, so ask again");
            return ask_to_turn_off(&view, &vm);
        }
        if !vm_actions::power(&view, &vm, action).await {
            return;
        }
    }
    // The host said yes, and its event is on the way.
    for _ in 0..50 {
        if !is_on() {
            return ask_what(&view, &vm);
        }
        glib::timeout_future(Duration::from_millis(100)).await;
    }
}

fn ask_what(view: &VcMainView, vm: &VcVm) {
    let Some(provider) = vm.connection().and_then(|connection| connection.provider()) else {
        return;
    };
    let dialog = new_dialog(&gettext("Delete “{vm}”?"), vm);
    dialog.set_prefer_wide_layout(true);
    dialog.set_extra_child(Some(&adw::Spinner::builder().height_request(32).build()));
    dialog.add_response("delete", &gettext("_Delete VM"));
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_response_enabled("delete", false);
    dialog.present(Some(view));

    steps::spawn(glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        #[weak]
        dialog,
        async move {
            // If a new name waited until the VM is off, a job renames its files
            // now. It started together with the news that the VM is off.
            while vm.busy().is_some() {
                glib::timeout_future(TICK).await;
                if dialog.parent().is_none() {
                    return;
                }
            }
            match provider.delete_plan(&vm.id()).await {
                Ok(plan) => show_plan(&dialog, &view, &vm, &plan),
                Err(error) => {
                    dialog.force_close();
                    let heading = gettext("Could Not Read What Belongs to “{vm}”");
                    let heading = heading.replace("{vm}", &vm.display_name());
                    errors::show_with_heading(&view, &heading, &error);
                }
            }
        }
    ));
}

fn show_plan(dialog: &adw::AlertDialog, view: &VcMainView, vm: &VcVm, plan: &DeletePlan) {
    dialog.set_body(&body(vm, plan));
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let total = gtk::Label::builder()
        .css_classes(["dimmed", "caption"])
        .build();
    let choices: Vec<(VmFile, gtk::CheckButton)> = plan
        .files
        .iter()
        .map(|file| (file.clone(), add_row(&list, file, &plan.files)))
        .collect();
    let choices = Rc::new(choices);

    let update = glib::clone!(
        #[weak]
        dialog,
        #[weak]
        total,
        #[strong]
        choices,
        move || {
            // What an image that stays is based on has to stay too.
            for (file, check) in choices.iter() {
                let is_needed = choices.iter().any(|(other, check)| {
                    other.backing.as_ref() == Some(&file.path) && !check.is_active()
                });
                check.set_sensitive(!is_needed);
                if is_needed {
                    check.set_active(false);
                }
            }
            let files = chosen(&choices);
            let is_disk =
                |file: &&VmFile| matches!(file.kind, VmFileKind::Disk(_) | VmFileKind::Image(_));
            let disks = files.iter().filter(is_disk).count() as u32;
            dialog.set_response_label("delete", &button_label(disks));
            let size: u64 = files.iter().filter_map(|file| file.size).sum();
            let text = gettext("Frees {size}").replace("{size}", &format::bytes(size));
            total.set_label(&text);
            total.set_visible(size > 0);
        }
    );
    update();
    for (_, check) in choices.iter() {
        let update = update.clone();
        check.connect_toggled(move |_| update());
    }

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    if !choices.is_empty() {
        content.append(&list);
    }
    content.append(&total);
    dialog.set_extra_child(Some(&content));
    dialog.set_response_enabled("delete", true);
    let step = Step::new("vm.delete", N_("Question: what to delete?"));
    steps::on_answer(
        dialog,
        step.vm(vm),
        glib::clone!(
            #[weak]
            view,
            #[strong]
            vm,
            move |answer| {
                if answer == "delete" {
                    delete(&view, &vm, chosen(&choices));
                }
            }
        ),
    );
}

fn body(vm: &VcVm, plan: &DeletePlan) -> String {
    let mut body = gettext("This can't be undone.");
    let mut also = |text: String| {
        body.push(' ');
        body.push_str(&text);
    };
    if plan.snapshots > 0 {
        let text = ngettext(
            "Its {n} snapshot goes too.",
            "Its {n} snapshots go too.",
            plan.snapshots,
        );
        also(text.replace("{n}", &plan.snapshots.to_string()));
    }
    if vm.status() == Status::Suspended {
        also(gettext("Its saved state goes too."));
    }
    if !plan.files.is_empty() {
        also(gettext("Files that you don't tick stay where they are."));
    }
    body
}

fn button_label(disks: u32) -> String {
    if disks == 0 {
        return gettext("_Delete VM");
    }
    ngettext("_Delete VM and {n} Disk", "_Delete VM and {n} Disks", disks)
        .replace("{n}", &disks.to_string())
}

fn chosen(choices: &[(VmFile, gtk::CheckButton)]) -> Vec<VmFile> {
    choices
        .iter()
        .filter(|(_, check)| check.is_active())
        .map(|(file, _)| file.clone())
        .collect()
}

/// Returns its check box. `all` are the files in the list.
fn add_row(list: &gtk::ListBox, file: &VmFile, all: &[VmFile]) -> gtk::CheckButton {
    let check = gtk::CheckButton::builder()
        .active(file.keep.is_none())
        .valign(gtk::Align::Center)
        .build();
    let file_name = |file: &VmFile| file.path.rsplit('/').next().unwrap_or_default().to_owned();
    let (title, kind) = match &file.kind {
        VmFileKind::Disk(target) => {
            let name = file_name(file);
            let kind = gettext("Disk {target}").replace("{target}", target);
            if name.is_empty() {
                (kind, None)
            } else {
                (name, Some(kind))
            }
        }
        VmFileKind::Image(target) => {
            let kind = gettext("Another image of disk {target}").replace("{target}", target);
            (file_name(file), Some(kind))
        }
        VmFileKind::SnapshotMemory => (file_name(file), Some(gettext("Memory of a snapshot"))),
        VmFileKind::Nvram => (gettext("UEFI settings"), None),
        VmFileKind::TpmState => (gettext("TPM state"), None),
    };
    let facts = [
        kind,
        file.size.map(format::bytes),
        Some(file.path.clone()).filter(|path| !path.is_empty()),
    ];
    let facts: Vec<String> = facts.into_iter().flatten().collect();
    let mut lines = vec![facts.join(" · ")];
    if file.path.ends_with('/') {
        lines.push(gettext("The whole folder goes, with everything in it"));
    }
    // This also explains why it can't be ticked without the other one.
    let mut overlays = all.iter();
    let overlay = overlays.find(|other| other.backing.as_ref() == Some(&file.path));
    if let Some(overlay) = overlay
        && !matches!(file.keep, Some(KeepReason::BackingFileOf(_)))
    {
        lines.push(reason(&KeepReason::BackingFileOf(file_name(overlay))));
    }
    lines.extend(file.keep.as_ref().map(reason));
    lines.retain(|line| !line.is_empty());

    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(lines.join("\n"))
        .sensitive(file.can_delete())
        .activatable_widget(&check)
        .build();
    row.add_prefix(&check);
    if file.keep.is_some() {
        let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
        icon.add_css_class("warning");
        row.add_suffix(&icon);
    }
    list.append(&row);
    check
}

/// Why a file is not ticked, or should stay.
pub fn reason(keep: &KeepReason) -> String {
    match keep {
        KeepReason::UsedBy(vm) => gettext("“{vm}” uses it too").replace("{vm}", vm),
        KeepReason::BackingFileOf(file) => {
            gettext("“{file}” is based on it and breaks without it").replace("{file}", file)
        }
        KeepReason::BaseImage => gettext("It is a base image that other VMs may need"),
        KeepReason::RemovedDisk => {
            gettext("The VM does not have this disk any more, only its snapshots do")
        }
        KeepReason::Shareable => gettext("It is marked as shared with other VMs"),
        KeepReason::HostDisk => gettext("It is a disk or partition of the host"),
        KeepReason::Unchecked(vm) => {
            gettext("Can't tell whether “{vm}” needs it").replace("{vm}", vm)
        }
        KeepReason::UncheckedFiles(place) => {
            gettext("Can't tell whether a file in “{place}” needs it").replace("{place}", place)
        }
        KeepReason::OtherContents(Some(name)) => {
            gettext("“{name}” is in it too").replace("{name}", name)
        }
        KeepReason::OtherContents(None) => gettext("Can't tell whether other files are in it"),
        KeepReason::Missing => gettext("It does not exist any more"),
        KeepReason::OutOfReach => gettext("It can't be deleted from here"),
    }
}

fn delete(view: &VcMainView, vm: &VcVm, files: Vec<VmFile>) {
    let provider = vm.connection().and_then(|connection| connection.provider());
    if let Some(provider) = provider.filter(|_| vm_actions::is_ready(vm)) {
        for file in &files {
            let (kind, path) = (&file.kind, &file.path);
            tracing::info!(?kind, path, size = file.size, "this file goes too");
        }
        let job = provider.delete(&vm.with(Clone::clone), files);
        let jobs = view.library().jobs();
        jobs.add(job, Some((vm, gettext("Deleting…"))));
    }
}
