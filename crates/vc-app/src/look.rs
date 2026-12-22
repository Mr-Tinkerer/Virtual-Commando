// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Keeps libadwaita's look on every desktop (doc 03, section 7.1).

/// libadwaita leaves out its own style when `GTK_THEME` is set, which breaks
/// the layout of every page. Call it before GTK starts.
pub fn ignore_other_themes() {
    // SAFETY: main calls it before any other thread exists. In the tests, no
    // other thread changes the environment.
    #[allow(unsafe_code)]
    unsafe {
        std::env::remove_var("GTK_THEME");
    }
}

/// Other icon themes lack some of our icons, or have them in colour. Call it
/// once GTK has started.
pub fn use_own_icons() {
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_icon_theme_name(Some("Adwaita"));
    }
}
