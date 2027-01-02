// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The provider contract and everything that works the same for every
//! hypervisor (doc 04, section 3). It must not depend on libvirt or GTK.

pub mod auth;
mod capabilities;
mod console;
mod error;
mod files;
pub mod job;
mod model;
mod name;
mod provider;
mod registry;
mod screenshot;
mod snapshot;
#[cfg(feature = "test-support")]
pub mod test_support;
mod time;
mod uri;

pub use auth::AuthBroker;
pub use capabilities::{Capabilities, HotPlug, SnapshotSupport};
pub use console::{ConsoleKind, ConsoleLogin, ConsoleSource, OpenFd};
pub use error::{ErrorDetail, ErrorKind, FixIt, VcError};
pub use files::{DeletePlan, KeepReason, NewName, RenameFile, VmFile, VmFileKind};
pub use model::{
    AddressSource, AppMetadata, Autostart, CpuTime, DeviceActivity, GuestAddresses, HostInfo,
    ModelUpdate, ObjectKind, PoolUsage, PowerAction, ProviderData, Usage, VmId, VmState, VmSummary,
};
pub use name::{
    MAX_NAME_LENGTH, NameProblem, check_display_name, free_internal_name, free_name, internal_name,
    is_internal_name, names_match, renamed_file, snapshot_name,
};
pub use provider::{BoxFuture, Connection, Provider, ProviderId};
pub use registry::ProviderRegistry;
pub use screenshot::Screenshot;
pub use snapshot::{
    NewSnapshot, Snapshot, SnapshotChoices, SnapshotKind, SnapshotOps, can_delete_alone,
};
pub use time::Time;
pub use uri::Uri;
