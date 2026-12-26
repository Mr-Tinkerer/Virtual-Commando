// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Renames a VM (doc 03, section 3.4).

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use tracing::{Instrument, Span};
use virtual_commando_core::{
    NameProblem, NewName, check_display_name, free_internal_name, names_match,
};

use crate::library::{Status, VcVm, items, watch};
use crate::logging::steps::{self, N_, Step};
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

/// The internal name and the files only change while a VM is off. A temporary
/// one is gone then.
fn is_temporary(vm: &VcVm) -> bool {
    vm.with(|vm| !vm.persistent)
}

/// Whether that would change anything.
pub fn is_new(vm: &VcVm, display_name: &str) -> bool {
    vm.display_name() != display_name
        || (!is_temporary(vm) && !names_match(display_name, &internal_name_of(vm)))
}

/// A name that did not match the display name before.
struct Other {
    old: String,
    new: String,
    /// `None` for the internal name.
    path: Option<String>,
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
    steps::spawn(glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        async move {
            if is_temporary(&vm) {
                tracing::info!(display_name, "renaming, without the internal name");
                let busy = vm.mark_busy(gettext("Renaming…"));
                let result = provider.rename(&vm.id(), &display_name, None).await;
                drop(busy);
                if let Err(error) = result {
                    errors::show_with_heading(&view, &failed, &error);
                }
                return;
            }
            let busy = vm.mark_busy(gettext("Renaming…"));
            let files = provider.rename_plan(&vm.id(), &new).await;
            drop(busy);
            let files = files.unwrap_or_else(|error| {
                // The VM can still get a new name without them.
                tracing::warn!("cannot look at the files\n{}", error.log_text());
                Vec::new()
            });
            let mut others: Vec<Other> = files
                .iter()
                .filter(|file| !in_step || !file.follows)
                .map(|file| Other {
                    old: file_name(&file.from),
                    new: file_name(&file.to),
                    path: Some(file.from.clone()),
                })
                .collect();
            if !in_step && old != new {
                let internal = Other {
                    old: old.clone(),
                    new: new.clone(),
                    path: None,
                };
                others.insert(0, internal);
            }
            let answer = settings::app().string("rename-others");
            // An answer is a step of its own.
            let (chosen, step) = match answer.as_str() {
                "always" => (vec![true; others.len()], Span::current()),
                "never" => (vec![false; others.len()], Span::current()),
                _ if others.is_empty() => (Vec::new(), Span::current()),
                _ => match ask_about_others(&view, &vm, &others).await {
                    Some(answer) => answer,
                    None => return,
                },
            };
            let name = new_names(in_step, old, new, others, &chosen);
            let rename = async {
                // A report has to know the names, even if this fails.
                let new = name.as_ref();
                let internal_name = new.map(|new| new.name.as_str());
                let file_name = new.map(|new| new.file_name.as_str());
                tracing::info!(display_name, internal_name, file_name, ?name, "renaming");
                let busy = vm.mark_busy(gettext("Renaming…"));
                let result = provider.rename(&vm.id(), &display_name, name).await;
                drop(busy);
                if let Err(error) = result {
                    errors::show_with_heading(&view, &failed, &error);
                }
            };
            rename.instrument(step).await;
        }
    ));
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

/// `None` if only the display name changes.
fn new_names(
    in_step: bool,
    old: String,
    new: String,
    others: Vec<Other>,
    chosen: &[bool],
) -> Option<NewName> {
    if !in_step && !chosen.contains(&true) {
        return None;
    }
    let mut names = NewName::new(&new);
    for (other, &is_chosen) in others.into_iter().zip(chosen) {
        match (other.path, is_chosen) {
            (Some(path), true) => names.files.push(path),
            (Some(path), false) => names.keep.push(path),
            (None, true) => {}
            (None, false) => names.name.clone_from(&old),
        }
    }
    Some(names)
}

fn rename_label(count: usize) -> String {
    match count {
        1 => gettext("_Rename It"),
        _ => gettext("_Rename Them"),
    }
}

