// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use crate::VcError;

/// Identifies a VM within its connection, even after a rename. What is in it
/// is up to the provider: libvirt uses the UUID.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VmId(Arc<str>);

impl VmId {
    pub fn new(id: impl Into<Arc<str>>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VmId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VmState {
    Running,
    Paused,
    /// The guest put itself to sleep.
    Asleep,
    ShuttingDown,
    Off,
    Crashed,
    /// The provider reported something this version does not know.
    Unknown,
}

impl VmState {
    /// Whether the VM currently exists as a process on the host.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Running | Self::Paused | Self::Asleep | Self::ShuttingDown
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerAction {
    /// Also restores the VM when it has a saved state.
    Start,
    /// Asks the guest to shut down.
    ShutDown,
    /// Asks the guest to restart.
    Reboot,
    /// Like pulling the plug.
    ForceOff,
    /// Like pressing the reset button.
    ForceReset,
    Pause,
    Resume,
    /// Saves the memory to disk and turns the VM off.
    Save,
    DiscardSavedState,
}

impl PowerAction {
    pub const ALL: [Self; 9] = [
        Self::Start,
        Self::ShutDown,
        Self::Reboot,
        Self::ForceOff,
        Self::ForceReset,
        Self::Pause,
        Self::Resume,
        Self::Save,
        Self::DiscardSavedState,
    ];
}

/// The provider's own data about a VM. Only that provider's crate and UI know
/// which type is in it.
#[derive(Clone)]
pub struct ProviderData(Arc<dyn Any + Send + Sync>);

impl ProviderData {
    pub fn new<T: Any + Send + Sync>(data: Arc<T>) -> Self {
        Self(data)
    }

    pub fn get<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }
}

impl fmt::Debug for ProviderData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProviderData")
    }
}

/// Everything the generic UI shows about a VM.
#[derive(Clone, Debug)]
pub struct VmSummary {
    pub id: VmId,
    pub name: String,
    /// The free-text title, when the VM has one.
    pub title: Option<String>,
    pub state: VmState,
    /// The libosinfo ID of the guest OS, such as `http://fedoraproject.org/fedora/44`.
    pub os: Option<String>,
    /// Whether it is still there after it stops.
    pub persistent: bool,
    pub autostart: bool,
    pub has_saved_state: bool,
    pub agent_connected: bool,
    pub data: ProviderData,
}

impl VmSummary {
    pub fn display_name(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }
}

/// Objects other than VMs that only some providers have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    Network,
    StoragePool,
    HostDevice,
    Secret,
}

/// One message in a connection's update stream.
#[derive(Clone, Debug)]
pub enum ModelUpdate {
    Added(VmSummary),
    Changed(VmSummary),
    Removed(VmId),
    /// Something about these objects changed, so pages showing them should
    /// read them again.
    ObjectsChanged(ObjectKind),
    /// The full list has been sent. Comes once after connecting and once after
    /// every reconnect.
    Synced,
    /// The VMs keep their last known state until `Connection::reconnect` works.
    ConnectionLost(VcError),
}
