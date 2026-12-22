// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use gtk::{gio, prelude::*};

use crate::config;

/// GIO aborts the process when a schema is missing, so check first.
pub fn schema_is_installed() -> bool {
    gio::SettingsSchemaSource::default()
        .is_some_and(|source| source.lookup(config::APP_ID, true).is_some())
}

/// Whether GSettings is using its in-memory store, which loses every setting on
/// exit. Without dconf, GLib normally falls back to a key file instead, which
/// does keep them (doc 04, section 5.3).
pub fn settings_will_be_lost() -> bool {
    gio::SettingsBackend::default().type_().name() == "GMemorySettingsBackend"
}

thread_local! {
    static SETTINGS: gio::Settings = open();
}

/// The app's settings. Every call returns the same object.
pub fn app() -> gio::Settings {
    SETTINGS.with(Clone::clone)
}

#[cfg(not(test))]
fn open() -> gio::Settings {
    gio::Settings::new(config::APP_ID)
}

/// Tests must not touch the settings of whoever runs them.
#[cfg(test)]
fn open() -> gio::Settings {
    let source =
        gio::SettingsSchemaSource::from_directory(crate::ui_tests::schema_dir(), None, true)
            .expect("the compiled schema");
    let schema = source.lookup(config::APP_ID, false).expect("our schema");
    gio::Settings::new_full(&schema, Some(&gio::memory_settings_backend_new()), None)
}
