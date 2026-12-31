// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Moves VMs between the folders of the sidebar. A folder exists as long as a
//! VM is in it.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use tracing::{Instrument, Span};
use virtual_commando_core::AppMetadata;

use crate::detached::Place;
use crate::group_actions::show_errors;
use crate::library::{VcConnection, VcVm, folder_key, items};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;

/// For "Move to Folder" of a single VM.
pub fn menu(vm: &VcVm) -> gio::Menu {
    let menu = gio::Menu::new();
    menu.append_section(None, &list(std::slice::from_ref(vm), "vm"));
    let new = gio::Menu::new();
    new.append(
        Some(&gettext("_New Folder…")),
        Some("vm.move-to-new-folder"),
    );
    menu.append_section(None, &new);
    menu
}

/// The folders that there are. The target of `move-to-folder` is the name,
/// which is empty for no folder. `prefix` is that of the action.
pub fn list(vms: &[VcVm], prefix: &str) -> gio::Menu {
    let mut connections: Vec<VcConnection> = vms.iter().filter_map(VcVm::connection).collect();
    connections.dedup();
    let all = connections.iter().flat_map(|it| items(it.vms()));
    let mut folders: Vec<String> = all
        .filter_map(|vm: VcVm| vm.with(|vm| vm.folder.clone()))
        .collect();
    folders.sort_by_cached_key(|folder| folder_key(folder));
    folders.dedup();

    let action = format!("{prefix}.move-to-folder");
    let menu = gio::Menu::new();
    let add = |label: &str, folder: &str| {
        let item = gio::MenuItem::new(Some(label), None);
        item.set_action_and_target_value(Some(&action), Some(&folder.to_variant()));
        menu.append_item(&item);
    };
    for folder in folders {
        // An underscore would underline the next letter.
        add(&folder.replace('_', "__"), &folder);
    }
    add(&gettext("Not in a Folder"), "");
    menu
}

/// Its state marks the current folder in the menu, if all have the same.
pub fn action(vms: &[VcVm], view: &VcMainView) -> gio::SimpleAction {
    let (name, target) = ("move-to-folder", Some(glib::VariantTy::STRING));
    let folder = vms.first().map(current);
    let folder = folder.filter(|folder| vms.iter().all(|vm| current(vm) == *folder));
    let action = match folder {
        Some(folder) => gio::SimpleAction::new_stateful(name, target, &folder),
        None => gio::SimpleAction::new(name, target),
    };
    let vms = vms.to_vec();
    action.connect_activate(glib::clone!(
        #[weak]
        view,
        move |_, folder| {
            if let Some(folder) = folder.and_then(glib::Variant::str) {
                choose(&view, &vms, folder);
            }
        }
    ));
    action
}

/// The user moves `vms`. Without a name, they are in no folder any more.
pub fn choose(view: &VcMainView, vms: &[VcVm], folder: &str) {
    let step = match vms {
        [vm] => Step::new("vm.move-to-folder", N_("Move to a folder")).vm(vm),
        _ => Step::new("vms.move-to-folder", N_("Move several VMs to a folder")),
    };
    step.target(folder).run(|| move_to(view, vms, folder));
}

/// All of them, also if a search hides some.
pub fn vms_in(connection: &VcConnection, folder: &str) -> Vec<VcVm> {
    let mut vms: Vec<VcVm> = items(connection.vms());
    vms.retain(|vm| vm.with(|vm| vm.folder.as_deref() == Some(folder)));
    vms
}

pub fn current(vm: &VcVm) -> glib::Variant {
    vm.with(|vm| vm.folder.clone().unwrap_or_default())
        .to_variant()
}

pub fn ask_for_new(view: &VcMainView, vms: &[VcVm]) {
    let body = match vms {
        [vm] => gettext("“{vm}” moves into it.").replace("{vm}", &vm.display_name()),
        _ => ngettext(
            "{n} VM moves into it.",
            "{n} VMs move into it.",
            vms.len() as u32,
        )
        .replace("{n}", &vms.len().to_string()),
    };
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("New Folder"))
        .body(body)
        .build();
    let question = N_("Question: name of the new folder?");
    let step = match vms {
        [vm] => Step::new("vm.move-to-new-folder", question).vm(vm),
        _ => Step::new("vms.move-to-new-folder", question),
    };
    let vms = vms.to_vec();
    ask(
        view,
        &dialog,
        "",
        &gettext("C_reate"),
        step,
        move |view, name| {
            move_to(view, &vms, name);
        },
    );
}

/// Renames `folder` of `connection`.
pub fn ask_for_name(view: &VcMainView, connection: &VcConnection, folder: &str) {
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Rename Folder"))
        .body(gettext(
            "If another folder has the new name, the VMs move into that one.",
        ))
        .build();
    let step = Step::new("folder.rename", N_("Question: new name of the folder?")).target(folder);
    let (connection, old) = (connection.clone(), folder.to_owned());
    ask(
        view,
        &dialog,
        folder,
        &gettext("Re_name"),
        step,
        move |view, name| {
            move_to(view, &vms_in(&connection, &old), name);
        },
    );
}

/// `react` gets the name if it is another than `old`.
fn ask(
    view: &VcMainView,
    dialog: &adw::AlertDialog,
    old: &str,
    button: &str,
    step: Step,
    react: impl Fn(&VcMainView, &str) + 'static,
) {
    let name = adw::EntryRow::builder()
        .title(gettext("Folder Name"))
        .text(old)
        .activates_default(true)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    list.append(&name);
    dialog.set_extra_child(Some(&list));
    adw::prelude::AdwDialogExt::set_focus(dialog, Some(&name));
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("go", button);
    dialog.set_close_response("cancel");
    dialog.set_default_response(Some("go"));
    dialog.set_response_appearance("go", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("go", false);
    let old = old.to_owned();
    name.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |name| {
            let name = name.text();
            let is_new = !name.trim().is_empty() && name.trim() != old;
            dialog.set_response_enabled("go", is_new);
        }
    ));
    let answers = glib::clone!(
        #[weak]
        view,
        move |answer: &str| {
            if answer == "go" {
                react(&view, name.text().trim());
            }
        }
    );
    steps::on_answer(dialog, step, answers);
    dialog.present(Some(view));
}

/// Without a name, they are in no folder any more.
pub fn move_to(view: &VcMainView, vms: &[VcVm], folder: &str) {
    tracing::info!(folder, "moving into the folder");
    let name = Some(folder.to_owned()).filter(|folder| !folder.is_empty());
    let requests: Vec<_> = vms
        .iter()
        .filter(|vm| vm.with(|vm| vm.folder != name))
        .filter_map(|vm| {
            let provider = vm.connection()?.provider()?;
            let part = match vms {
                [_] => Span::current(),
                _ => steps::part("move"),
            };
            let change = AppMetadata::Folder(name.clone());
            let work = part.in_scope(|| provider.set_app_metadata(&vm.id(), change));
            Some((vm.clone(), glib::spawn_future_local(work.instrument(part))))
        })
        .collect();
    let place = Place::new(view);
    steps::spawn(async move {
        let mut failed = Vec::new();
        for (vm, request) in requests {
            if let Ok(Err(error)) = request.await {
                failed.push((vm, error));
            }
        }
        show_errors(&place, &gettext("Could Not Move “{vm}”"), failed);
    });
}
