// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{ConsoleKind, Time, VcError};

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
    /// It is off, because it crashed.
    Crashed,
    /// The guest crashed, but the VM is kept on so that somebody can look at it.
    Preserved,
    /// The provider reported something this version does not know.
    Unknown,
}

impl VmState {
    /// Whether the VM currently exists as a process on the host.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Running | Self::Paused | Self::Asleep | Self::ShuttingDown | Self::Preserved
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerAction {
    /// Also restores the VM when it has a saved state.
    Start,
    /// The same, but the VM waits for `Resume`.
    StartPaused,
    /// Forgets the firmware's settings, such as its list of what to boot.
    StartWithNewNvram,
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
    pub const ALL: [Self; 11] = [
        Self::Start,
        Self::StartPaused,
        Self::StartWithNewNvram,
        Self::ShutDown,
        Self::Reboot,
        Self::ForceOff,
        Self::ForceReset,
        Self::Pause,
        Self::Resume,
        Self::Save,
        Self::DiscardSavedState,
    ];

    /// Whether it turns on a VM that is off.
    pub fn starts(self) -> bool {
        matches!(
            self,
            Self::Start | Self::StartPaused | Self::StartWithNewNvram
        )
    }
}

/// Whether a VM starts together with its host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Autostart {
    #[default]
    Never,
    /// Only the next time the host starts.
    Once,
    Always,
}

/// Something that the app remembers about a VM. `None` removes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppMetadata {
    /// The sidebar folder.
    Folder(Option<String>),
    /// The icon to use instead of the one for its OS.
    Icon(Option<String>),
    Notes(Option<String>),
}

/// The IP addresses of a running VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestAddresses {
    /// Never empty. The most useful one comes first.
    pub addresses: Vec<IpAddr>,
    pub source: AddressSource,
}

/// How the host knows an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressSource {
    GuestAgent,
    /// The host's own DHCP server gave it out.
    DhcpLease,
    /// The host has seen it on the network, and it may be old.
    HostArp,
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
    /// Is different each time that the VM starts, until libvirt itself restarts:
    /// then the numbers can repeat. `None` while it is off.
    pub run: Option<String>,
    /// The libosinfo ID of the guest OS, such as `http://fedoraproject.org/fedora/44`.
    pub os: Option<String>,
    /// Whether it is still there after it stops.
    pub persistent: bool,
    pub autostart: Autostart,
    pub has_saved_state: bool,
    pub agent_connected: bool,
    /// The displays that the app knows, in their order. Empty if it has no
    /// screen.
    pub displays: Vec<ConsoleKind>,
    /// The console that the user chose for it instead of the app's default.
    pub console: Option<ConsoleKind>,
    /// Whether its firmware remembers settings in a file, as UEFI does.
    pub has_nvram: bool,
    /// The name it gets when it is off, see `Connection::rename`.
    pub pending_rename: Option<String>,
    /// Whether some settings only change after it shuts down.
    pub pending_changes: bool,
    pub vcpus: Option<u32>,
    /// In bytes.
    pub memory: Option<u64>,
    /// The last time it was on, if it is off and the app knows something about
    /// that.
    pub last_run: Option<LastRun>,
    /// The icon the user picked instead of the one for its OS.
    pub icon: Option<String>,
    /// The user's folder for it. Without one, it is listed below the folders.
    pub folder: Option<String>,
    pub notes: Option<String>,
    pub data: ProviderData,
}

impl VmSummary {
    pub fn display_name(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }
}

/// When a VM was on. Either end can be unknown, because nobody may have seen it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LastRun {
    pub started: Option<Time>,
    pub stopped: Option<Time>,
}

/// Objects other than VMs that only some providers have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    Network,
    StoragePool,
    HostDevice,
    Secret,
}

/// How busy the host is right now. Fields the host cannot tell are `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostInfo {
    pub cpu_threads: Option<u32>,
    pub cpu_time: Option<CpuTime>,
    /// In bytes.
    pub memory: Option<Usage>,
    /// The pool new disks go to, in bytes.
    pub storage: Option<PoolUsage>,
    pub network_count: Option<u32>,
    pub storage_pool_count: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub used: u64,
    pub total: u64,
}

impl Usage {
    /// Between 0 and 1.
    pub fn fraction(self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        (self.used as f64 / self.total as f64).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolUsage {
    pub name: String,
    pub usage: Usage,
}

/// The bytes that the devices of a VM have read and written since it started,
/// by the names that the provider's UI knows them by. Two of them tell which
/// are busy.
pub type DeviceActivity = BTreeMap<String, u64>;

/// Time counters of all CPU threads together since the host started. Two of
/// them give the load in between.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTime {
    pub busy: u64,
    pub total: u64,
}

impl CpuTime {
    /// The load since `earlier`, between 0 and 1.
    pub fn load_since(self, earlier: Self) -> Option<f64> {
        let total = self.total.checked_sub(earlier.total)?;
        let busy = self.busy.checked_sub(earlier.busy)?;
        (total > 0).then(|| (busy as f64 / total as f64).min(1.0))
    }
}

/// What `Connection::stats` should measure besides the processor. Each of them
/// makes the hypervisor do more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatsRequest {
    /// Disks and network cards.
    pub devices: bool,
    /// How much of its memory the guest uses.
    pub guest_memory: bool,
}

/// One measurement of a running VM. The counters only grow, and two of them give
/// the speed in between. Those that the host cannot tell are `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VmStats {
    pub time: Instant,
    /// How long it has used the host's processors, all together.
    pub cpu_time: Option<Duration>,
    pub memory: Option<MemoryUse>,
    /// Bytes of all disks together.
    pub disk_read: Option<u64>,
    pub disk_written: Option<u64>,
    /// Bytes of all network cards together, as the guest sees it.
    pub received: Option<u64>,
    pub sent: Option<u64>,
}

impl VmStats {
    pub fn new(time: Instant) -> Self {
        Self {
            time,
            cpu_time: None,
            memory: None,
            disk_read: None,
            disk_written: None,
            received: None,
            sent: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryUse {
    /// In bytes. The total is what the guest has at the moment.
    pub usage: Usage,
    /// Whether the guest says so. If not, it is what the VM takes up on the
    /// host.
    pub is_from_guest: bool,
}

/// One message in a connection's update stream.
#[derive(Clone, Debug)]
pub enum ModelUpdate {
    Added(VmSummary),
    Changed(VmSummary),
    Removed(VmId),
    /// The guest restarted, or somebody reset the VM. It was on all the time, so
    /// nothing else tells. Some hosts can't report it.
    Rebooted(VmId),
    /// Something about these objects changed, so pages showing them should
    /// read them again.
    ObjectsChanged(ObjectKind),
    /// The full list has been sent. Comes once after connecting and once after
    /// every reconnect.
    Synced,
    /// The VMs keep their last known state until `Connection::reconnect` works.
    ConnectionLost(VcError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_load_is_the_share_between_two_readings() {
        let at = |busy, total| CpuTime { busy, total };
        assert_eq!(at(150, 1200).load_since(at(100, 1000)), Some(0.25));
        assert_eq!(at(100, 1000).load_since(at(100, 1000)), None);
        // The host restarted in between.
        assert_eq!(at(1, 10).load_since(at(100, 1000)), None);
    }

    #[test]
    fn usage_of_nothing_is_empty() {
        assert_eq!(Usage::default().fraction(), 0.0);
        assert_eq!(Usage { used: 1, total: 4 }.fraction(), 0.25);
    }
}
