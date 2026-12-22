// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Renames a VM (doc 03, section 3.4).

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use virtual_commando_core::{NameProblem, check_vm_name, real_vm_name};

use crate::errors;
use crate::library::{Status, VcVm, items, watch};
use crate::main_view::VcMainView;
use crate::vm_actions::is_ready;

mod imp {
    use std::cell::OnceCell;

    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/rename-dialog.ui")]
    pub struct VcRenameDialog {
        #[template_child]
        pub cancel: TemplateChild<gtk::Button>,
        #[template_child]
        pub rename: TemplateChild<gtk::Button>,
        #[template_child]
        pub waits: TemplateChild<adw::Banner>,
        #[template_child(id = "name")]
        pub name_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub hint: TemplateChild<gtk::Label>,
        pub vm: OnceCell<VcVm>,
        pub view: glib::WeakRef<VcMainView>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcRenameDialog {
        const NAME: &'static str = "VcRenameDialog";
        type Type = super::VcRenameDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcRenameDialog {}
    impl WidgetImpl for VcRenameDialog {}
    impl AdwDialogImpl for VcRenameDialog {}
}

glib::wrapper! {
    pub struct VcRenameDialog(ObjectSubclass<imp::VcRenameDialog>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

/// Asks for the new name of a VM.
pub fn ask(view: &VcMainView, vm: &VcVm) {
    let dialog: VcRenameDialog = glib::Object::new();
    dialog.set_up(view, vm);
    dialog.present(Some(view));
}

/// What is wrong with `name` as the new name of `vm`, or nothing.
pub fn problem(vm: &VcVm, name: &str) -> Option<NameProblem> {
    if let Err(problem) = check_vm_name(name) {
        return Some(problem);
    }
    let real = real_vm_name(name);
    let others = vm.connection().map(|connection| items(connection.vms()));
    let is_taken = others.unwrap_or_default().iter().any(|other: &VcVm| {
        // Two VMs that look the same would be confusing too.
        other != vm
            && other.with(|vm| {
                vm.display_name() == name
                    || vm.name == real
                    || vm.pending_rename.as_ref() == Some(&real)
            })
    });
    is_taken.then_some(NameProblem::Taken)
}

/// Whether that would change anything.
pub fn is_new(vm: &VcVm, name: &str) -> bool {
    vm.with(|vm| {
        let real = vm.pending_rename.as_ref().unwrap_or(&vm.name);
        vm.display_name() != name || (real != name && *real != real_vm_name(name))
    })
}

/// Shows the new name at once. The library changes the real one when the VM is
/// off, see `library::renames`.
pub fn rename(view: &VcMainView, vm: &VcVm, name: &str) {
    let Some(provider) = vm.connection().and_then(|connection| connection.provider()) else {
        return;
    };
    let failed = gettext("Could Not Rename “{vm}”").replace("{vm}", &vm.display_name());
    let work = provider.rename(&vm.id(), name);
    let busy = vm.mark_busy(gettext("Renaming…"));
    glib::spawn_future_local(glib::clone!(
        #[weak]
        view,
        async move {
            let result = work.await;
            drop(busy);
            if let Err(error) = result {
                errors::show_with_heading(&view, &failed, &error);
            }
        }
    ));
}

impl VcRenameDialog {
    fn set_up(&self, view: &VcMainView, vm: &VcVm) {
        let imp = self.imp();
        let _ = imp.vm.set(vm.clone());
        imp.view.set(Some(view));
        // The one that is waiting is what the user typed last.
        imp.name_row.set_text(&vm.display_name());
        imp.cancel.connect_clicked(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                dialog.close();
            }
        ));
        imp.rename.connect_clicked(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.apply()
        ));
        imp.name_row.connect_entry_activated(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.apply()
        ));
        imp.name_row.connect_changed(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.update()
        ));
        // The VM can turn off, and other VMs can take the name.
        watch(vm, "changed", self, Self::update);
        watch(vm, "removed", self, |dialog| {
            dialog.close();
        });
        if let Some(connection) = vm.connection() {
            watch(&connection, "vms-changed", self, Self::update);
            watch(&connection, "changed", self, Self::update);
        }
        self.update();
        imp.name_row.grab_focus();
        imp.name_row.select_region(0, -1);
    }

    fn vm(&self) -> &VcVm {
        self.imp().vm.get().expect("set by ask()")
    }

    /// Nobody wants spaces around it.
    fn name(&self) -> String {
        self.imp().name_row.text().trim().to_owned()
    }

    fn update(&self) {
        let imp = self.imp();
        let vm = self.vm();
        let waits = match vm.status() {
            Status::Off | Status::Crashed => None,
            Status::Suspended => Some(gettext(
                "“{vm}” has a saved state. The new name shows right away, but other tools only see it after you restore the VM and shut it down.",
            )),
            _ => Some(gettext(
                "“{vm}” is running. The new name shows right away, but other tools only see it after the VM shuts down.",
            )),
        };
        if let Some(text) = &waits {
            let title = text.replace("{vm}", &vm.display_name());
            imp.waits.set_title(&title);
        }
        imp.waits.set_revealed(waits.is_some());

        let name = self.name();
        let problem = problem(vm, &name);
        if problem.is_some() {
            imp.name_row.add_css_class("error");
            imp.hint.add_css_class("error");
        } else {
            imp.name_row.remove_css_class("error");
            imp.hint.remove_css_class("error");
        }
        imp.hint.set_label(&problem.map_or_else(
            || {
                if name.contains(' ') && is_new(vm, &name) {
                    // The name with dashes only matters outside of the app.
                    gettext("Command-line tools call it “{name}”")
                        .replace("{name}", &real_vm_name(&name))
                } else {
                    gettext("Letters, numbers, spaces, dots, dashes and underscores")
                }
            },
            NameProblem::text,
        ));
        let can_rename = problem.is_none() && is_new(vm, &name) && is_ready(vm);
        imp.rename.set_sensitive(can_rename);
    }

    fn apply(&self) {
        let imp = self.imp();
        if !imp.rename.is_sensitive() {
            return;
        }
        if let Some(view) = imp.view.upgrade() {
            rename(&view, self.vm(), &self.name());
        }
        self.close();
    }
}
