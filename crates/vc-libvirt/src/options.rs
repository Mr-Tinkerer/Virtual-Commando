// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the host offers for the settings of a VM.

use std::net::IpAddr;
use std::path::PathBuf;

use virt::connect::Connect;
use virt::error::Error;
use virt::sys;
use virtual_commando_core::{Usage, VcError, VmId};
use virtual_commando_xml::{
    DiskSource, DomainCapabilities, Element, ForwardMode, HostGraphicsCard, HostUsbDevice,
    NetworkDef, PoolDef, PoolType, VolumeDef,
};

use crate::domain::{definition, lookup};
use crate::error::from_virt;
use crate::raw;

/// Where QEMU finds the PulseAudio of the user. Only for VMs that run as the
/// user of this app, because nobody else has the same folder. libvirt does not
/// tell QEMU about `XDG_RUNTIME_DIR`, so QEMU cannot find it by itself.
pub fn pulse_socket(uri: &str) -> Option<String> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR")?;
    socket_in(uri, folder.into())
}

fn socket_in(uri: &str, folder: PathBuf) -> Option<String> {
    let is_ours = uri == "qemu:///session" && folder.is_absolute();
    let socket = is_ours.then(|| folder.join("pulse/native"))?;
    socket.into_os_string().into_string().ok()
}

