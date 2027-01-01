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

/// What to call a new snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSnapshot {
    /// The provider makes a name out of it.
    pub title: String,
    pub description: Option<String>,
}

/// What a connection can do with snapshots. The same rules as for `Connection`
/// apply: work starts when the method is called, and never blocks the caller.
///
/// There are no updates for what another program does with snapshots, so the UI
/// asks again while it shows them.
pub trait SnapshotOps: Send + Sync {
    /// Each one comes after its parent.
    fn list(&self, vm: &VmId) -> BoxFuture<'static, Result<Vec<Snapshot>, VcError>>;

    /// Takes one, with the memory if the VM runs. It becomes the current one,
    /// below the one that was. Returns its name. Fails with `Conflict` if the
    /// title is taken.
    fn take(&self, vm: &VmId, new: NewSnapshot) -> BoxFuture<'static, Result<String, VcError>>;

    /// Goes back to one, and loses the state that the VM is in now. What the
    /// app remembers about the VM stays, such as its folder.
    fn revert(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<(), VcError>>;

    /// Deletes one. Those below it move up to its parent, or go too, if
    /// `with_children` is set. The VM stays as it is.
    fn delete(
        &self,
        vm: &VmId,
        name: &str,
        with_children: bool,
    ) -> BoxFuture<'static, Result<(), VcError>>;

    /// Its definition in the provider's own format, without passwords.
    fn raw_config(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<String, VcError>>;
}
