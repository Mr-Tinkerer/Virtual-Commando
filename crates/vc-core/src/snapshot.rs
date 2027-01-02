// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use crate::{BoxFuture, Time, VcError, VmId, VmState};

/// A state of a VM that it can go back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// Unique among those of the VM. Everything that is done with the snapshot
    /// needs this, but the user sees the title.
    pub name: String,
    /// What the user calls it. The same as the name if that is all there is.
    pub title: String,
    pub description: Option<String>,
    /// The one that the VM was based on when it was taken. `None` for the first
    /// one.
    pub parent: Option<String>,
    pub created: Option<Time>,
    /// What the VM did when it was taken, and does again after going back.
    pub state: Option<VmState>,
    /// Whether it has the memory of the VM, and not only its disks.
    pub has_memory: bool,
    /// Whether it is in files of its own instead of the disk images.
    pub is_external: bool,
    /// Whether the VM is based on this one right now. Only one of them is.
    pub is_current: bool,
    /// What the saved memory takes up, if that is known. What the disks take up
    /// for it is not, because they share their data.
    pub memory_size: Option<u64>,
}

/// Where a snapshot keeps what it saves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnapshotKind {
    /// In new files. The disks stay as they are, and what the VM writes from
    /// then on goes to other new files.
    #[default]
    External,
    /// In the disk images themselves.
    Internal,
}

/// A new snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSnapshot {
    /// The provider makes a name out of it.
    pub title: String,
    pub description: Option<String>,
    pub kind: SnapshotKind,
    /// Whether the memory of the VM goes in there too. Means nothing while the
    /// VM is off.
    pub with_memory: bool,
}

/// Which kinds of snapshots a VM can have now. The texts say why not, in plain
/// words, and are `None` for the kinds that it can have.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotChoices {
    pub no_external: Option<String>,
    pub no_internal: Option<String>,
}

impl SnapshotChoices {
    pub fn why_not(&self, kind: SnapshotKind) -> Option<&str> {
        match kind {
            SnapshotKind::External => self.no_external.as_deref(),
            SnapshotKind::Internal => self.no_internal.as_deref(),
        }
    }

    /// The best one, if there is any.
    pub fn preferred(&self) -> Option<SnapshotKind> {
        let kinds = [SnapshotKind::External, SnapshotKind::Internal];
        kinds.into_iter().find(|kind| self.why_not(*kind).is_none())
    }
}

/// Whether the snapshot called `name` can be deleted while those that are based
/// on it stay. `all` has every snapshot of the VM.
///
/// What is in the files of an external one has to go into the files of the next
/// one. So there can only be a single next one, and the VM has to use it.
pub fn can_delete_alone(all: &[Snapshot], name: &str) -> bool {
    let find = |name: &str| all.iter().find(|snapshot| snapshot.name == name);
    if !find(name).is_some_and(|snapshot| snapshot.is_external) {
        return true;
    }
    let mut children = all
        .iter()
        .filter(|snapshot| snapshot.parent.as_deref() == Some(name));
    let (Some(child), other) = (children.next(), children.next()) else {
        return true;
    };
    let current = all.iter().find(|snapshot| snapshot.is_current);
    let mut path = std::iter::successors(current, |snapshot| find(snapshot.parent.as_deref()?));
    other.is_none() && path.any(|snapshot| snapshot.name == child.name)
}

/// What a connection can do with snapshots. The same rules as for `Connection`
/// apply: work starts when the method is called, and never blocks the caller.
///
/// There are no updates for what another program does with snapshots, so the UI
/// asks again while it shows them.
pub trait SnapshotOps: Send + Sync {
    /// Each one comes after its parent.
    fn list(&self, vm: &VmId) -> BoxFuture<'static, Result<Vec<Snapshot>, VcError>>;

    /// Reads what `take` can do now.
    fn choices(&self, vm: &VmId) -> BoxFuture<'static, Result<SnapshotChoices, VcError>>;

    /// Takes one. It becomes the current one, below the one that was. Returns
    /// its name. Fails with `Conflict` if the title is taken.
    fn take(&self, vm: &VmId, new: NewSnapshot) -> BoxFuture<'static, Result<String, VcError>>;

    /// Goes back to one, and loses the state that the VM is in now. What the
    /// app remembers about the VM stays, such as its folder.
    fn revert(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<(), VcError>>;

    /// Reads how much of `take` or `revert` is done, as a number between 0 and
    /// 1, or `None` if nobody knows. There are no events for this, so the UI asks
    /// again while it shows it.
    fn progress(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<f64>, VcError>>;

    /// Deletes one. Those below it move up to its parent, which needs
    /// `can_delete_alone`, or go too, if `with_children` is set. The VM stays as
    /// it is.
    fn delete(
        &self,
        vm: &VmId,
        name: &str,
        with_children: bool,
    ) -> BoxFuture<'static, Result<(), VcError>>;

    /// Its definition in the provider's own format, without passwords.
    fn raw_config(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<String, VcError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_of_a_snapshot_need_a_single_heir() {
        let all = |is_external, current: &str| -> Vec<Snapshot> {
            [("a", ""), ("b", "a"), ("c", "b"), ("d", "b"), ("e", "d")]
                .map(|(name, parent)| Snapshot {
                    name: name.into(),
                    title: name.into(),
                    description: None,
                    parent: Some(parent.to_owned()).filter(|parent| !parent.is_empty()),
                    created: None,
                    state: Some(VmState::Off),
                    has_memory: false,
                    is_external,
                    is_current: name == current,
                    memory_size: None,
                })
                .into()
        };
        let alone = |all: Vec<Snapshot>| -> String {
            let names = ["a", "b", "c", "d", "e"].into_iter();
            names.filter(|name| can_delete_alone(&all, name)).collect()
        };
        assert_eq!(alone(all(false, "c")), "abcde");
        assert_eq!(alone(all(true, "e")), "acde");
        // The VM does not use what comes after `d`.
        assert_eq!(alone(all(true, "c")), "ace");
        assert_eq!(alone(all(true, "a")), "ce");
        assert_eq!(alone(all(true, "")), "ce");
    }

    #[test]
    fn new_files_are_the_first_choice() {
        let why = || Some("because".to_owned());
        let preferred = |no_external, no_internal| {
            let choices = SnapshotChoices {
                no_external,
                no_internal,
            };
            choices.preferred()
        };
        assert_eq!(preferred(None, None), Some(SnapshotKind::External));
        assert_eq!(preferred(why(), None), Some(SnapshotKind::Internal));
        assert_eq!(preferred(why(), why()), None);
    }
}
