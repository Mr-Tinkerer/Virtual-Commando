// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use virtual_commando_console::{CaptureSettings, KeyCombo};

use crate::console::backend;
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
        pub recent_tabs_first: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub reopen_tabs: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub auto_connect: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub notifications: TemplateChild<adw::SwitchRow>,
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
        pub backend_spice: TemplateChild<gtk::CheckButton>,
        #[template_child]
        pub backend_libmks_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub backend_libmks: TemplateChild<gtk::CheckButton>,
        #[template_child]
        pub capture_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub capture_keys: TemplateChild<gtk::Box>,
        #[template_child]
        pub capture_reset: TemplateChild<gtk::Button>,
        #[template_child]
        pub mouse_lock_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub mouse_lock_keys: TemplateChild<gtk::Box>,
        #[template_child]
        pub mouse_lock_clear: TemplateChild<gtk::Button>,
        #[template_child]
        pub system_shortcuts: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub scaling: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub resize_guest: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub keep_toolbar: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub stats_interval: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub stats_devices: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub stats_guest_memory: TemplateChild<adw::SwitchRow>,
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
                ("recent-tabs-first", &self.recent_tabs_first),
                ("reopen-tabs", &self.reopen_tabs),
                ("auto-connect", &self.auto_connect),
                ("notifications", &self.notifications),
                ("ask-force-off", &self.ask_force_off),
                ("ask-revert-snapshot", &self.ask_revert),
                ("ask-discard-saved-state", &self.ask_discard),
                ("ask-close-with-jobs", &self.ask_close),
                ("console-system-shortcuts", &self.system_shortcuts),
                ("console-resize-guest", &self.resize_guest),
                ("console-keep-toolbar", &self.keep_toolbar),
                ("stats-devices", &self.stats_devices),
                ("stats-guest-memory", &self.stats_guest_memory),
            ] {
                settings.bind(key, &**row, "active").build();
            }
            settings
                .bind("stats-interval", &*self.stats_interval, "value")
                .build();
            // In the order of the lists.
            bind_choices(
                "rename-others",
                &self.rename_others,
                &["ask", "always", "never"],
            );
            bind_choices("console-scaling", &self.scaling, &["fit", "one-to-one"]);
            self.obj().set_up_backend();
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
const CAPTURE: &str = "console-toggle-shortcut";
const MOUSE_LOCK: &str = "console-mouse-lock-shortcut";

#[gtk::template_callbacks]
impl VcPreferences {
    fn set_up_backend(&self) {
        let imp = self.imp();
        if !backend::is_built_in() {
            imp.backend_libmks_row.set_sensitive(false);
            imp.backend_libmks_row.set_subtitle(&gettext(
                "This build of the app does not have it, because it needs GTK 4.20 or newer",
            ));
        }
        let (spice, fast) = (&*imp.backend_spice, &*imp.backend_libmks);
        spice
            .bind_property("active", fast, "active")
            .bidirectional()
            .invert_boolean()
            .sync_create()
            .build();
        settings::app()
            .bind(backend::SETTING, fast, "active")
            .mapping(|value, _| {
                let is_fast = backend::is_built_in() && value.str() == Some("libmks");
                Some(is_fast.to_value())
            })
            .set_mapping(|value, _| {
                let is_fast = value.get::<bool>().ok()?;
                Some(if is_fast { "libmks" } else { "spice" }.to_variant())
            })
            .build();
    }

    fn set_up_shortcuts(&self) {
        let imp = self.imp();
        for (key, other, row) in [
            (CAPTURE, MOUSE_LOCK, &imp.capture_row),
            (MOUSE_LOCK, CAPTURE, &imp.mouse_lock_row),
        ] {
            row.connect_activated(move |row| record_shortcut(row, key, other));
            let signal = format!("changed::{key}");
            watch(&settings::app(), &signal, self, Self::update_shortcuts);
        }
        // It cannot be off, because the user must be able to leave the console.
        imp.capture_reset
            .connect_clicked(|_| settings::app().reset(CAPTURE));
        imp.mouse_lock_clear
            .connect_clicked(|_| save_shortcut(MOUSE_LOCK, ""));
        self.update_shortcuts();
    }

    fn update_shortcuts(&self) {
        let imp = self.imp();
        let settings = console::capture_settings();
        console::show_keys(&imp.capture_keys, &settings.capture.names());
        let is_changed = settings.capture != CaptureSettings::CAPTURE;
        // The other shortcut may use the keys now.
        let is_free = settings.mouse_lock != Some(CaptureSettings::CAPTURE);
        imp.capture_reset.set_visible(is_changed && is_free);
        let keys = settings.mouse_lock.map(|combo| combo.names());
        imp.mouse_lock_clear.set_visible(keys.is_some());
        console::show_keys(&imp.mouse_lock_keys, keys.as_deref().unwrap_or_default());
        if keys.is_none() {
            let off = gtk::Label::new(Some(&gettext("Off")));
            off.add_css_class("dim-label");
            imp.mouse_lock_keys.append(&off);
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
        let is_same = |used: KeyCombo| used == combo || recorded.is_pressing(used);
        let used = KeyCombo::parse(&settings::app().string(other));
        (used.is_some_and(is_same) || shortcuts::is_used(is_same))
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
