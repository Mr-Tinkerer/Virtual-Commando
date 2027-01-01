// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The snapshots of a VM. There are no events for them, so whoever shows them
//! reads them again from time to time.

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;

use gtk::subclass::prelude::*;
use gtk::{gdk, glib, prelude::*};
use virtual_commando_core::{Connection, Snapshot, Time, VcError};

use super::{ConnectionState, VcVm, pictures};

/// A snapshot that is gone for the user, who can still take that back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deletion {
    pub name: String,
    pub title: String,
    pub with_children: bool,
}

/// The names of those that are based on the one called `name`, however far.
pub fn below<'a>(snapshots: &'a [Snapshot], name: &str) -> Vec<&'a str> {
    let mut family = HashSet::from([name]);
    let mut found = Vec::new();
    // Parents come first.
    for snapshot in snapshots {
        let is_below = snapshot
            .parent
            .as_deref()
            .is_some_and(|parent| family.contains(parent));
        if is_below && family.insert(&snapshot.name) {
            found.push(snapshot.name.as_str());
        }
    }
    found
}

/// What is left after the deletion.
fn without(snapshots: &[Snapshot], deletion: &Deletion) -> Vec<Snapshot> {
    let name = deletion.name.as_str();
    let Some(deleted) = snapshots.iter().find(|snapshot| snapshot.name == name) else {
        return snapshots.to_vec();
    };
    let mut gone = vec![name];
    if deletion.with_children {
        gone.extend(below(snapshots, name));
    }
    let is_gone = |snapshot: &&Snapshot| gone.contains(&snapshot.name.as_str());
    let was_current = snapshots
        .iter()
        .any(|snapshot| snapshot.is_current && is_gone(&snapshot));
    let left = snapshots.iter().filter(|snapshot| !is_gone(snapshot));
    left.cloned()
        .map(|mut snapshot| {
            if snapshot.parent.as_deref() == Some(name) {
                snapshot.parent.clone_from(&deleted.parent);
            }
            if was_current {
                snapshot.is_current = Some(&snapshot.name) == deleted.parent.as_ref();
            }
            snapshot
        })
        .collect()
}

impl VcVm {
    fn open_provider(&self) -> Option<Arc<dyn Connection>> {
        let connection = self.connection()?;
        let is_open = connection.state() == ConnectionState::Connected;
        connection.provider().filter(|_| is_open)
    }

    /// Each one after its parent, without those that the user deleted just now.
    /// `None` until somebody has read them.
    pub fn snapshots(&self) -> Option<Vec<Snapshot>> {
        let imp = self.imp();
        let snapshots = imp.snapshots.borrow();
        let deletion = imp.deletion.borrow();
        snapshots.as_ref().map(|all| match &*deletion {
            Some(deletion) => without(all, deletion),
            None => all.clone(),
        })
    }

    /// The one that it is based on.
    pub fn current_snapshot(&self) -> Option<Snapshot> {
        let mut snapshots = self.snapshots()?.into_iter();
        snapshots.find(|snapshot| snapshot.is_current)
    }

    /// Why they could not be read the last time.
    pub fn snapshots_error(&self) -> Option<VcError> {
        self.imp().snapshots_error.borrow().clone()
    }