/// What the forms can offer to choose from. Whatever the host does not tell
/// is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostOptions {
    /// For this kind of VM. `None` when libvirt does not know.
    pub capabilities: Option<DomainCapabilities>,
    pub cpu_threads: Option<u32>,
    /// In bytes.
    pub memory: Option<u64>,
    pub networks: Vec<NetworkOption>,
    /// The bridges that connect to the host's own network.
    pub bridges: Vec<String>,
    /// Only those that are running.
    pub pools: Vec<PoolOption>,
    pub usb_devices: Vec<HostUsbDevice>,
    /// Those that QEMU can draw with.
    pub graphics_cards: Vec<HostGraphicsCard>,
    /// Those that other computers can reach. Only known for this computer.
    pub addresses: Vec<HostAddress>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostAddress {
    /// Such as `enp5s0`.
    pub interface: String,
    pub address: IpAddr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkOption {
    pub name: String,
    /// `None` when it is isolated from the outside.
    pub mode: Option<ForwardMode>,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolOption {
    pub name: String,
    pub kind: Option<PoolType>,
    pub path: String,
    /// In bytes.
    pub available: Option<u64>,
}

impl PoolOption {
    /// Whether a new volume is a file in the folder at `path`.
    pub fn has_files(&self) -> bool {
        matches!(
            self.kind,
            Some(PoolType::Directory | PoolType::FileSystem | PoolType::NetworkFileSystem)
        )
    }
}

/// In bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskSize {
    /// The disk's name in the VM, such as `vda`.
    pub target: String,
    /// The image that was measured. A running VM keeps its old one until it
    /// shuts down.
    pub source: Option<DiskSource>,
    /// What the guest sees.
    pub capacity: u64,
    /// What it takes up on the host.
    pub allocation: u64,
}

pub fn read(connect: &Connect, id: &VmId) -> Result<HostOptions, VcError> {
    let domain = lookup(connect, id).map_err(|error| from_virt(&error))?;
    let definition = definition(&domain, 0)?;
    let text = |result: Option<&str>| result.map(str::to_owned);
    let capabilities = connect.domain_capabilities(
        definition.element().get("devices/emulator"),
        definition.architecture(),
        definition.machine(),
        definition.hypervisor(),
        0,
    );
    let capabilities = or_default("the kinds of devices", capabilities.map(Some));
    let node = connect.node_info().ok();
    let networks = or_default("the networks", networks(connect));
    let bridges = or_default("the bridges", bridges(connect));
    let own: Vec<_> = networks
        .iter()
        .filter_map(|(_, bridge)| text(bridge.as_deref()))
        .collect();
    Ok(HostOptions {
        capabilities: capabilities.and_then(|xml| DomainCapabilities::parse(&xml).ok()),
        cpu_threads: node.as_ref().map(|node| node.cpus),
        memory: node.map(|node| node.memory * 1024),
        networks: networks.into_iter().map(|(network, _)| network).collect(),
        bridges: bridges
            .into_iter()
            .filter(|name| !own.contains(name))
            .collect(),
        pools: or_default("the storage pools", pools(connect)),
        usb_devices: or_default("the USB devices", usb_devices(connect)),
        graphics_cards: or_default("the graphics cards", graphics_cards(connect)),
        addresses: addresses(connect),
    })
}

/// A part of libvirt can be missing without the rest being useless.
fn or_default<T: Default>(what: &str, result: Result<T, Error>) -> T {
    result.unwrap_or_else(|error| {
        tracing::debug!("Could not read {what} of the host: {error}");
        T::default()
    })
}

/// libvirt does not tell them.
fn addresses(connect: &Connect) -> Vec<HostAddress> {
    if !connect.uri().is_ok_and(|uri| uri.contains(":///")) {
        return Vec::new();
    }
    let mut found: Vec<_> = raw::host_addresses()
        .into_iter()
        .filter(|(_, address)| match address {
            IpAddr::V4(address) => !address.is_loopback(),
            // The others also need the name of the interface.
            IpAddr::V6(address) => !address.is_loopback() && !address.is_unicast_link_local(),
        })
        .map(|(interface, address)| HostAddress { interface, address })
        .collect();
    found.sort_by_key(|found| found.address.is_ipv6());
    found
}

/// With the bridge that libvirt made for it.
pub fn networks(connect: &Connect) -> Result<Vec<(NetworkOption, Option<String>)>, Error> {
    let mut found = Vec::new();
    for network in connect.list_all_networks(0)? {
        let Ok(xml) = network.xml_desc(0) else {
            // It was just deleted.
            continue;
        };
        let Ok(definition) = NetworkDef::parse(xml) else {
            continue;
        };
        let mode = definition.forward_mode();
        let bridge = (mode != Some(ForwardMode::Bridge))
            .then(|| definition.element().get("bridge@name").map(str::to_owned))
            .flatten();
        let network = NetworkOption {
            name: definition.name().unwrap_or_default().into(),
            mode,
            active: network.is_active().unwrap_or(false),
        };
        found.push((network, bridge));
    }
    found.sort_by(|(a, _), (b, _)| a.name.cmp(&b.name));
    Ok(found)
}

fn bridges(connect: &Connect) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for interface in connect.list_all_interfaces(0)? {
        let Ok(element) = Element::parse(&interface.xml_desc(0)?) else {
            continue;
        };
        if element.attribute("type") == Some("bridge") {
            names.extend(element.attribute("name").map(str::to_owned));
        }
    }
    names.sort();
    Ok(names)
}

pub fn pools(connect: &Connect) -> Result<Vec<PoolOption>, Error> {
    let mut found = Vec::new();
    for pool in connect.list_all_storage_pools(sys::VIR_CONNECT_LIST_STORAGE_POOLS_ACTIVE)? {
        let Ok(definition) = PoolDef::parse(pool.xml_desc(0)?) else {
            continue;
        };
        found.push(PoolOption {
            name: definition.name().unwrap_or_default().into(),
            kind: definition.kind(),
            path: definition.path().unwrap_or_default().into(),
            available: definition.available(),
        });
    }
    // The one that most people have comes first.
    found.sort_by(|a, b| (a.name != "default", &a.name).cmp(&(b.name != "default", &b.name)));
    Ok(found)
}

