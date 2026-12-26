// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What happened to the VMs lately. Kept in memory only.

use std::cell::OnceCell;

use gettextrs::gettext;
use gtk::subclass::prelude::*;
use gtk::{gio, glib, prelude::*};

use super::Status;

/// Older entries are dropped.
const LIMIT: u32 = 100;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcActivity {
        pub(super) data: OnceCell<Data>,
    }

    pub struct Data {
        pub icon: &'static str,
        pub text: String,
        pub uri: String,
        pub time: glib::DateTime,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcActivity {
        const NAME: &'static str = "VcActivity";
        type Type = super::VcActivity;
    }

    impl ObjectImpl for VcActivity {}
}

glib::wrapper! {
    /// One line under Recent Activity.
    pub struct VcActivity(ObjectSubclass<imp::VcActivity>);
}

impl VcActivity {
    fn data(&self) -> &imp::Data {
        self.imp().data.get().expect("set by ActivityLog::add()")
    }

    pub fn icon(&self) -> &'static str {
        self.data().icon
    }

    pub fn text(&self) -> &str {
        &self.data().text
    }

    /// The connection it happened on.
    pub fn uri(&self) -> &str {
        &self.data().uri
    }

    /// In the user's time zone, such as "21:02".
    pub fn time(&self) -> String {
        let time = self.data().time.format("%H:%M");
        time.map(String::from).unwrap_or_default()
    }
}

pub struct ActivityLog {
    /// Newest first.
    entries: gio::ListStore,
}

impl Default for ActivityLog {
    fn default() -> Self {
        Self {
            entries: gio::ListStore::new::<VcActivity>(),
        }
    }
}

impl ActivityLog {
    /// A list of `VcActivity`, newest first.
    pub fn entries(&self) -> &gio::ListStore {
        &self.entries
    }

    pub fn add(&self, uri: &str, icon: &'static str, text: String) {
        let Ok(time) = glib::DateTime::now_local() else {
            return;
        };
        let entry: VcActivity = glib::Object::new();
        let _ = entry.imp().data.set(imp::Data {
            icon,
            text,
            uri: uri.into(),
            time,
        });
        self.entries.insert(0, &entry);
        if self.entries.n_items() > LIMIT {
            self.entries.remove(LIMIT);
        }
    }

    pub(super) fn status_changed(&self, uri: &str, vm: &str, old: Status, new: Status) {
        let (icon, text) = match new {
            Status::Running
                if matches!(old, Status::Paused | Status::Asleep | Status::Preserved) =>
            {
                ("media-playback-start-symbolic", gettext("{vm} resumed"))
            }
            Status::Running if old == Status::Suspended => {
                ("media-playback-start-symbolic", gettext("{vm} restored"))
            }
            Status::Running => ("media-playback-start-symbolic", gettext("{vm} started")),
            Status::Paused => ("media-playback-pause-symbolic", gettext("{vm} paused")),
            Status::Asleep => (
                "media-playback-pause-symbolic",
                gettext("{vm} went to sleep"),
            ),
            Status::Suspended => ("document-save-symbolic", gettext("{vm} suspended to disk")),
            Status::Off if old == Status::Suspended => (
                "user-trash-symbolic",
                gettext("Saved state of {vm} discarded"),
            ),
            Status::Off => ("system-shutdown-symbolic", gettext("{vm} shut off")),
            Status::Crashed | Status::Preserved => {
                ("dialog-warning-symbolic", gettext("{vm} crashed"))
            }
            // The end of it is worth telling, not the start.
            Status::ShuttingDown | Status::Unknown => return,
        };
        self.add(uri, icon, text.replace("{vm}", vm));
    }
}
