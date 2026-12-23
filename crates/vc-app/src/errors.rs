// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Tells the user about an error, and offers to fix it (doc 03, section 5).

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::{ErrorKind, FixIt, VcError};

use crate::library::VcVm;
use crate::providers;

/// Does nothing when the user cancelled it, because they know.
pub fn show(parent: &impl IsA<gtk::Widget>, error: &VcError) {
    show_with_heading(parent, &gettext("Something Went Wrong"), error);
}

/// `heading` says what did not work.
pub fn show_with_heading(parent: &impl IsA<gtk::Widget>, heading: &str, error: &VcError) {
    show_dialog(parent.as_ref(), heading, error, None);
}

/// With a button to the settings of `vm` if the user can fix it there.
pub fn show_for_vm(parent: &impl IsA<gtk::Widget>, vm: &VcVm, heading: &str, error: &VcError) {
    show_dialog(parent.as_ref(), heading, error, Some(vm));
}

/// The provider's own text. It is closed at first, because the summary has to
/// be enough for most people.
fn details(message: &str) -> gtk::Expander {
    let text = gtk::Label::builder()
        .label(message)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .selectable(true)
        // Selecting it at once would look like a mistake.
        .can_focus(false)
        .css_classes(["card", "notes", "monospace", "caption"])
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(240)
        .margin_top(6)
        .child(&text)
        .build();
    gtk::Expander::builder()
        .label(gettext("_Details"))
        .use_underline(true)
        .child(&scrolled)
        .build()
}

fn show_dialog(parent: &gtk::Widget, heading: &str, error: &VcError, vm: Option<&VcVm>) {
    if error.kind() == ErrorKind::Cancelled {
        return;
    }
    tracing::warn!("Showing an error: {}", error.full_text());
    let mut body = error.summary().to_owned();
    if let Some(fix) = error.fix() {
        body = format!("{body}\n\n{}", fix.text);
    }
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .build();
    if let Some(detail) = error.detail() {
        dialog.set_extra_child(Some(&details(&detail.message)));
        dialog.add_response("copy", &gettext("_Copy Details"));
        let details = error.full_text();
        let clipboard = parent.clipboard();
        dialog.connect_response(Some("copy"), move |_, _| clipboard.set_text(&details));
    }
    dialog.add_response("close", &gettext("_Close"));
    // The last one is on top in a narrow dialog.
    match (error.fix(), vm) {
        (Some(FixIt { page: None, id, .. }), _) => {
            dialog.add_response("fix", &gettext("_Fix…"));
            let (id, parent) = (*id, parent.clone());
            dialog.connect_response(Some("fix"), move |_, _| {
                let parent = parent.clone();
                glib::spawn_future_local(async move {
                    providers::run_fix(&parent, id).await;
                });
            });
        }
        (
            Some(FixIt {
                page: Some(page), ..
            }),
            Some(vm),
        ) => {
            dialog.add_response("fix", &gettext("_Open Settings"));
            let (page, parent, vm) = (page.clone(), parent.clone(), vm.clone());
            dialog.connect_response(Some("fix"), move |_, _| {
                let provider = vm.connection().and_then(|connection| connection.provider());
                if let Some(ui) = provider.and_then(|provider| providers::ui(provider.provider())) {
                    ui.edit_settings(&parent, &vm, Some(&page));
                }
            });
        }
        _ => {}
    }
    if dialog.has_response("fix") {
        dialog.set_response_appearance("fix", adw::ResponseAppearance::Suggested);
    }
    dialog.set_close_response("close");
    dialog.set_default_response(Some("close"));
    dialog.present(Some(parent));
}
