// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Renames a VM (doc 03, section 3.4).

use std::collections::HashSet;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use virtual_commando_core::{
    NameProblem, NewName, check_display_name, free_internal_name, names_match,
};

use crate::library::{Status, VcVm, items, watch};
use crate::main_view::VcMainView;
use crate::vm_actions::is_ready;
use crate::{errors, settings};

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

/// The internal name until now, or the one that waits.
fn internal_name_of(vm: &VcVm) -> String {
    vm.with(|vm| vm.pending_rename.clone().unwrap_or_else(|| vm.name.clone()))
}

/// Whether the internal name follows the display name without a question.
fn is_in_step(vm: &VcVm) -> bool {
    names_match(&vm.display_name(), &internal_name_of(vm))
}

/// The internal name that fits a new display name.
pub fn new_internal_name(vm: &VcVm, display_name: &str) -> String {
    let others = vm.connection().map(|connection| items(connection.vms()));
    let taken: HashSet<String> = others
        .unwrap_or_default()
        .iter()
        .filter(|&other| other != vm)
        .flat_map(|other: &VcVm| {
            other.with(|vm| [Some(vm.name.clone()), vm.pending_rename.clone()])
        })
        .flatten()
        .collect();
    free_internal_name(display_name, |name| taken.contains(name))
}

/// Whether that would change anything.
pub fn is_new(vm: &VcVm, display_name: &str) -> bool {
    vm.display_name() != display_name || !names_match(display_name, &internal_name_of(vm))
}

/// What to do with names that did not match the display name before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Others {
    Rename,
    Keep,
}

/// Shows the new name at once. The internal one and those of the files follow
/// when the VM is off, see `library::renames`. If one of them was different
/// before, the user decides.
pub fn rename(view: &VcMainView, vm: &VcVm, display_name: &str) {
    let Some(provider) = vm.connection().and_then(|connection| connection.provider()) else {
        return;
    };
    let failed = gettext("Could Not Rename “{vm}”").replace("{vm}", &vm.display_name());
    let display_name = display_name.to_owned();
    let new = new_internal_name(vm, &display_name);
    let old = internal_name_of(vm);
    let in_step = is_in_step(vm);
    glib::spawn_future_local(glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        async move {
            let busy = vm.mark_busy(gettext("Renaming…"));
            let files = provider.rename_plan(&vm.id(), &new).await;
            drop(busy);
            let files = files.unwrap_or_else(|error| {
                // The VM can still get a new name without them.
                tracing::warn!("Cannot look at the files: {}", error.full_text());
                Vec::new()
            });
            let mut different: Vec<(String, String)> = files
                .iter()
                .filter(|file| !in_step || !file.follows)
                .map(|file| (file_name(&file.from), file_name(&file.to)))
                .collect();
            if !in_step && old != new {
                different.insert(0, (old, new.clone()));
            }
            let others = if different.is_empty() {
                Others::Keep
            } else {
                match settings::app().string("rename-others").as_str() {
                    "always" => Others::Rename,
                    "never" => Others::Keep,
                    _ => match ask_about_others(&view, &different).await {
                        Some(others) => others,
                        None => return,
                    },
                }
            };
            let name = (in_step || others == Others::Rename).then_some(NewName {
                name: new,
                all_files: others == Others::Rename,
            });
            let busy = vm.mark_busy(gettext("Renaming…"));
            let result = provider.rename(&vm.id(), &display_name, name).await;
            drop(busy);
            if let Err(error) = result {
                errors::show_with_heading(&view, &failed, &error);
            }
        }
    ));
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

/// `None` if the user does not want to rename anything any more.
async fn ask_about_others(view: &VcMainView, names: &[(String, String)]) -> Option<Others> {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for (old, new) in names {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(old)
            .subtitle(format!("→ {new}"))
            .build();
        list.append(&row);
    }
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(260)
        .child(&list)
        .build();
    let dont_ask = gtk::CheckButton::builder()
        .label(gettext("Do not _ask again"))
        .use_underline(true)
        .halign(gtk::Align::Center)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.append(&scrolled);
    content.append(&dont_ask);
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Rename These Too?"))
        .body(gettext(
            "These names don't match the display name of the virtual machine.",
        ))
        .extra_child(&content)
        .close_response("cancel")
        .default_response("rename")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("keep", &gettext("_Keep Them"));
    dialog.add_response("rename", &gettext("_Rename Them"));
    dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
    let (others, choice) = match dialog.choose_future(Some(view)).await.as_str() {
        "rename" => (Others::Rename, "always"),
        "keep" => (Others::Keep, "never"),
        _ => return None,
    };
    if dont_ask.is_active()
        && let Err(error) = settings::app().set_string("rename-others", choice)
    {
        tracing::warn!("Could not save the answer: {error}");
    }
    Some(others)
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
                "“{vm}” has a saved state. The new name shows right away, but the internal name and the files only change after you restore the VM and shut it down.",
            )),
            _ => Some(gettext(
                "“{vm}” is running. The new name shows right away, but the internal name and the files only change after the VM shuts down.",
            )),
        };
        if let Some(text) = &waits {
            let title = text.replace("{vm}", &vm.display_name());
            imp.waits.set_title(&title);
        }
        imp.waits.set_revealed(waits.is_some());

        let name = self.name();
        let problem = check_display_name(&name).err();
        if problem.is_some() {
            imp.name_row.add_css_class("error");
            imp.hint.add_css_class("error");
        } else {
            imp.name_row.remove_css_class("error");
            imp.hint.remove_css_class("error");
        }
        imp.hint.set_label(&problem.map_or_else(
            || {
                let internal = if is_in_step(vm) && is_new(vm, &name) {
                    new_internal_name(vm, &name)
                } else {
                    internal_name_of(vm)
                };
                gettext("Internal name: {name}").replace("{name}", &internal)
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
