// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Tells the user about an error, and offers to fix it (doc 03, section 5).

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::{ErrorKind, VcError};

use crate::providers;

/// Does nothing when the user cancelled it, because they know.
pub fn show(parent: &impl IsA<gtk::Widget>, error: &VcError) {
    show_with_heading(parent, &gettext("Something Went Wrong"), error);
}

/// `heading` says what did not work.
pub fn show_with_heading(parent: &impl IsA<gtk::Widget>, heading: &str, error: &VcError) {
    if error.kind() == ErrorKind::Cancelled {
        return;
    }
    tracing::warn!("Showing an error: {}", error.full_text());
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(error.summary())
        .build();
    if let Some(detail) = error.detail() {
        let text = gtk::Label::builder()
            .label(&detail.message)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            // Selecting it at once would look like a mistake.
            .can_focus(false)
            .css_classes(["card", "notes", "monospace", "caption"])
            .build();
        dialog.set_extra_child(Some(&text));
    }
    if let Some(fix) = error.fix() {
        dialog.set_body(&format!("{}\n\n{}", error.summary(), fix.text));
    }
    dialog.add_response("copy", &gettext("_Copy Details"));
    if let Some(fix) = error.fix() {
        dialog.add_response("fix", &gettext("_Fix…"));
        dialog.set_response_appearance("fix", adw::ResponseAppearance::Suggested);
        let id = fix.id;
        let parent = parent.as_ref().clone();
        dialog.connect_response(Some("fix"), move |_, _| {
            let parent = parent.clone();
            glib::spawn_future_local(async move {
                providers::run_fix(&parent, id).await;
            });
        });
    }
    dialog.add_response("close", &gettext("_Close"));
    dialog.set_close_response("close");
    dialog.set_default_response(Some("close"));
    let details = error.full_text();
    let clipboard = parent.as_ref().clipboard();
    dialog.connect_response(Some("copy"), move |_, _| clipboard.set_text(&details));
    dialog.present(Some(parent));
}
