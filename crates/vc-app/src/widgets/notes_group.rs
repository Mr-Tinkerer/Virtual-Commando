// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{Cell, OnceCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use tracing::Instrument;
use virtual_commando_core::AppMetadata;

use crate::library::{VcVm, watch};
use crate::logging::steps::{self, N_, Step};
use crate::{errors, vm_actions};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/notes-group.ui")]
    pub struct VcNotesGroup {
        #[template_child]
        pub buttons: TemplateChild<gtk::Stack>,
        #[template_child]
        pub edit: TemplateChild<gtk::Button>,
        #[template_child]
        pub cancel: TemplateChild<gtk::Button>,
        #[template_child]
        pub save: TemplateChild<gtk::Button>,
        #[template_child]
        pub stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub notes: TemplateChild<gtk::Label>,
        #[template_child]
        pub text: TemplateChild<gtk::TextView>,
        pub vm: OnceCell<VcVm>,
        pub is_editing: Cell<bool>,
        pub is_asking: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcNotesGroup {
        const NAME: &'static str = "VcNotesGroup";
        type Type = super::VcNotesGroup;
        type ParentType = adw::PreferencesGroup;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcNotesGroup {}
    impl WidgetImpl for VcNotesGroup {}
    impl PreferencesGroupImpl for VcNotesGroup {}
}

glib::wrapper! {
    /// What the user wrote down about a VM, and a way to change it in place.
    pub struct VcNotesGroup(ObjectSubclass<imp::VcNotesGroup>)
        @extends adw::PreferencesGroup, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcNotesGroup {
    /// Called once, right after it was created.
    pub fn set_vm(&self, vm: &VcVm) {
        let imp = self.imp();
        let _ = imp.vm.set(vm.clone());
        let on_click = |button: &gtk::Button, react: fn(&Self)| {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = group)]
                self,
                move |_| react(&group)
            ));
        };
        on_click(&imp.edit, |group| {
            group.imp().text.buffer().set_text(&group.saved());
            group.set_editing(true);
            group.imp().text.grab_focus();
        });
        on_click(&imp.cancel, |group| group.set_editing(false));
        on_click(&imp.save, |group| {
            steps::spawn(glib::clone!(
                #[weak]
                group,
                async move {
                    group.save().await;
                }
            ));
        });
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = group)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| match key {
                gtk::gdk::Key::Escape => {
                    steps::spawn(async move {
                        group.may_leave().await;
                    });
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return
                    if modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) =>
                {
                    steps::spawn(async move {
                        group.save().await;
                    });
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        ));
        imp.text.add_controller(keys);
        watch(vm, "changed", self, Self::update);
        if let Some(connection) = vm.connection() {
            watch(&connection, "changed", self, Self::update);
        }
        self.update();
    }

    fn vm(&self) -> &VcVm {
        self.imp().vm.get().expect("set by set_vm()")
    }

    fn saved(&self) -> String {
        self.vm()
            .with(|vm| vm.notes.clone())
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    /// Does not touch what the user is writing.
    fn update(&self) {
        let imp = self.imp();
        let notes = self.saved();
        if notes.is_empty() {
            imp.notes.set_label(&gettext("Nothing written down yet"));
            imp.notes.add_css_class("dimmed");
        } else {
            imp.notes.set_label(&notes);
            imp.notes.remove_css_class("dimmed");
        }
        let is_ready = vm_actions::is_ready(self.vm());
        imp.edit.set_sensitive(is_ready);
        imp.save.set_sensitive(is_ready);
    }

    fn set_editing(&self, editing: bool) {
        let imp = self.imp();
        imp.is_editing.set(editing);
        let name = if editing { "edit" } else { "show" };
        imp.stack.set_visible_child_name(name);
        imp.buttons.set_visible_child_name(name);
    }

    /// What the user is writing.
    fn text(&self) -> String {
        let buffer = self.imp().text.buffer();
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, false).trim().to_owned()
    }

    /// Whether there is text that would get lost.
    pub fn has_changes(&self) -> bool {
        self.imp().is_editing.get() && self.text() != self.saved()
    }

    pub fn discard(&self) {
        self.set_editing(false);
    }

    /// Asks what to do with text that is not saved. Returns whether nothing can
    /// get lost any more.
    pub async fn may_leave(&self) -> bool {
        let imp = self.imp();
        if !self.has_changes() {
            self.discard();
            return true;
        }
        if imp.is_asking.replace(true) {
            return false;
        }
        let vm = self.vm();
        let heading = gettext("Save the Notes of “{vm}”?");
        let dialog = adw::AlertDialog::builder()
            .heading(heading.replace("{vm}", &vm.display_name()))
            .body(gettext("What you wrote is not saved yet."))
            .close_response("cancel")
            .default_response("save")
            .build();
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("discard", &gettext("_Discard"));
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.add_response("save", &gettext("_Save"));
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("save", imp.save.is_sensitive());
        let answer = dialog.choose_future(Some(self)).await;
        imp.is_asking.set(false);
        let step = Step::new("vm.notes", N_("Question: save the notes?"));
        let step = step.vm(vm).answer(&answer).start();
        match answer.as_str() {
            "discard" => {
                self.discard();
                true
            }
            "save" => self.save().instrument(step).await,
            // The VM can be gone by now, and the text with it.
            _ => !self.has_changes(),
        }
    }

    /// Returns whether it worked.
    async fn save(&self) -> bool {
        let imp = self.imp();
        if !imp.is_editing.get() || !imp.save.is_sensitive() {
            return false;
        }
        let text = self.text();
        if text == self.saved() {
            self.set_editing(false);
            return true;
        }
        let vm = self.vm();
        let Some(provider) = vm.connection().and_then(|connection| connection.provider()) else {
            return false;
        };
        let notes = Some(text).filter(|text| !text.is_empty());
        // Not what they say, because that is private.
        let step = Step::new("vm.notes", N_("Save the notes")).vm(vm).start();
        let work = step.in_scope(|| provider.set_app_metadata(&vm.id(), AppMetadata::Notes(notes)));
        imp.save.set_sensitive(false);
        let result = work.instrument(step).await;
        match &result {
            Ok(()) => self.set_editing(false),
            // The text stays, so that it can be tried again.
            Err(error) => {
                let heading = gettext("Could Not Save the Notes");
                errors::show_with_heading(self, &heading, error);
            }
        }
        self.update();
        result.is_ok()
    }
}
