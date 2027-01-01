// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The widgets for one row of the log.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;
use tracing::Level;

use super::VcLogsPage;
use super::unlock::show_text;
use crate::logging::view::{self, Kind, Outcome, Row};
use crate::logging::{GONE, LOCKED, Record};

/// How many of QEMU's lines to show without Show All.
const QEMU_LINES: usize = 12;

pub fn widget(page: &VcLogsPage, row: &Row) -> gtk::Widget {
    let widget = match &row.kind {
        Kind::Step { outcome, is_open } => step(page, row, *outcome, *is_open),
        Kind::Event => event(&row.record),
        Kind::Detail | Kind::Line => line(row),
        Kind::Qemu => qemu(page, &row.record),
    };
    let is_failed = matches!(
        row.kind,
        Kind::Step {
            outcome: Outcome::Failed { .. },
            ..
        }
    );
    if is_failed || row.record.level == Level::ERROR {
        widget.add_css_class("log-error");
    } else if row.record.level == Level::WARN {
        widget.add_css_class("log-warning");
    }
    widget
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(
            classes
                .iter()
                .copied()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
        .build()
}

fn time(record: &Record) -> gtk::Label {
    let text = view::local_time(record.time, "%H:%M:%S");
    let time = label(&text, &["dim-label", "monospace", "caption"]);
    time.set_tooltip_text(Some(&view::local_time(record.time, "%c")));
    time
}

/// The parts that steps and events share.
fn entry(record: &Record) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(9)
        .css_classes(["log-entry"])
        .build();
    row.append(&time(record));
    let number = record.step.map(|step| step.to_string()).unwrap_or_default();
    let number = label(&number, &["dim-label", "monospace", "caption"]);
    number.set_width_chars(4);
    number.set_xalign(1.0);
    row.append(&number);
    row
}

fn add_text(row: &gtk::Box, text: &str, record: &Record, is_step: bool) {
    let classes: &[&str] = if is_step { &["heading"] } else { &[] };
    let title = label(text, classes);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_tooltip_text(Some(text));
    row.append(&title);
    if let Some(vm) = record.field("vm").filter(|vm| !vm.is_empty()) {
        let vm = label(vm, &["pill-label"]);
        vm.set_ellipsize(gtk::pango::EllipsizeMode::End);
        vm.set_valign(gtk::Align::Center);
        row.append(&vm);
    }
}

fn add_result(row: &gtk::Box, text: &str, class: &str) {
    let result = label(text, &["caption", class]);
    result.set_hexpand(true);
    result.set_xalign(1.0);
    result.set_ellipsize(gtk::pango::EllipsizeMode::End);
    result.set_tooltip_text(Some(text));
    row.append(&result);
}

fn step(page: &VcLogsPage, row: &Row, outcome: Outcome, is_open: bool) -> gtk::Widget {
    let record = &row.record;
    let widget = entry(record);
    let arrow = gtk::Button::builder()
        .icon_name(if is_open {
            "pan-down-symbolic"
        } else {
            "pan-end-symbolic"
        })
        .tooltip_text(if is_open {
            gettext("Hide Details")
        } else {
            gettext("Show Details")
        })
        .css_classes(["flat", "circular", "log-arrow"])
        .valign(gtk::Align::Center)
        .build();
    // It takes its place even if there is nothing to open.
    if outcome == Outcome::Unknown {
        arrow.set_sensitive(false);
        arrow.set_opacity(0.0);
    }
    let clicked = row.clone();
    arrow.connect_clicked(glib::clone!(
        #[weak]
        page,
        move |_| page.toggle(&clicked)
    ));
    widget.append(&arrow);
    let icon = icon_of(record.field("action").unwrap_or_default());
    widget.append(&gtk::Image::from_icon_name(icon));
    add_text(&widget, &step_text(record), record, true);
    match outcome {
        Outcome::Unknown => {}
        Outcome::Unfinished => add_result(&widget, &gettext("Not finished"), "dim-label"),
        // Translators: {} is a time such as 0.4 s.
        Outcome::Done { ms } => {
            add_result(
                &widget,
                &gettext("Done · {}").replace("{}", &seconds(ms)),
                "success",
            );
        }
        // Translators: {} is a time such as 0.4 s.
        Outcome::Failed { ms } => {
            add_result(
                &widget,
                &gettext("Failed · {}").replace("{}", &seconds(ms)),
                "error",
            );
        }
    }
    widget.upcast()
}

#[expect(clippy::cast_precision_loss)]
fn seconds(ms: i64) -> String {
    // Translators: {} is a number of seconds.
    let text = gettext("{} s");
    text.replace("{}", &format!("{:.1}", ms as f64 / 1000.0))
}

