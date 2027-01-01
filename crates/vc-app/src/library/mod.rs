// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The view-models: what the app knows about connections and VMs, as objects
//! that widgets can follow (doc 04, section 5.2). Only a connection's event
//! consumer writes to them.

mod activity;
mod connection;
mod history;
mod job;
mod pictures;
mod renames;
mod sampler;
mod search;
mod status;
#[cfg(test)]
mod tests;
mod tree;
mod vm;

use std::rc::Rc;

use gtk::{gio, glib, prelude::*};
use virtual_commando_core::{ProviderRegistry, Uri};

pub use activity::{ActivityLog, VcActivity};
pub use connection::{ConnectionState, VcConnection};
pub use history::{Point, SPAN};
pub use job::{JobStore, StepState, VcJob};
pub use sampler::StatsGuard;
pub use search::Query;
pub use status::Status;
pub use tree::{LibraryTree, Node, VcTreeItem, folder_key, sort_key, sort_vms};
pub use vm::{BusyGuard, VcVm, Work};

/// Everything the app shows, shared by its windows.
pub struct Library {
    registry: Rc<ProviderRegistry>,
    connections: gio::ListStore,
    activity: Rc<ActivityLog>,
    jobs: Rc<JobStore>,
}

impl Library {
    pub fn new(registry: ProviderRegistry) -> Self {
        Self {
            registry: Rc::new(registry),
            connections: gio::ListStore::new::<VcConnection>(),
            activity: Rc::default(),
            jobs: Rc::default(),
        }
    }

    /// A list of `VcConnection`.
    pub fn connections(&self) -> &gio::ListStore {
        &self.connections
    }

    pub fn activity(&self) -> &ActivityLog {
        &self.activity
    }

    pub fn jobs(&self) -> &Rc<JobStore> {
        &self.jobs
    }

    pub fn connection(&self, uri: &str) -> Option<VcConnection> {
        self.iter().find(|connection| connection.uri() == uri)
    }

    pub fn iter(&self) -> impl Iterator<Item = VcConnection> + use<> {
        items(&self.connections).into_iter()
    }

    /// Adds a connection without opening it.
    pub fn add(&self, uri: Uri) -> VcConnection {
        if let Some(connection) = self.connection(uri.as_str()) {
            return connection;
        }
        let connection =
            VcConnection::new(uri, Rc::clone(&self.registry), Rc::clone(&self.activity));
        renames::finish(&connection, &self.jobs);
        self.connections.append(&connection);
        connection
    }
}

/// Copies a list, so that it can change while going through it.
pub fn items<T: IsA<glib::Object>>(model: &impl IsA<gio::ListModel>) -> Vec<T> {
    model
        .iter::<T>()
        .map(|item| item.expect("the list does not change meanwhile"))
        .collect()
}

/// Calls `react` whenever `source` emits `signal`, until `owner` is gone. For
/// widgets that show the same object for as long as they live.
///
/// - `VcVm`: `changed`, `removed` when the host no longer has it, and
///   `stats-changed` after each measurement, see `VcConnection::watch_stats`.
/// - `VcConnection`: `changed` for its state, error and capabilities,
///   `vms-changed` for anything about its VMs, `host-changed`, and
///   `networks-changed` and `storage-changed` when the host said so.
pub fn watch<O: IsA<glib::Object>>(
    source: &impl IsA<glib::Object>,
    signal: &str,
    owner: &O,
    react: impl Fn(&O) + 'static,
) {
    let weak = owner.downgrade();
    let closure = glib::RustClosure::new_local(move |_| {
        if let Some(owner) = weak.upgrade() {
            react(&owner);
        }
        None
    });
    owner.watch_closure(&closure);
    source.connect_closure(signal, false, closure);
}

/// Makes `store` equal to `new`, changing only the part that differs, so that
/// the other rows stay as they are.
pub fn replace_items<T: IsA<glib::Object>>(store: &gio::ListStore, new: &[T]) {
    let old: Vec<T> = items(store);
    let same_start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let same_end = old[same_start..]
        .iter()
        .rev()
        .zip(new[same_start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = old.len() - same_start - same_end;
    let added = &new[same_start..new.len() - same_end];
    if removed > 0 || !added.is_empty() {
        store.splice(same_start as u32, removed as u32, added);
    }
}
