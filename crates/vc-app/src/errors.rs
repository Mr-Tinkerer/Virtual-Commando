// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Tells the user about an error, and offers to fix it (doc 03, section 5).

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::{ErrorKind, FixIt, VcError};

use crate::library::VcVm;
use crate::logging::steps::{self, N_, Step};
use crate::logging::{self, view};
use crate::{config, logs_page, providers};

/// How many steps to show.
const STEPS: usize = 3;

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

/// The provider's own text, and what the user did before it. It is closed at
/// first, because the summary has to be enough for most people.
fn details(dialog: &adw::AlertDialog, parent: &gtk::Widget, error: &VcError) -> gtk::Expander {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 9);
    if let Some(detail) = error.detail() {
        let text = gtk::Label::builder()
            .label(&detail.message)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .selectable(true)
            // Selecting it at once would look like a mistake.
            .can_focus(false)
            .css_classes(["card", "notes", "monospace", "caption"])
            .build();
        content.append(&text);
    }
    let step = steps::current_step();
    let before = step.map(|step| last_steps(step.step)).unwrap_or_default();
    if !before.is_empty() {
        let heading = gtk::Label::builder()
            .label(gettext("What you did before"))
            .xalign(0.0)
            .css_classes(["caption-heading"])
            .build();
        content.append(&heading);
        let text = gtk::Label::builder()
            .label(before.join("\n"))
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .css_classes(["caption"])
            .build();
        content.append(&text);
    }

    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(240)
        .child(&content)
        .build();
    let buttons = adw::WrapBox::builder()
        .child_spacing(6)
        .line_spacing(6)
        .build();
    let copy = gtk::Button::with_mnemonic(&gettext("_Copy Details"));
    let text = format!(
        "{}\nVirtual Commando {}",
        error.full_text(),
        config::VERSION
    );
    copy.connect_clicked(move |copy| copy.clipboard().set_text(&text));
    buttons.append(&copy);
    let logs = gtk::Button::with_mnemonic(&gettext("Show in _Logs"));
    let step = step.map_or(0, |step| step.step);
    logs.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        parent,
        move |_| {
            dialog.close();
            // Another dialog would cover the page.
            if let Some(other) = parent.ancestor(adw::Dialog::static_type()) {
                let _ = other.downcast::<adw::Dialog>().map(|other| other.close());
            }
            let _ = parent.activate_action("win.show-step", Some(&step.to_variant()));
        }
    ));
    buttons.append(&logs);
    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(9)
        .margin_top(6)
        .build();
    all.append(&scrolled);
    all.append(&buttons);
    gtk::Expander::builder()
        .label(gettext("_Details"))
        .use_underline(true)
        .child(&all)
        .build()
}

/// The last ones up to `step`, each in one line.
fn last_steps(step: u64) -> Vec<String> {
    let records = logging::log().since(0);
    let records: Vec<_> = records.into_iter().map(|(_, record)| record).collect();
    let line = |row: view::Row| {
        let record = &row.record;
        let time = view::local_time(record.time, "%H:%M:%S");
        let text = logs_page::step_text(record);
        match record.field("vm") {
            Some(vm) => format!("{time}  {text} · {vm}"),
            None => format!("{time}  {text}"),
        }
    };
    let steps = view::steps_until(&records, step, STEPS);
    steps.into_iter().map(line).collect()
}

/// For the log: what the user reads, so that a wrong explanation can be seen
/// there, and what the provider said.
fn shown_text(error: &VcError) -> String {
    let fix = error.fix().map(|fix| fix.text.clone());
    let detail = error.detail().map(|_| error.log_text());
    let lines = [Some(error.summary().to_owned()), fix, detail];
    lines.into_iter().flatten().collect::<Vec<_>>().join("\n")
}

fn show_dialog(parent: &gtk::Widget, heading: &str, error: &VcError, vm: Option<&VcVm>) {
    if error.kind() == ErrorKind::Cancelled {
        return;
    }
    // This makes the step a failed one.
    tracing::error!(heading, "error shown\n{}", shown_text(error));
    let mut body = error.summary().to_owned();
    if let Some(fix) = error.fix() {
        body = format!("{body}\n\n{}", fix.text);
    }
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .build();
    dialog.set_extra_child(Some(&details(&dialog, parent, error)));
    dialog.add_response("close", &gettext("_Close"));
    // The last one is on top in a narrow dialog.
    match (error.fix(), vm) {
        (Some(FixIt { page: None, id, .. }), _) => {
            dialog.add_response("fix", &gettext("_Fix…"));
            let (id, parent) = (*id, parent.clone());
            dialog.connect_response(Some("fix"), move |_, _| {
                let parent = parent.clone();
                Step::new("fix", N_("Fix a problem")).target(id).run(|| {
                    steps::spawn(async move {
                        providers::run_fix(&parent, id).await;
                    });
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
