// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Every action with its keys, for both the app and the shortcuts dialog. A
//! new action only needs a line here and its code.

use adw::prelude::*;
use gettextrs::gettext;
use virtual_commando_console::KeyCombo;

use crate::application::VcApplication;

struct Shortcut {
    action: &'static str,
    keys: &'static [&'static str],
    title: fn() -> String,
}

/// Groups as shown in the dialog. Actions that do not exist yet have no line.
fn groups() -> [(String, Vec<Shortcut>); 4] {
    let shortcut = |action, keys, title| Shortcut {
        action,
        keys,
        title,
    };
    [
        (
            gettext("Library"),
            vec![
                shortcut("win.search", &["<Control>f"], || gettext("Search")),
                shortcut("win.home", &["<Alt>Home"], || gettext("Go to Home")),
                shortcut("win.toggle-sidebar", &["F9"], || {
                    gettext("Show or hide the sidebar")
                }),
            ],
        ),
        (
            gettext("Tabs"),
            vec![
                shortcut("win.show-console", &["<Control>1"], || gettext("Console")),
                shortcut("win.show-details", &["<Control>2"], || gettext("Details")),
                shortcut("win.show-snapshots", &["<Control>3"], || {
                    gettext("Snapshots")
                }),
                shortcut("win.vm-settings", &["<Control>d"], || {
                    gettext("Settings of the virtual machine")
                }),
                shortcut("win.previous-tab", &["<Control>Page_Up"], || {
                    gettext("Previous tab")
                }),
                shortcut("win.next-tab", &["<Control>Page_Down"], || {
                    gettext("Next tab")
                }),
                shortcut("win.close-tab", &["<Control>w"], || {
                    gettext("Close the tab. The VM keeps running.")
                }),
            ],
        ),
        (
            gettext("Virtual Machine"),
            vec![
                shortcut("vm.run", &["<Control>b"], || {
                    gettext("Start, resume or restore")
                }),
                shortcut("vm.pause", &["<Control><Shift>p"], || gettext("Pause")),
                shortcut("vm.shut-down", &["<Control><Shift>q"], || {
                    gettext("Shut down")
                }),
                shortcut("vm.reboot", &["<Control><Shift>r"], || gettext("Reboot")),
                shortcut("vm.save", &["<Control><Shift>s"], || {
                    gettext("Suspend to disk")
                }),
                shortcut("vm.take-snapshot", &["<Control>m"], || {
                    gettext("Take a snapshot")
                }),
                shortcut("win.fullscreen", &["<Control><Alt>Return", "F11"], || {
                    gettext("Fullscreen")
                }),
            ],
        ),
        (
            gettext("General"),
            vec![
                shortcut("win.logs", &["<Control><Shift>l"], || gettext("Logs")),
                shortcut("win.preferences", &["<Control>comma"], || {
                    gettext("Preferences")
                }),
                shortcut("win.shortcuts", &["<Control>question"], || {
                    gettext("Keyboard shortcuts")
                }),
                shortcut("app.quit", &["<Control>q"], || gettext("Quit")),
            ],
        ),
    ]
}

pub fn set_accelerators(app: &VcApplication) {
    for shortcut in groups().iter().flat_map(|(_, shortcuts)| shortcuts) {
        app.set_accels_for_action(shortcut.action, shortcut.keys);
    }
}

#[cfg(test)]
pub fn actions(prefix: &str) -> Vec<&'static str> {
    let groups = groups();
    let shortcuts = groups.iter().flat_map(|(_, shortcuts)| shortcuts);
    shortcuts
        .filter_map(|shortcut| shortcut.action.strip_prefix(prefix))
        .collect()
}

/// The keys of an action as the user sees them, or nothing.
pub fn keys_of(action: &str) -> String {
    let groups = groups();
    let mut shortcuts = groups.iter().flat_map(|(_, shortcuts)| shortcuts);
    let shortcut = shortcuts.find(|shortcut| shortcut.action == action);
    shortcut.map_or_else(String::new, |shortcut| label(shortcut.keys[0]))
}

/// Whether the app itself uses keys that `is_combo` returns true for.
pub fn is_used(is_combo: impl Fn(KeyCombo) -> bool) -> bool {
    let groups = groups();
    let shortcuts = groups.iter().flat_map(|(_, shortcuts)| shortcuts);
    let mut keys = shortcuts.flat_map(|shortcut| shortcut.keys);
    keys.any(|keys| KeyCombo::parse(keys).is_some_and(&is_combo))
}

/// How the keys are written on this keyboard, such as "Ctrl+N".
pub fn label(accelerator: &str) -> String {
    gtk::accelerator_parse(accelerator)
        .map(|(key, modifiers)| gtk::accelerator_get_label(key, modifiers).into())
        .unwrap_or_default()
}

pub fn dialog() -> adw::PreferencesDialog {
    let page = adw::PreferencesPage::new();
    for (title, shortcuts) in groups() {
        let group = adw::PreferencesGroup::builder().title(title).build();
        for shortcut in shortcuts {
            let row = adw::ActionRow::builder()
                .title((shortcut.title)())
                .use_markup(false)
                .build();
            for keys in shortcut.keys {
                let keys = gtk::Label::builder()
                    .label(label(keys))
                    .valign(gtk::Align::Center)
                    .css_classes(["keycap"])
                    .build();
                row.add_suffix(&keys);
            }
            group.add(&row);
        }
        page.add(&group);
    }
    let dialog = adw::PreferencesDialog::builder()
        .title(gettext("Keyboard Shortcuts"))
        .search_enabled(true)
        .content_width(520)
        .build();
    dialog.add(&page);
    dialog
}
