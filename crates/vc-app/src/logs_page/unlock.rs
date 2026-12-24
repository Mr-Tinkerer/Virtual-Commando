// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Puts QEMU's own logs in place of their placeholders, in the files of all
//! sessions at once (planning/07-logging.md, section 7).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use virtual_commando_core::{ErrorDetail, ErrorKind, Time, VcError};
use virtual_commando_libvirt::qemu_log;

use crate::errors;
use crate::logging::{self, Found, Record, Unlocked};

/// The placeholders among `records`.
pub fn locked(records: &[Arc<Record>]) -> usize {
    records
        .iter()
        .filter(|record| logging::is_locked(record))
        .count()
}

/// Asks for the administrator's password once. Returns whether the logs
/// changed. Says so if it did not work.
pub async fn unlock_all(parent: &gtk::Widget) -> bool {
    let unlocked = match unlock().await {
        Ok(unlocked) => unlocked,
        Err(error) => {
            let heading = gettext("Could Not Unlock QEMU's Logs");
            errors::show_with_heading(parent, &heading, &error);
            return false;
        }
    };
    let Unlocked {
        text,
        gone,
        still_locked,
    } = unlocked;
    tracing::info!(text, gone, still_locked, "QEMU's logs unlocked");
    let message = if text > 0 {
        let count = u32::try_from(text).unwrap_or(u32::MAX);
        // Translators: {} is a number.
        ngettext("Unlocked {} QEMU log", "Unlocked {} QEMU logs", count)
            .replace("{}", &text.to_string())
    } else if gone > 0 {
        gettext("QEMU's logs no longer have this")
    } else {
        gettext("There was nothing to unlock")
    };
    let _ = parent.activate_action("win.toast", Some(&message.to_variant()));
    text + gone > 0
}

async fn unlock() -> Result<Unlocked, VcError> {
    let vms = blocking(names).await?;
    let asked: HashSet<String> = vms.iter().cloned().collect();
    let logs = qemu_log::read_as_admin(vms).await?;
    blocking(move || logging::log().unlock(Arc::new(move |record| find(record, &asked, &logs))))
        .await?
        .map_err(|error| failed(error.to_string()))
}

/// A thread for what waits for the disk.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, VcError> {
    let result = gio::spawn_blocking(work).await;
    result.map_err(|_| failed("panic".into()))
}

fn failed(message: String) -> VcError {
    let text = gettext("The log files could not be changed.");
    VcError::new(ErrorKind::Failed, text).with_detail(ErrorDetail {
        message,
        source: "file".into(),
        code: String::new(),
    })
}

/// What the VM was called when it was logged, as in the name of QEMU's file.
fn name_of(record: &Record) -> Option<&str> {
    record.field("file")?.strip_suffix(".log")
}

/// The VMs of every placeholder in every session.
fn names() -> Vec<String> {
    let mut records: Vec<Arc<Record>> = Vec::new();
    records.extend(super::read_this().records);
    for run in logging::runs(&logging::folder()).unwrap_or_default() {
        records.extend(super::read(&run.path).unwrap_or_default());
    }
    let names: HashSet<String> = records
        .iter()
        .filter(|record| logging::is_locked(record))
        .filter_map(|record| name_of(record).map(Into::into))
        .collect();
    names.into_iter().collect()
}

fn find(record: &Record, asked: &HashSet<String>, logs: &HashMap<String, String>) -> Found {
    let time = |key| record.field(key).and_then(Time::parse);
    let name = name_of(record).filter(|name| asked.contains(*name));
    let (Some(name), Some(to)) = (name, time("to")) else {
        // It was added after the question.
        return Found::NotRead;
    };
    let lines = logs
        .get(name)
        .and_then(|log| qemu_log::part(log, time("from"), to));
    lines.map_or(Found::Gone, Found::Text)
}

/// All of one log.
pub fn show_text(parent: &impl IsA<gtk::Widget>, vm: &str, lines: &[String]) {
    let text = gtk::TextView::builder()
        .editable(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .build();
    text.buffer().set_text(&lines.join("\n"));
    text.update_property(&[gtk::accessible::Property::Label(&gettext("QEMU log"))]);
    let scrolled = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .child(&text)
        .build();
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text(gettext("Copy"))
        .build();
    let lines = lines.join("\n");
    copy.connect_clicked(move |copy| copy.clipboard().set_text(&lines));
    let header = adw::HeaderBar::new();
    header.pack_start(&copy);
    let view = adw::ToolbarView::builder().content(&scrolled).build();
    view.add_top_bar(&header);
    let title = gettext("QEMU log of {}").replace("{}", vm);
    adw::Dialog::builder()
        .title(title)
        .content_width(900)
        .content_height(600)
        .child(&view)
        .build()
        .present(Some(parent));
    text.connect_map(|text| {
        // The reason is at the end.
        let text = text.clone();
        glib::idle_add_local_once(move || {
            let buffer = text.buffer();
            let end = buffer.create_mark(None, &buffer.end_iter(), false);
            text.scroll_mark_onscreen(&end);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_placeholder_gets_its_own_part() {
        let log = "2026-12-24 10:00:00.000+0000: starting up libvirt version: 12.0.0\nbad disk\n";
        let logs = HashMap::from([("my vm".to_owned(), log.to_owned())]);
        let asked: HashSet<String> = ["my vm".into(), "other".into()].into();
        let find = |file: &str| {
            let line = format!(
                "2026-12-24T10:00:01.000Z INFO  - qemu: log locked vm=new file=\"{file}\" \
                 to=2026-12-24T10:00:01.000Z"
            );
            find(&Record::parse_line(&line).unwrap(), &asked, &logs)
        };
        // The VM has another name now, but not QEMU's file.
        assert!(matches!(find("my vm.log"), Found::Text(lines) if lines[1] == "bad disk"));
        assert!(matches!(find("other.log"), Found::Gone));
        assert!(matches!(find("later.log"), Found::NotRead));
    }
}
