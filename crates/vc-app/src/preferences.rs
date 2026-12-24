// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use virtual_commando_console::KeyCombo;

use crate::library::watch;
use crate::{console, settings, shortcuts};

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
        #[template_child]
        pub capture_on_click: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub capture_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub capture_keys: TemplateChild<gtk::Box>,
        #[template_child]
        pub capture_clear: TemplateChild<gtk::Button>,
        #[template_child]
        pub toggle_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub toggle_keys: TemplateChild<gtk::Box>,
        #[template_child]
        pub toggle_clear: TemplateChild<gtk::Button>,
        #[template_child]
        pub system_shortcuts: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub scaling: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub resize_guest: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub keep_toolbar: TemplateChild<adw::SwitchRow>,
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
                ("console-capture-on-click", &self.capture_on_click),
                ("console-system-shortcuts", &self.system_shortcuts),
                ("console-resize-guest", &self.resize_guest),
                ("console-keep-toolbar", &self.keep_toolbar),
            ] {
                settings.bind(key, &**row, "active").build();
            }
            // In the order of the lists.
            bind_choices(
                "rename-others",
                &self.rename_others,
                &["ask", "always", "never"],
            );
            bind_choices("console-scaling", &self.scaling, &["fit", "one-to-one"]);
            self.obj().set_up_shortcuts();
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

fn bind_choices(key: &str, row: &adw::ComboRow, choices: &'static [&'static str]) {
    settings::app()
        .bind(key, row, "selected")
        .mapping(|value, _| {
            let index = choices
                .iter()
                .position(|choice| value.str() == Some(choice));
            Some((index.unwrap_or_default() as u32).to_value())
        })
        .set_mapping(|value, _| {
            let index = value.get::<u32>().ok()? as usize;
            Some(choices.get(index)?.to_variant())
        })
        .build();
}

/// The settings with the keys that capture input.
const CAPTURE: &str = "console-capture-shortcut";
const TOGGLE: &str = "console-toggle-shortcut";

#[gtk::template_callbacks]
impl VcPreferences {
    fn set_up_shortcuts(&self) {
        let imp = self.imp();
        for (key, other, row, clear) in [
            (CAPTURE, TOGGLE, &imp.capture_row, &imp.capture_clear),
            (TOGGLE, CAPTURE, &imp.toggle_row, &imp.toggle_clear),
        ] {
            row.connect_activated(move |row| record_shortcut(row, key, other));
            clear.connect_clicked(move |_| save_shortcut(key, ""));
            let signal = format!("changed::{key}");
            watch(&settings::app(), &signal, self, Self::update_shortcuts);
        }
        self.update_shortcuts();
    }

    fn update_shortcuts(&self) {
        let imp = self.imp();
        let settings = console::capture_settings();
        for (combo, other, keys, clear) in [
            (
                settings.capture,
                settings.toggle,
                &imp.capture_keys,
                &imp.capture_clear,
            ),
            (
                settings.toggle,
                settings.capture,
                &imp.toggle_keys,
                &imp.toggle_clear,
            ),
        ] {
            match combo {
                Some(combo) => console::show_keys(keys, &combo.names()),
                None => {
                    console::show_keys(keys, &[]);
                    let off = gtk::Label::new(Some(&gettext("Off")));
                    off.add_css_class("dim-label");
                    keys.append(&off);
                }
            }
            clear.set_visible(combo.is_some());
            // The user must be able to leave the console again.
            clear.set_sensitive(other.is_some());
        }
    }

    #[template_callback]
    fn open_logs(&self) {
        let _ = self.activate_action("win.logs", None);
        self.close();
    }
}

fn save_shortcut(key: &str, value: &str) {
    if let Err(error) = settings::app().set_string(key, value) {
        tracing::warn!(key, "could not save: {error}");
    }
}

fn record_shortcut(row: &adw::ActionRow, key: &'static str, other: &'static str) {
    let texts = console::Texts {
        heading: row.title().into(),
        body: gettext(
            "Hold the keys together, then let go. Two modifiers are enough, such as Ctrl and Alt.",
        ),
        button: gettext("_Set"),
    };
    let problem = move |recorded: &console::Recorded| {
        let Some(combo) = recorded.combo().filter(KeyCombo::is_usable) else {
            return Some(gettext(
                "Use a key together with Ctrl, Alt or Super, or two modifiers.",
            ));
        };
        let used = settings::app().string(other);
        let is_reserved = shortcuts::is_used(&combo);
        (KeyCombo::parse(&used) == Some(combo) || is_reserved)
            .then(|| gettext("These keys already do something else."))
    };
    console::record(row, texts, problem, move |recorded| {
        if let Some(combo) = recorded.combo() {
            save_shortcut(key, &combo.to_string());
        }
    });
}

impl Default for VcPreferences {
    fn default() -> Self {
        glib::Object::new()
    }
}
