// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use virtual_commando_console::{CaptureSettings, KeyCombo};

use crate::library::{Library, VcConnection, watch};
use crate::logging::steps;
use crate::widgets::VcLogosRow;
use crate::{console, providers, settings, shortcuts};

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
        pub new_vm_connection: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub new_vm_pool: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub new_vm_network: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub new_vm_firmware: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub new_vm_disk_format: TemplateChild<adw::ComboRow>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcPreferences {
        const NAME: &'static str = "VcPreferences";
        type Type = super::VcPreferences;
        type ParentType = adw::PreferencesDialog;

        fn class_init(klass: &mut Self::Class) {
            VcLogosRow::ensure_type();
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
            bind_choices(
                "new-vm-network",
                &self.new_vm_network,
                &["nat", "bridged", "host-only"],
            );
            bind_choices(
                "new-vm-firmware",
                &self.new_vm_firmware,
                &["recommended", "bios", "uefi", "secure-boot"],
            );
            bind_choices(
                "new-vm-disk-format",
                &self.new_vm_disk_format,
                &["qcow2", "raw"],
            );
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

/// Offers `choices`, which are values of `key` and their names. The first one is
/// that nothing is set.
fn offer(key: &'static str, row: &adw::ComboRow, choices: Vec<(String, String)>) {
    let mut choices = choices;
    let current = settings::app().string(key);
    // One that is not there now stays, for when it is again.
    if !current.is_empty() && !choices.iter().any(|(value, _)| *value == current) {
        choices.push((current.to_string(), current.to_string()));
    }
    choices.insert(0, (String::new(), gettext("Automatic")));
    let (values, names): (Vec<_>, Vec<_>) = choices.into_iter().unzip();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&names)));
    let index = values.iter().position(|value| *value == current);
    row.set_selected(index.unwrap_or_default() as u32);
    row.connect_selected_notify(move |row| {
        let value = values.get(row.selected() as usize);
        if let Some(value) = value
            && let Err(error) = settings::app().set_string(key, value)
        {
            tracing::warn!(key, "could not save: {error}");
        }
    });
}

#[gtk::template_callbacks]
impl VcPreferences {
    pub fn new(library: &Library) -> Self {
        let preferences = Self::default();
        let imp = preferences.imp();
        let connections = library.iter().filter(|connection| {
            // It only tells what it can do once it is open.
            !connection.was_open() || connection.capabilities().create
        });
        let connections: Vec<_> = connections.collect();
        let choices = connections.iter().map(|connection| {
            let name = format!("{} ({})", connection.label(), connection.short_uri());
            (connection.uri().to_owned(), name)
        });
        offer(
            "new-vm-connection",
            &imp.new_vm_connection,
            choices.collect(),
        );
        steps::spawn(glib::clone!(
            #[weak]
            preferences,
            async move { preferences.read_pools(connections).await }
        ));
        preferences
    }

    /// Offers the storage pools of all connections that are open.
    async fn read_pools(&self, connections: Vec<VcConnection>) {
        let mut names = Vec::new();
        for connection in connections {
            let Some(ui) = connection.provider_id().and_then(providers::ui) else {
                continue;
            };
            // The call logs it if it fails.
            for name in ui.pool_names(&connection).await.unwrap_or_default() {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        let choices = names.into_iter().map(|name| (name.clone(), name));
        offer("new-vm-pool", &self.imp().new_vm_pool, choices.collect());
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