/// Which of them to rename. `None` if the user does not want to rename anything
/// any more. The answer comes with its step in the log.
async fn ask_about_others(
    view: &VcMainView,
    vm: &VcVm,
    others: &[Other],
) -> Option<(Vec<bool>, Span)> {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    // Only useful if there is more than one.
    let all = gtk::CheckButton::builder()
        .valign(gtk::Align::Center)
        .build();
    let all_row = adw::ActionRow::builder()
        .title(gettext("_Select All"))
        .use_underline(true)
        .activatable_widget(&all)
        .visible(others.len() > 1)
        .build();
    all_row.add_prefix(&all);
    list.append(&all_row);
    let mut checks = Vec::new();
    for other in others {
        let check = gtk::CheckButton::builder()
            .valign(gtk::Align::Center)
            .build();
        let kind = match other.path {
            Some(_) => String::new(),
            None => format!("{}\n", gettext("Internal name")),
        };
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&other.old)
            .subtitle(format!("{kind}→ {}", other.new))
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        list.append(&row);
        checks.push(check);
    }
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(360)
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
        .prefer_wide_layout(true)
        .close_response("cancel")
        .default_response("rename")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    let keep = match others.len() {
        1 => gettext("_Keep It"),
        _ => gettext("_Keep Them"),
    };
    dialog.add_response("keep", &keep);
    dialog.add_response("rename", &rename_label(others.len()));
    dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("rename", false);
    let chosen = {
        let checks = checks.clone();
        move || -> Vec<bool> { checks.iter().map(CheckButtonExt::is_active).collect() }
    };
    // It also changes when one of the others does.
    let is_updating = Rc::new(Cell::new(false));
    for check in &checks {
        let (chosen, is_updating) = (chosen.clone(), Rc::clone(&is_updating));
        check.connect_toggled(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            dont_ask,
            #[weak]
            all,
            move |_| {
                let chosen = chosen();
                let count = chosen.iter().filter(|&&is_chosen| is_chosen).count();
                let is_mixed = count > 0 && count < chosen.len();
                dialog.set_response_enabled("rename", count > 0);
                let label = match count {
                    0 => chosen.len(),
                    count => count,
                };
                dialog.set_response_label("rename", &rename_label(label));
                // There is no such answer for the next time.
                dont_ask.set_sensitive(!is_mixed);
                if is_mixed {
                    dont_ask.set_active(false);
                }
                if !is_updating.replace(true) {
                    all.set_inconsistent(is_mixed);
                    all.set_active(count == chosen.len());
                    is_updating.set(false);
                }
            }
        ));
    }
    all.connect_toggled({
        let checks = checks.clone();
        move |all| {
            if is_updating.replace(true) {
                return;
            }
            all.set_inconsistent(false);
            for check in &checks {
                check.set_active(all.is_active());
            }
            is_updating.set(false);
        }
    });
    let answer = dialog.choose_future(Some(view)).await;
    let step = Step::new("vm.rename", N_("Question: rename these too?"));
    let step = step.vm(vm).answer(&answer).start();
    let chosen = match answer.as_str() {
        "rename" => chosen(),
        "keep" => vec![false; others.len()],
        _ => return None,
    };
    let answer = if chosen.contains(&true) {
        "always"
    } else {
        "never"
    };
    if dont_ask.is_active() {
        let saved = step.in_scope(|| settings::app().set_string("rename-others", answer));
        if let Err(error) = saved {
            tracing::warn!("could not save the answer: {error}");
        }
    }
    Some((chosen, step))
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
            _ if is_temporary(vm) => Some(gettext(
                "“{vm}” is temporary, and gone once it shuts down. Only the display name changes, not the internal name and the files.",
            )),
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
                let internal = if !is_temporary(vm) && is_in_step(vm) && is_new(vm, &name) {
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
            let step = Step::new("vm.rename", N_("Rename"));
            step.vm(self.vm())
                .target(self.name())
                .run(|| rename(&view, self.vm(), &self.name()));
        }
        self.close();
    }
}
