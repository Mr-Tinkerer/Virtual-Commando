// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use virt::connect::Connect;
use virt::error::Error;
use virtual_commando_core::{Capabilities, ConsoleKind, HotPlug, PowerAction, SnapshotSupport};
use virtual_commando_xml::DomainCapabilities;

const AUTOSTART_ONCE: u32 = version(11, 2, 0);

/// libvirt's version numbers, such as 12.0.0 as 12000000.
const fn version(major: u32, minor: u32, release: u32) -> u32 {
    major * 1_000_000 + minor * 1000 + release
}

/// Finds out what the libvirt on the other end can do, which can be older or
/// newer than ours.
pub fn capabilities(connect: &Connect) -> Result<Capabilities, Error> {
    let host_version = connect.lib_version()?;
    let driver = connect.driver_type()?;
    let qemu = driver == "QEMU";
    let console_kinds = consoles(connect);
    tracing::info!("Connected to the {driver} driver of libvirt {host_version}");

    Ok(Capabilities {
        power: PowerAction::ALL.to_vec(),
        autostart: true,
        autostart_once: qemu && host_version >= AUTOSTART_ONCE,
        snapshots: Some(SnapshotSupport {
            with_memory: true,
            disk_only: true,
            branches: true,
        }),
        hot_plug: HotPlug {
            cpus: qemu,
            memory: qemu,
            disks: qemu,
            network_cards: qemu,
        },
        pending_changes: true,
        full_clones: true,
        linked_clones: qemu,
        // Each of these can be a separate service that is not installed.
        networks: connect.num_of_networks().is_ok(),
        storage_pools: connect.num_of_storage_pools().is_ok(),
        network_filters: connect.num_of_nw_filters().is_ok(),
        secrets: connect.num_of_secrets().is_ok(),
        host_devices: connect.num_of_node_devices(None, 0).is_ok(),
        consoles: console_kinds,
        serial_console: qemu,
        migration: qemu,
        backup: qemu,
        guest_agent: qemu,
        live_events: true,
        raw_config: true,
    })
}

fn consoles(connect: &Connect) -> Vec<ConsoleKind> {
    let xml = match connect.domain_capabilities(None, None, None, None, 0) {
        Ok(xml) => xml,
        Err(error) => {
            tracing::warn!("Could not read what VMs can use on this host: {error}");
            return Vec::new();
        }
    };
    match DomainCapabilities::parse(&xml) {
        Ok(host) => host
            .graphics_types()
            .into_iter()
            .filter_map(console_kind)
            .collect(),
        Err(error) => {
            tracing::warn!("Could not read libvirt's domain capabilities: {error}");
            Vec::new()
        }
    }
}

/// The kind for a `<graphics type='…'>` value that the app can show.
pub fn console_kind(graphics_type: &str) -> Option<ConsoleKind> {
    match graphics_type {
        "spice" => Some(ConsoleKind::Spice),
        "dbus" => Some(ConsoleKind::DBus),
        "vnc" => Some(ConsoleKind::Vnc),
        _ => None,
    }
}
