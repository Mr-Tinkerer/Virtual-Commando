// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

mod application;
mod config;
mod console;
mod crash_dump;
mod delete_dialog;
mod detached;
mod errors;
mod first_run;
mod folders;
mod format;
mod group_actions;
mod guest_wait;
mod icon_dialog;
mod labels;
mod library;
mod library_page;
mod logging;
mod logs_page;
mod look;
mod main_view;
mod os;
mod preferences;
mod providers;
mod recent_tabs;
mod rename_dialog;
mod report_dialog;
mod restart;
mod settings;
mod shortcuts;
mod sidebar;
mod sidebar_row;
mod snapshot_actions;
mod snapshots_page;
mod tab;
#[cfg(test)]
mod ui_tests;
mod vm_actions;
mod vm_details;
mod vm_icon;
mod vm_page;
mod widgets;
mod window;

use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale, textdomain};
use gtk::{gio, glib, prelude::*};

fn main() -> glib::ExitCode {
    look::ignore_other_themes();
    logging::init();
    init_translations();

    if let Err(error) = load_resources() {
        tracing::error!("Could not load the app's resources: {error}");
        return glib::ExitCode::FAILURE;
    }
    if !settings::schema_is_installed() {
        tracing::error!(
            "The settings schema {} is not installed. To run without installing, use `meson devenv`.",
            config::APP_ID
        );
        return glib::ExitCode::FAILURE;
    }

    virtual_commando_libvirt::keep_past_in(glib::user_state_dir().join("virtual-commando/vms"));
    let app = application::VcApplication::new();
    let code = app.run();
    logging::end(app.ended_by());
    code
}

/// Falls back to untranslated text if anything goes wrong.
fn init_translations() {
    // SAFETY: called at the start of main, before any other thread exists.
    #[allow(unsafe_code)]
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }
    let result = bindtextdomain(config::GETTEXT_PACKAGE, config::LOCALE_DIR)
        .and_then(|_| bind_textdomain_codeset(config::GETTEXT_PACKAGE, "UTF-8"))
        .and_then(|_| textdomain(config::GETTEXT_PACKAGE));
    if let Err(error) = result {
        tracing::warn!("Translations are not available: {error}");
    }
}

fn load_resources() -> Result<(), glib::Error> {
    let path = config::resource_file();
    tracing::debug!("Loading resources from {}", path.display());
    gio::resources_register(&gio::Resource::load(path)?);
    Ok(())
}
