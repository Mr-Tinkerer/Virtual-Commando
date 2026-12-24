// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Everything about a VM as a whole that is not a power action: its name,
//! autostart, what the app remembers, its addresses and what its devices do.

use std::net::IpAddr;

use virt::connect::Connect;
use virt::error::{Error, ErrorNumber};
use virt::sys;
use virtual_commando_core::{
    AddressSource, AppMetadata, Autostart, DeviceActivity, GuestAddresses, VcError, VmId,
};
use virtual_commando_xml::DomainDef;

use crate::apply::{self, DomainEdit, Outcome};
use crate::domain::{definition, lookup};
use crate::error::from_virt;
use crate::raw;

pub fn set_autostart(
    connect: &Connect,
    id: &VmId,
    autostart: Autostart,
    has_once: bool,
) -> Result<(), VcError> {
    let virt = |error: Error| from_virt(&error);
    let domain = lookup(connect, id).map_err(virt)?;
    // libvirt keeps the two apart.
    if has_once {
        raw::set_autostart_once(&domain, autostart == Autostart::Once).map_err(virt)?;
    }
    domain
        .set_autostart(autostart == Autostart::Always)
        .map_err(virt)
}

/// Changes parts of a definition that apply at once, such as the title.
pub fn change(
    connect: &Connect,
    id: &VmId,
    change: impl FnOnce(&mut DomainDef),
) -> Result<(), VcError> {
    let mut edit = DomainEdit::new(apply::read_for_edit(connect, id)?);
    change(&mut edit.definition);
    let report = apply::apply(connect, id, &edit)?;
    for (change, outcome) in report.changes {
        match outcome {
            Outcome::Failed(error) => return Err(error),
            // It is stored, so it is there at the latest after a restart.
            Outcome::NextStart(Some(error)) => tracing::warn!(
                "Could not change {:?} of a running VM: {}",
                change.item,
                error.full_text()
            ),
            Outcome::Applied | Outcome::Requested | Outcome::NextStart(None) => {}
        }
    }
    Ok(())
}

pub fn set_app_metadata(connect: &Connect, id: &VmId, new: AppMetadata) -> Result<(), VcError> {
    change(connect, id, |definition| {
        let mut data = definition.app_data();
        match new {
            AppMetadata::Folder(folder) => data.folder = folder,
            AppMetadata::Icon(icon) => data.icon = icon,
            AppMetadata::Notes(notes) => {
                // Other tools know this place too.
                definition.set_description(notes.as_deref());
                data.notes = None;
            }
        }
        definition.set_app_data(&data);
    })
}

/// Asks the sources that know most first. With `mac`, only for the network card
/// that has it.
pub fn guest_addresses(
    connect: &Connect,
    id: &VmId,
    mac: Option<&str>,
) -> Result<Option<GuestAddresses>, VcError> {
    let virt = |error: Error| from_virt(&error);
    let domain = lookup(connect, id).map_err(virt)?;
    if !domain.is_active().map_err(virt)? {
        return Ok(None);
    }
    for (source, flag) in [
        (
            AddressSource::GuestAgent,
            sys::VIR_DOMAIN_INTERFACE_ADDRESSES_SRC_AGENT,
        ),
        (
            AddressSource::DhcpLease,
            sys::VIR_DOMAIN_INTERFACE_ADDRESSES_SRC_LEASE,
        ),
        (
            AddressSource::HostArp,
            sys::VIR_DOMAIN_INTERFACE_ADDRESSES_SRC_ARP,
        ),
    ] {
        match raw::addresses(&domain, flag) {
            Ok(found) => {
                let found = found.into_iter().filter(|(card, _)| match (mac, card) {
                    (Some(mac), Some(card)) => card.eq_ignore_ascii_case(mac),
                    (Some(_), None) => false,
                    (None, _) => true,
                });
                let addresses = useful(found.map(|(_, address)| address).collect());
                if !addresses.is_empty() {
                    return Ok(Some(GuestAddresses { addresses, source }));
                }
            }
            // It stopped in the meantime.
            Err(error) if error.code().is(ErrorNumber::NoDomain) => return Ok(None),
            // Normal without a guest agent, or for some kinds of networks.
            Err(error) => tracing::trace!("No addresses from {source:?}: {error}"),
        }
    }
    Ok(None)
}

/// Leaves out what cannot be used to reach the VM, and puts IPv4 first.
fn useful(mut addresses: Vec<IpAddr>) -> Vec<IpAddr> {
    addresses.retain(|address| match address {
        IpAddr::V4(address) => !address.is_loopback() && !address.is_link_local(),
        IpAddr::V6(address) => !address.is_loopback() && !address.is_unicast_link_local(),
    });
    addresses.sort_by_key(IpAddr::is_ipv6);
    let mut seen = std::collections::HashSet::new();
    addresses.retain(|address| seen.insert(*address));
    addresses
}

/// Disks have the name that the guest knows them by, such as `vda`, and network
/// cards their MAC address. Those that libvirt cannot measure are left out.
pub fn device_activity(connect: &Connect, id: &VmId) -> Result<DeviceActivity, VcError> {
    let domain = lookup(connect, id).map_err(|error| from_virt(&error))?;
    let live = definition(&domain, 0)?;
    let sum = |read: i64, written: i64| {
        // -1 is unknown.
        let bytes = |count: i64| u64::try_from(count).unwrap_or_default();
        bytes(read) + bytes(written)
    };
    let disks = live.disks().filter_map(|disk| {
        let target = disk.target()?;
        let stats = domain.block_stats(target).ok()?;
        Some((target.to_owned(), sum(stats.rd_bytes, stats.wr_bytes)))
    });
    let cards = live.interfaces().filter_map(|card| {
        let stats = domain.interface_stats(card.target()?).ok()?;
        Some((card.mac()?.to_owned(), sum(stats.rx_bytes, stats.tx_bytes)))
    });
    Ok(disks.chain(cards).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_that_reach_the_vm_are_kept() {
        let addresses = |texts: &[&str]| -> Vec<IpAddr> {
            texts.iter().map(|text| text.parse().unwrap()).collect()
        };
        assert_eq!(
            useful(addresses(&[
                "127.0.0.1",
                "::1",
                "2001:db8::5",
                "192.0.2.7",
                "fe80::1",
                "169.254.3.4",
                "192.0.2.7",
                "192.0.2.1",
            ])),
            addresses(&["192.0.2.7", "192.0.2.1", "2001:db8::5"])
        );
    }
}
