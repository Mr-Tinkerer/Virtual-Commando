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
    /// Its path on the host. Empty when only the provider knows it.
    pub path: String,
    /// The space it takes up, in bytes, if the host can tell.
    pub size: Option<u64>,
    /// Why it is better to keep it.
    pub keep: Option<KeepReason>,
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
    /// It is marked as shared with other VMs.
    Shareable,
    /// It is a disk or partition of the host, and not a file.
    HostDisk,
    /// The provider could not find out whether the VM with this name needs it.
    Unchecked(String),
    /// It is not there any more.
    Missing,
    /// The provider cannot delete it, such as a network disk.
    OutOfReach,
}

/// The new internal name of a VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewName {
    pub name: String,
    /// Also rename the files whose names have nothing to do with the old name.
    /// The others always change with it.
    pub all_files: bool,
}

/// A file that can get a new name together with its VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameFile {
    pub from: String,
    pub to: String,
    /// It has the name of the VM until now.
    pub follows: bool,
}
