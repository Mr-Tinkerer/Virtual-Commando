// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The provider contract and everything that works the same for every
//! hypervisor (doc 04, section 3). It must not depend on libvirt or GTK.

pub mod auth;
mod capabilities;
mod console;
mod error;
pub mod job;
mod model;
mod provider;
mod registry;
#[cfg(feature = "test-support")]
pub mod test_support;
mod uri;

pub use auth::AuthBroker;
pub use capabilities::{Capabilities, HotPlug, SnapshotSupport};
pub use console::{ConsoleKind, ConsoleSource, OpenFd};
pub use error::{ErrorDetail, ErrorKind, FixIt, VcError};
pub use model::{
    CpuTime, HostInfo, ModelUpdate, ObjectKind, PoolUsage, PowerAction, ProviderData, Usage, VmId,
    VmState, VmSummary,
};
pub use provider::{BoxFuture, Connection, Provider, ProviderId};
pub use registry::ProviderRegistry;
pub use uri::Uri;