/// The title of a step in the user's language, with what it is about.
pub fn step_text(record: &Record) -> String {
    // The log has the English text, which is the key of the translation.
    let mut text = if record.message.is_empty() {
        String::new()
    } else {
        gettext(record.message.as_str())
    };
    let field = |key| record.field(key).filter(|value: &&str| !value.is_empty());
    if let Some(target) = field("target") {
        text = format!("{text}: {target}");
    }
    if let Some(key) = field("key") {
        text = format!("{text}: {key}");
    }
    if let (Some(old), Some(new)) = (field("old"), field("new")) {
        text = format!("{text}, {old} → {new}");
    }
    if let Some(count) = field("count").and_then(|count| count.parse::<u32>().ok()) {
        // Translators: {} is a number.
        let changes = ngettext("{} change", "{} changes", count);
        text = format!("{text} ({})", changes.replace("{}", &count.to_string()));
    }
    if let Some(answer) = field("answer") {
        text = format!("{text} → {answer}");
    }
    text
}

fn icon_of(action: &str) -> &'static str {
    match action {
        "vm.start" | "vm.resume" | "vms.start" => "media-playback-start-symbolic",
        "vm.pause" => "media-playback-pause-symbolic",
        "vm.shut-down" | "vm.force-off" | "vms.shut-down" | "vms.force-off" => {
            "system-shutdown-symbolic"
        }
        "vm.reboot" | "vms.reboot" | "vm.restart" | "vm.apply-and-reboot" | "connection.open" => {
            "view-refresh-symbolic"
        }
        "vm.apply" => "object-select-symbolic",
        "vm.undo-change" | "vm.revert-changes" => "edit-undo-symbolic",
        "vm.take-snapshot" | "snapshot.take" => "camera-photo-symbolic",
        "vm.revert-to-current" | "snapshot.revert" | "snapshot.undo-delete" => "edit-undo-symbolic",
        "snapshot.delete" | "vm.delete" | "vm.remove-device" | "logs.delete" => {
            "user-trash-symbolic"
        }
        "vm.add-device" | "vm.create-disk" => "list-add-symbolic",
        "vm.rename" | "vm.notes" | "vm.change-icon" => "document-edit-symbolic",
        "vm.settings" | "app.preferences" | "app.setting" | "vm.change-setting" => {
            "preferences-system-symbolic"
        }
        "app.logs" => "text-x-generic-symbolic",
        "logs.unlock" => "changes-allow-symbolic",
        "logs.report" => "document-save-symbolic",
        "app.quit" => "application-exit-symbolic",
        _ if action.starts_with("app.open") || action.starts_with("app.close") => {
            "tab-new-symbolic"
        }
        _ if action.contains("folder") => "folder-symbolic",
        _ if action.starts_with("vm.") || action.starts_with("vms.") => "video-display-symbolic",
        _ => "input-mouse-symbolic",
    }
}

/// Something that happened by itself.
fn event(record: &Record) -> gtk::Widget {
    let row = entry(record);
    // As wide as the arrow of a step.
    row.append(&gtk::Box::builder().width_request(24).build());
    let icon = match record.level {
        Level::ERROR => "dialog-error-symbolic",
        Level::WARN => "dialog-warning-symbolic",
        _ if record.message == "started" => "computer-symbolic",
        _ if record.message == "connected" => "network-transmit-receive-symbolic",
        _ if record.message == "checked" && record.field("status") == Some("Ok") => {
            "object-select-symbolic"
        }
        _ => "dialog-information-symbolic",
    };
    row.append(&gtk::Image::from_icon_name(icon));
    let field = |key| record.field(key).unwrap_or_default();
    let (text, shown): (String, &[&str]) = match (record.area.as_str(), record.message.as_str()) {
        ("app", "started") => {
            let text = gettext("Virtual Commando {} started").replace("{}", field("version"));
            (
                text,
                &["version", "pid", "kernel", "gtk", "libadwaita", "language"],
            )
        }
        ("libvirt", "state changed") => {
            let state = |name: &str| {
                if name.is_empty() {
                    name.into()
                } else {
                    gettext(name)
                }
            };
            let text = format!("{} → {}", state(field("from")), state(field("to")));
            (text, &["from", "to"])
        }
        (_, "checked") => (field("name").into(), &["name", "status"]),
        _ => {
            let mut chars = record.message.chars();
            let first = chars.next().map(|first| first.to_uppercase().to_string());
            (first.unwrap_or_default() + chars.as_str(), &[])
        }
    };
    let more: Vec<String> = record
        .fields
        .iter()
        .filter(|(key, value)| {
            !["vm", "id"].contains(&key.as_str())
                && !shown.contains(&key.as_str())
                && !value.is_empty()
        })
        .map(|(key, value)| {
            if ["started", "checked"].contains(&record.message.as_str()) {
                value.clone()
            } else {
                format!("{key}: {value}")
            }
        })
        .collect();
    add_text(&row, &text, record, false);
    add_result(&row, &more.join(" · "), "dim-label");
    if record.lines.is_empty() {
        return row.upcast();
    }
    let all = gtk::Box::new(gtk::Orientation::Vertical, 0);
    all.append(&row);
    let lines = label(
        &record.lines.join("\n"),
        &["monospace", "caption", "log-more"],
    );
    lines.set_wrap(true);
    lines.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    all.append(&lines);
    all.upcast()
}