pub fn usb_devices(connect: &Connect) -> Result<Vec<HostUsbDevice>, Error> {
    let mut found = Vec::new();
    for device in connect.list_all_node_devices(sys::VIR_CONNECT_LIST_NODE_DEVICES_CAP_USB_DEV)? {
        // It can be unplugged at any time.
        if let Ok(xml) = device.xml_desc(0)
            && let Ok(Some(device)) = HostUsbDevice::parse(&xml)
        {
            found.push(device);
        }
    }
    found.sort_by_key(|device| (device.bus, device.device));
    Ok(found)
}

fn graphics_cards(connect: &Connect) -> Result<Vec<HostGraphicsCard>, Error> {
    let xml_of = |name: &str| {
        let device = connect.lookup_node_device_by_name(name).ok()?;
        device.xml_desc(0).ok()
    };
    let mut found = Vec::new();
    for device in connect.list_all_node_devices(sys::VIR_CONNECT_LIST_NODE_DEVICES_CAP_DRM)? {
        if let Ok(xml) = device.xml_desc(0)
            && let Ok(Some(card)) = HostGraphicsCard::parse(&xml, xml_of)
        {
            tracing::debug!(
                node = card.node,
                driver = card.driver,
                name = card.product_name,
                "graphics card found"
            );
            found.push(card);
        }
    }
    found.sort_by(|a, b| a.node.cmp(&b.node));
    Ok(found)
}

/// Everything in a pool, after looking for files that other programs added.
pub fn volumes(connect: &Connect, pool: &str) -> Result<Vec<VolumeDef>, VcError> {
    let virt = |error: Error| from_virt(&error);
    let pool = connect.lookup_storage_pool_by_name(pool).map_err(virt)?;
    if let Err(error) = pool.refresh(0) {
        // For example, while something else is being created there.
        tracing::debug!("Could not refresh a storage pool: {error}");
    }
    let volumes = pool.list_all_volumes(0).map_err(virt)?;
    let mut found: Vec<_> = volumes
        .iter()
        .filter_map(|volume| VolumeDef::parse(volume.xml_desc(0).ok()?).ok())
        .collect();
    found.sort_by_key(|volume| volume.name().unwrap_or_default().to_lowercase());
    Ok(found)
}

/// The sizes of the disks whose files are there.
pub fn disk_sizes(connect: &Connect, id: &VmId) -> Result<Vec<DiskSize>, VcError> {
    let domain = lookup(connect, id).map_err(|error| from_virt(&error))?;
    let definition = definition(&domain, 0)?;
    Ok(definition
        .disks()
        .filter(|disk| disk.source().is_some())
        .filter_map(|disk| {
            let target = disk.target()?.to_owned();
            let info = domain.block_info(&target, 0).ok()?;
            Some(DiskSize {
                target,
                source: disk.source(),
                capacity: info.capacity,
                allocation: info.physical.min(info.allocation),
            })
        })
        .collect())
}

/// Of all hard disks that libvirt can measure.
pub fn disk_usage(connect: &Connect, id: &VmId) -> Result<Option<Usage>, VcError> {
    let domain = lookup(connect, id).map_err(|error| from_virt(&error))?;
    let definition = definition(&domain, 0)?;
    let disks = definition
        .disks()
        .filter(|disk| disk.source().is_some() && !disk.is_removable())
        .filter_map(|disk| domain.block_info(disk.target()?, 0).ok());
    Ok(disks
        .map(|info| Usage {
            used: info.physical.min(info.allocation),
            total: info.capacity,
        })
        .reduce(|sum, disk| Usage {
            used: sum.used + disk.used,
            total: sum.total + disk.total,
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_vms_of_this_user_get_the_pulseaudio_socket() {
        let socket = |uri, folder: &str| socket_in(uri, folder.into());
        assert_eq!(
            socket("qemu:///session", "/run/user/1000").as_deref(),
            Some("/run/user/1000/pulse/native")
        );
        assert_eq!(socket("qemu:///session", ""), None);
        for uri in [
            "qemu:///system",
            "qemu+ssh://host.example/session",
            "test:///default",
        ] {
            assert_eq!(socket(uri, "/run/user/1000"), None, "{uri}");
        }
    }
}
