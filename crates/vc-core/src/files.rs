// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What belongs to a VM besides its definition.

/// What deleting a VM can remove, see `Connection::delete_plan`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeletePlan {
    pub files: Vec<VmFile>,
    /// These always go with the VM.
    pub snapshots: u32,
}

/// Something on the host that a VM uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmFile {
    pub kind: VmFileKind,
    /// Its path on the host. Empty when only the provider knows it. With a `/`
    /// at the end, it is a folder that goes with everything in it.
    pub path: String,
    /// The space it takes up, in bytes, if the host can tell.
    pub size: Option<u64>,
    /// Why it is better to keep it.
    pub keep: Option<KeepReason>,
    /// The path of another file in the plan that this one only stores the
    /// differences to. That one must stay as long as this one does.
    pub backing: Option<String>,
}

impl VmFile {
    /// Whether the provider can delete it at all.
    pub fn can_delete(&self) -> bool {
        !matches!(
            self.keep,
            Some(KeepReason::OutOfReach | KeepReason::Missing)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VmFileKind {
    /// With its name in the VM, such as `vda`.
    Disk(String),
    /// Another image of the disk with this name: one below it, or one of a
    /// snapshot.
    Image(String),
    /// What was in the memory when a snapshot was taken.
    SnapshotMemory,
    /// The settings of the UEFI firmware.
    Nvram,
    TpmState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeepReason {
    /// Another VM with this name has it too.
    UsedBy(String),
    /// This file only stores the differences to it, and breaks without it.
    BackingFileOf(String),
    /// The VM's own images are based on it, but nothing says that it was made
    /// for this VM alone.
    BaseImage,
    /// It belongs to a disk that only the snapshots still have. The user may
    /// have removed it from the VM to keep it.
    RemovedDisk,
    /// It is marked as shared with other VMs.
    Shareable,
    /// It is a disk or partition of the host, and not a file.
    HostDisk,
    /// The provider could not find out whether the VM with this name, or the
    /// file with this path, needs it.
    Unchecked(String),
    /// The provider could not find out whether a file in this storage pool or
    /// folder needs it.
    UncheckedFiles(String),
    /// It is a folder with this in it, which is something else. `None` if the
    /// provider could not find out what is in it.
    OtherContents(Option<String>),
    /// It is not there any more.
    Missing,
    /// The provider cannot delete it, such as a network disk.
    OutOfReach,
}

/// The new names of a VM and its files. The files with the internal name of the
/// VM until now follow by themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewName {
    /// The internal name, or the one until now if only files change.
    pub name: String,
    /// What the files are named after.
    pub file_name: String,
    /// The paths of other files that change too.
    pub files: Vec<String>,
    /// The paths of files that do not change.
    pub keep: Vec<String>,
}

impl NewName {
    /// The VM and the files that follow it.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            file_name: name.into(),
            files: Vec::new(),
            keep: Vec::new(),
        }
    }

    pub fn applies_to(&self, file: &RenameFile) -> bool {
        self.files.contains(&file.from) || (file.follows && !self.keep.contains(&file.from))
    }
}

/// A file that can get a new name together with its VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameFile {
    pub from: String,
    pub to: String,
    /// It has the name of the VM until now.
    pub follows: bool,
}
