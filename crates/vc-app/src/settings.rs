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
