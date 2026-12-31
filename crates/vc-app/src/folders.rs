// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Moves VMs between the folders of the sidebar. A folder exists as long as a
//! VM is in it.

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use virtual_commando_core::AppMetadata;

use crate::errors;
use crate::library::{VcVm, folder_key, items};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;

/// For "Move to Folder". The target of `vm.move-to-folder` is the name, which
/// is empty for no folder.
pub fn menu(vm: &VcVm) -> gio::Menu {
    let all = vm.connection().map(|connection| items(connection.vms()));
    let folders = all.unwrap_or_default().into_iter();
    let mut folders: Vec<String> = folders
        .filter_map(|vm: VcVm| vm.with(|vm| vm.folder.clone()))
        .collect();
    folders.sort_by_cached_key(|folder| folder_key(folder));
    folders.dedup();

    let existing = gio::Menu::new();
    for folder in folders {
        // An underscore would underline the next letter.
        let item = gio::MenuItem::new(Some(&folder.replace('_', "__")), None);
        item.set_action_and_target_value(Some("vm.move-to-folder"), Some(&folder.to_variant()));
        existing.append_item(&item);
    }
    let none = gio::MenuItem::new(Some(&gettext("Not in a Folder")), None);
    none.set_action_and_target_value(Some("vm.move-to-folder"), Some(&"".to_variant()));
    existing.append_item(&none);

    let menu = gio::Menu::new();
    menu.append_section(None, &existing);
    let new = gio::Menu::new();
    new.append(
        Some(&gettext("_New Folder…")),
        Some("vm.move-to-new-folder"),
    );
    menu.append_section(None, &new);
    menu
}

/// Its state marks the current folder in the menu.
pub fn action(vm: &VcVm, view: &VcMainView) -> gio::SimpleAction {
    let action = gio::SimpleAction::new_stateful(
        "move-to-folder",
        Some(glib::VariantTy::STRING),
        &current(vm),
    );
    action.connect_activate(glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        move |_, folder| {
            if let Some(folder) = folder.and_then(glib::Variant::str) {
                choose(&view, &vm, folder);
            }
        }
    ));
    action
}

/// The user moves `vm`. Without a name, it is in no folder any more.
pub fn choose(view: &VcMainView, vm: &VcVm, folder: &str) {
    let step = Step::new("vm.move-to-folder", N_("Move to a folder"));
    step.vm(vm).target(folder).run(|| move_to(view, vm, folder));
}

pub fn current(vm: &VcVm) -> glib::Variant {
    vm.with(|vm| vm.folder.clone().unwrap_or_default())
        .to_variant()
}

pub fn ask_for_new(view: &VcMainView, vm: &VcVm) {
    let name = adw::EntryRow::builder()
        .title(gettext("Folder Name"))
        .activates_default(true)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    list.append(&name);
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("New Folder"))
        .body(gettext("“{vm}” moves into it.").replace("{vm}", &vm.display_name()))
        .extra_child(&list)
        .close_response("cancel")
        .default_response("create")
        .focus_widget(&name)
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("create", &gettext("C_reate"));
    dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("create", false);
    name.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |name| dialog.set_response_enabled("create", !name.text().trim().is_empty())
    ));
    let step = Step::new(
        "vm.move-to-new-folder",
        N_("Question: name of the new folder?"),
    );
    steps::on_answer(
        &dialog,
        step.vm(vm),
        glib::clone!(
            #[weak]
            view,
            #[strong]
            vm,
            move |answer| {
                if answer == "create" {
                    move_to(&view, &vm, name.text().trim());
                }
            }
        ),
    );
    dialog.present(Some(view));
}

fn move_to(view: &VcMainView, vm: &VcVm, folder: &str) {
    let Some(provider) = vm.connection().and_then(|connection| connection.provider()) else {
        return;
    };
    tracing::info!(folder, "moving into the folder");
    let folder = Some(folder.to_owned()).filter(|folder| !folder.is_empty());
    let work = provider.set_app_metadata(&vm.id(), AppMetadata::Folder(folder));
    let failed = gettext("Could Not Move “{vm}”").replace("{vm}", &vm.display_name());
    steps::spawn(glib::clone!(
        #[weak]
        view,
        async move {
            if let Err(error) = work.await {
                errors::show_with_heading(&view, &failed, &error);
            }
        }
    ));
}
