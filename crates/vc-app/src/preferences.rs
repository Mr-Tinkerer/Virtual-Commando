// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{CompositeTemplate, glib};

use crate::settings;

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/preferences.ui")]
    pub struct VcPreferences {
        #[template_child]
        pub style: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub system_title_bar: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub reopen_tabs: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub auto_connect: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub ask_force_off: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub ask_revert: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub ask_discard: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub ask_close: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub rename_others: TemplateChild<adw::ComboRow>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcPreferences {
        const NAME: &'static str = "VcPreferences";
        type Type = super::VcPreferences;
        type ParentType = adw::PreferencesDialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            Self::Type::bind_template_callbacks(klass);
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcPreferences {
        fn constructed(&self) {
            self.parent_constructed();
            let settings = settings::app();
            settings.bind("style", &*self.style, "active-name").build();
            for (key, row) in [
                ("system-title-bar", &self.system_title_bar),
                ("reopen-tabs", &self.reopen_tabs),
                ("auto-connect", &self.auto_connect),
                ("ask-force-off", &self.ask_force_off),
                ("ask-revert-snapshot", &self.ask_revert),
                ("ask-discard-saved-state", &self.ask_discard),
                ("ask-close-with-jobs", &self.ask_close),
            ] {
                settings.bind(key, &**row, "active").build();
            }
            // In the order of the list.
            const CHOICES: [&str; 3] = ["ask", "always", "never"];
            settings
                .bind("rename-others", &*self.rename_others, "selected")
                .mapping(|value, _| {
                    let index = CHOICES
                        .iter()
                        .position(|choice| value.str() == Some(choice));
                    Some((index.unwrap_or_default() as u32).to_value())
                })
                .set_mapping(|value, _| {
                    let index = value.get::<u32>().ok()? as usize;
                    Some(CHOICES.get(index)?.to_variant())
                })
                .build();
        }
    }

    impl WidgetImpl for VcPreferences {}
    impl AdwDialogImpl for VcPreferences {}
    impl PreferencesDialogImpl for VcPreferences {}
}

glib::wrapper! {
    pub struct VcPreferences(ObjectSubclass<imp::VcPreferences>)
        @extends adw::PreferencesDialog, adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget,
            gtk::ShortcutManager;
}

#[gtk::template_callbacks]
impl VcPreferences {
    #[template_callback]
    fn open_logs(&self) {
        let _ = self.activate_action("win.logs", None);
        self.close();
    }
}

impl Default for VcPreferences {
    fn default() -> Self {
        glib::Object::new()
    }
}
