// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use virt::connect::Connect;
use virt::error::Error;
use virt::sys;
use virtual_commando_core::{
    Capabilities, ConsoleKind, HostInfo, HotPlug, PoolUsage, PowerAction, SnapshotSupport, Usage,
};
use virtual_commando_xml::DomainCapabilities;

use crate::stats;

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
    tracing::info!(
        uri = connect.uri().unwrap_or_default(),
        driver,
        libvirt = dotted(host_version),
        // Of QEMU for most.
        hypervisor = connect.hyp_version().ok().map(dotted),
        our_libvirt = Connect::version().ok().map(dotted),
        "connected"
    );

    Ok(Capabilities {
        software: software(&driver, host_version, connect.hyp_version().ok()),
        hardware_acceleration: qemu.then(|| {
            connect
                .domain_capabilities(None, None, None, Some("kvm"), 0)
                .is_ok()
        }),
        power: PowerAction::ALL
            .into_iter()
            // Other drivers cannot start a VM in any other way.
            .filter(|action| qemu || *action == PowerAction::Start || !action.starts())
            .collect(),
        autostart: true,
        autostart_once: qemu && host_version >= AUTOSTART_ONCE,
        create: true,
        rename: true,
        delete: true,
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

fn software(driver: &str, libvirt: u32, hypervisor: Option<u32>) -> String {
    let text = |version: u32| format!("{}.{}", version / 1_000_000, version / 1000 % 1000);
    let libvirt = format!("libvirt {}", text(libvirt));
    match hypervisor {
        Some(version) if version >= 1000 => format!("{libvirt} · {driver} {}", text(version)),
        _ => format!("{libvirt} · {driver}"),
    }
}

/// How busy the host is. Only fails when the connection is gone.
pub fn info(connect: &Connect) -> Result<HostInfo, Error> {
    let node = connect.node_info()?;
    let total = |active: Result<u32, Error>, defined: Result<u32, Error>| {
        Some(active.ok()? + defined.ok()?)
    };
    Ok(HostInfo {
        cpu_threads: Some(node.cpus),
        cpu_time: stats::cpu_time(connect),
        memory: stats::memory(connect),
        storage: default_pool(connect),
        network_count: total(connect.num_of_networks(), connect.num_of_defined_networks()),
        storage_pool_count: total(
            connect.num_of_storage_pools(),
            connect.num_of_defined_storage_pools(),
        ),
    })
}

/// The pool called "default" if it is running, otherwise the first one.
fn default_pool(connect: &Connect) -> Option<PoolUsage> {
    let pools = connect
        .list_all_storage_pools(sys::VIR_CONNECT_LIST_STORAGE_POOLS_ACTIVE)
        .ok()?;
    let mut names: Vec<_> = pools
        .iter()
        .filter_map(|pool| Some((pool.name().ok()?, pool)))
        .collect();
    names.sort_by(|(a, _), (b, _)| (a != "default", a).cmp(&(b != "default", b)));
    let (name, pool) = names.into_iter().next()?;
    let info = pool.info().ok()?;
    // What other files on the disk use counts too.
    Some(PoolUsage {
        name,
        usage: Usage {
            used: info.capacity.saturating_sub(info.available),
            total: info.capacity,
        },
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

/// 12000001 is "12.0.1".
fn dotted(number: u32) -> String {
    let (major, minor) = (number / 1_000_000, number / 1000 % 1000);
    format!("{major}.{minor}.{}", number % 1000)
}
