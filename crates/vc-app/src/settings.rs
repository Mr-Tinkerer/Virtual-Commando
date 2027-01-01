// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::RefCell;
use std::collections::HashMap;

use gtk::{gio, glib, prelude::*};
use tracing::Span;

use crate::config;
use crate::logging::steps::{self, N_, Step};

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

// Changes in the log

/// What the app stores without being asked to. Moving a window is no step.
const QUIET: [&str; 7] = [
    "window-width",
    "window-height",
    "window-maximized",
    "open-tabs",
    "selected-tab",
    "connections",
    "first-run-done",
];
/// Changing these does something else at once.
const WITH_EFFECT: [&str; 2] = ["style", "system-title-bar"];

thread_local! {
    /// The last change that is a step, for `effect`.
    static LAST_CHANGE: RefCell<Option<(String, Span)>> = const { RefCell::new(None) };
}

/// Logs every change of a setting. `is_by_user` tells whether the user is
/// changing preferences right now. If not, it is part of the current step, or
/// it was changed outside the app, for example with `gsettings`.
pub fn log_changes(is_by_user: impl Fn() -> bool + 'static) {
    let settings = app();
    let keys = settings.settings_schema().map(|schema| schema.list_keys());
    let values = keys.into_iter().flatten().map(|key| {
        let value = settings.value(&key);
        (key.to_string(), value)
    });
    let values: RefCell<HashMap<String, glib::Variant>> = RefCell::new(values.collect());
    settings.connect_changed(None, move |settings, key| {
        let new = settings.value(key);
        let old = values.borrow_mut().insert(key.into(), new.clone());
        if QUIET.contains(&key) || old.as_ref() == Some(&new) {
            return;
        }
        let text = |value: &glib::Variant| match value.str() {
            Some(text) => text.to_owned(),
            None => value.print(false).into(),
        };
        let (old, new) = (old.as_ref().map(text).unwrap_or_default(), text(&new));
        // These have a button of their own.
        let has_button = [
            "show-sidebar",
            "vm-view",
            "snapshot-view",
            "xml-scope",
            "detailed-logging",
            "console-scaling",
            "console-resize-guest",
        ]
        .contains(&key);
        let is_part = steps::current_step().is_some();
        let span = if is_part {
            steps::part("setting")
        } else if has_button || is_by_user() {
            let step = Step::new("app.setting", N_("Changed a setting"));
            step.change(key, old.clone(), new.clone()).start()
        } else {
            Span::none()
        };
        let has_effect = WITH_EFFECT.contains(&key) && !is_part;
        let saved = if has_effect {
            span.in_scope(|| steps::part("setting"))
        } else {
            span.clone()
        };
        tracing::info!(parent: &saved, key, old, new, "saved");
        LAST_CHANGE.set(Some((key.into(), span)));
    });
}

/// Something that happens because the setting `key` has changed.
pub fn effect<T>(key: &str, text: &str, react: impl FnOnce() -> T) -> T {
    let span = LAST_CHANGE.with_borrow(|last| match last {
        Some((last, span)) if last == key => span.clone(),
        _ => Span::none(),
    });
    let _step = span.enter();
    let part = steps::part(text);
    let _part = part.enter();
    tracing::info!("{text}");
    react()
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
