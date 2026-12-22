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
#[cfg(feature = "test-support")]
pub mod test_support;
mod uri;

pub use auth::AuthBroker;
pub use capabilities::{Capabilities, HotPlug, SnapshotSupport};
pub use console::{ConsoleKind, ConsoleSource, OpenFd};
pub use error::{ErrorDetail, ErrorKind, FixIt, VcError};
pub use files::{DeletePlan, KeepReason, VmFile, VmFileKind};
pub use model::{
    AddressSource, AppMetadata, Autostart, CpuTime, GuestAddresses, HostInfo, ModelUpdate,
    ObjectKind, PoolUsage, PowerAction, ProviderData, Usage, VmId, VmState, VmSummary,
};
pub use name::{MAX_NAME_LENGTH, NameProblem, check_vm_name, real_vm_name};
pub use provider::{BoxFuture, Connection, Provider, ProviderId};
pub use registry::ProviderRegistry;
pub use uri::Uri;