    /// Reads them in the background, unless that is happening already.
    pub fn read_snapshots(&self) {
        if self.imp().is_reading_snapshots.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = vm)]
            self,
            async move {
                vm.read_snapshots_now().await;
                vm.imp().is_reading_snapshots.set(false);
            }
        ));
    }

    /// The signal `snapshots-changed` tells if there is something new.
    pub async fn read_snapshots_now(&self) {
        let imp = self.imp();
        let Some(provider) = self.open_provider() else {
            return;
        };
        let Some(operations) = provider.snapshots() else {
            return;
        };
        let number = imp.snapshot_reads.get() + 1;
        imp.snapshot_reads.set(number);
        let result = operations.list(&self.id()).await;
        // A later one can be faster, and then this one is from before that.
        if imp.newest_snapshots.get() > number {
            return;
        }
        imp.newest_snapshots.set(number);
        let (new, error) = match result {
            Ok(snapshots) => (Some(snapshots), None),
            Err(error) => (imp.snapshots.borrow().clone(), Some(error)),
        };
        let is_new = *imp.snapshots.borrow() != new || *imp.snapshots_error.borrow() != error;
        imp.snapshots_error.replace(error);
        if !is_new {
            return;
        }
        if let (Some(connection), Some(new)) = (self.connection(), &new) {
            pictures::forget_other_snapshots(connection.uri(), &self.id(), new);
        }
        imp.snapshots.replace(new);
        self.emit_by_name::<()>("snapshots-changed", &[]);
    }

    /// Hides what `deletion` deletes, or shows it again. Nothing happens to it
    /// yet.
    pub fn hide_snapshots(&self, deletion: Option<Deletion>) {
        self.imp().deletion.replace(deletion);
        self.emit_by_name::<()>("snapshots-changed", &[]);
    }

    pub fn hidden_snapshots(&self) -> Option<Deletion> {
        self.imp().deletion.borrow().clone()
    }

    /// What was on the screen when `snapshot` was taken. The outer `None` means
    /// that nobody has loaded it yet, the inner one that there is none.
    #[allow(clippy::option_option, reason = "both mean something")]
    pub fn known_snapshot_picture(&self, snapshot: &Snapshot) -> Option<Option<gdk::Texture>> {
        let pictures = self.imp().snapshot_pictures.borrow();
        pictures.get(&picture_key(snapshot)).cloned()
    }

    pub fn load_snapshot_picture(
        &self,
        snapshot: &Snapshot,
    ) -> impl Future<Output = Option<gdk::Texture>> + use<> {
        let (vm, key) = (self.clone(), picture_key(snapshot));
        let file = self
            .connection()
            .map(|connection| pictures::load_snapshot(connection.uri(), &self.id(), snapshot));
        async move {
            let picture = match file {
                Some(file) => file.await,
                None => None,
            };
            let mut known = vm.imp().snapshot_pictures.borrow_mut();
            // Unless it was taken meanwhile.
            known.entry(key).or_insert(picture).clone()
        }
    }

    pub fn keep_snapshot_picture(&self, snapshot: &Snapshot, picture: &gdk::Texture) {
        let mut known = self.imp().snapshot_pictures.borrow_mut();
        known.insert(picture_key(snapshot), Some(picture.clone()));
        if let Some(connection) = self.connection() {
            pictures::save_snapshot(connection.uri(), &self.id(), snapshot, picture);
        }
    }
}

/// Another one can get the same name later.
pub type PictureKey = (String, Option<Time>);

fn picture_key(snapshot: &Snapshot) -> PictureKey {
    (snapshot.name.clone(), snapshot.created)
}

#[cfg(test)]
pub mod tests {
    use virtual_commando_core::VmState;

    use super::*;

    /// `name`, or `name < parent`, with a star at the end for the current one.
    pub fn snapshots(all: &[&str]) -> Vec<Snapshot> {
        let parse = |(index, text): (usize, &&str)| {
            let (text, is_current) = match text.strip_suffix('*') {
                Some(text) => (text, true),
                None => (*text, false),
            };
            let (name, parent) = match text.split_once(" < ") {
                Some((name, parent)) => (name, Some(parent.to_owned())),
                None => (text, None),
            };
            Snapshot {
                name: name.into(),
                title: name.into(),
                description: None,
                parent,
                created: Some(Time(1_790_000_000_000 + index as i64 * 3_600_000)),
                state: Some(VmState::Off),
                has_memory: false,
                is_external: false,
                is_current,
                memory_size: None,
            }
        };
        all.iter().enumerate().map(parse).collect()
    }

    #[test]
    fn a_hidden_snapshot_is_as_good_as_gone() {
        let all = snapshots(&["a", "b < a*", "c < b", "d < c", "e < a"]);
        assert_eq!(below(&all, "b"), ["c", "d"]);
        assert_eq!(below(&all, "a").len(), 4);
        assert!(below(&all, "e").is_empty());
        let left = |name: &str, with_children| {
            let deletion = Deletion {
                name: name.into(),
                title: name.into(),
                with_children,
            };
            let left = without(&all, &deletion).into_iter().map(|it| {
                let parent = it.parent.unwrap_or_default();
                let star = if it.is_current { "*" } else { "" };
                format!("{}<{parent}{star}", it.name)
            });
            left.collect::<Vec<_>>()
        };
        assert_eq!(left("b", false), ["a<*", "c<a", "d<c", "e<a"]);
        assert_eq!(left("b", true), ["a<*", "e<a"]);
        assert_eq!(left("c", true), ["a<", "b<a*", "e<a"]);
        assert_eq!(left("a", false), ["b<*", "c<b", "d<c", "e<"]);
        assert!(left("a", true).is_empty());
        assert_eq!(left("other", true).len(), 5);
    }
}