/// A technical line, as in the file.
fn line(row: &Row) -> gtk::Widget {
    let record = &row.record;
    let is_detail = row.kind == Kind::Detail;
    let widget = gtk::Box::builder()
        .spacing(9)
        .css_classes(if is_detail {
            ["log-line", "detail"]
        } else {
            ["log-line", "line"]
        })
        .build();
    let ms = record.time.0.rem_euclid(1000);
    let time = format!("{}.{ms:03}", view::local_time(record.time, "%H:%M:%S"));
    let add = |text: &str, width: i32| {
        let label = label(text, &["monospace", "caption", "dim-label"]);
        label.set_valign(gtk::Align::Start);
        label.set_width_chars(width);
        widget.append(&label);
    };
    add(&time, 12);
    add(record.level.as_str(), 5);
    let step = record.step;
    if !is_detail || step.is_some_and(|step| step.part.is_some()) {
        add(&step.map(|step| step.to_string()).unwrap_or_default(), 5);
    }
    let mut text = format!("{}: {}", record.area, record.text());
    for line in &record.lines {
        text.push('\n');
        text.push_str(line);
    }
    let text = label(&text, &["monospace", "caption"]);
    text.set_wrap(true);
    text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    text.set_hexpand(true);
    widget.append(&text);
    widget.upcast()
}

/// QEMU's own words, or what stands for them.
fn qemu(page: &VcLogsPage, record: &Record) -> gtk::Widget {
    let is_locked = record.message == LOCKED;
    let is_gone = record.message == GONE;
    let vm = record.field("vm").unwrap_or_default().to_owned();
    let shown = view::without_command(&record.lines);
    let shown = &shown[shown.len().saturating_sub(QEMU_LINES)..];
    let (title, subtitle) = if is_locked {
        (
            gettext("QEMU log is locked"),
            gettext("Only the administrator can read what QEMU wrote about this VM."),
        )
    } else if is_gone {
        (
            gettext("QEMU's log no longer has this"),
            gettext("Old logs are deleted by libvirt."),
        )
    } else {
        let count = u32::try_from(record.lines.len()).unwrap_or(u32::MAX);
        // Translators: The first {} is a number of lines, and the second is
        // how many there are.
        let text = ngettext("{} of {} line", "{} of {} lines", count)
            .replacen("{}", &shown.len().to_string(), 1)
            .replacen("{}", &count.to_string(), 1);
        (gettext("QEMU log"), text)
    };

    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    let title = label(&title, &["heading"]);
    title.set_wrap(true);
    texts.append(&title);
    let subtitle = label(&subtitle, &["dim-label", "caption"]);
    subtitle.set_wrap(true);
    texts.append(&subtitle);
    let header = gtk::Box::builder().spacing(9).build();
    header.append(&gtk::Image::from_icon_name(if is_locked {
        "changes-prevent-symbolic"
    } else {
        "changes-allow-symbolic"
    }));
    header.append(&texts);
    let pill = label(&vm, &["pill-label"]);
    pill.set_valign(gtk::Align::Center);
    header.append(&pill);
    if is_locked {
        let unlock = gtk::Button::builder()
            .label(gettext("_Unlock All…"))
            .use_underline(true)
            .valign(gtk::Align::Center)
            .build();
        unlock.connect_clicked(glib::clone!(
            #[weak]
            page,
            move |_| page.unlock()
        ));
        header.append(&unlock);
    } else if !is_gone {
        let all = gtk::Button::builder()
            .label(gettext("_Show All"))
            .use_underline(true)
            .valign(gtk::Align::Center)
            .build();
        let lines = record.lines.clone();
        all.connect_clicked(move |button| show_text(button, &vm, &lines));
        header.append(&all);
    }

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(9)
        .css_classes(["card", "log-qemu"])
        .build();
    card.append(&header);
    if !is_locked && !is_gone {
        let text = label(&shown.join("\n"), &["monospace", "caption"]);
        text.set_wrap(true);
        text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        card.append(&text);
    }
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["log-line"])
        .build();
    row.append(&card);
    row.upcast()
}
