// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use crate::{ConsoleKind, PowerAction};

/// What a connection can do. The UI uses this to hide areas and grey out
/// actions, and never checks which provider it is talking to.
///
/// The default is a provider that can do nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// What runs the VMs, such as "libvirt 12.0 · QEMU 10.2".
    pub software: String,
    /// Whether VMs run at full speed (KVM). `None` when it does not apply.
    pub hardware_acceleration: Option<bool>,

    pub power: Vec<PowerAction>,
    pub autostart: bool,
    /// Start with the host only the next time it boots.
    pub autostart_once: bool,

    /// Has a wizard for new VMs.
    pub create: bool,
    pub rename: bool,
    /// Besides VMs, it can also delete their disks.
    pub delete: bool,

    pub snapshots: Option<SnapshotSupport>,
    pub hot_plug: HotPlug,
    /// Changes to a running VM can wait until it restarts.
    pub pending_changes: bool,
    pub full_clones: bool,
    pub linked_clones: bool,

    pub networks: bool,
    pub storage_pools: bool,
    pub network_filters: bool,
    pub secrets: bool,
    pub host_devices: bool,

    pub consoles: Vec<ConsoleKind>,
    pub serial_console: bool,

    pub migration: bool,
    pub backup: bool,
    pub guest_agent: bool,
    /// Changes arrive as they happen. Otherwise the provider polls.
    pub live_events: bool,
    /// The VM's configuration can be edited as text.
    pub raw_config: bool,
}

impl Capabilities {
    pub fn can(&self, action: PowerAction) -> bool {
        self.power.contains(&action)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotSupport {
    pub with_memory: bool,
    pub disk_only: bool,
    /// Reverting and then taking a snapshot starts a new branch.
    pub branches: bool,
}

/// What can change while the VM runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HotPlug {
    pub cpus: bool,
    pub memory: bool,
    pub disks: bool,
    pub network_cards: bool,
}
