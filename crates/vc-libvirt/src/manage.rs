// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Everything about a VM as a whole that is not a power action: its name,
//! autostart, what the app remembers, and its addresses.

use std::net::IpAddr;

use virt::connect::Connect;
use virt::error::{Error, ErrorNumber};
use virt::sys;
use virtual_commando_core::{
    AddressSource, AppMetadata, Autostart, ErrorKind, GuestAddresses, VcError, VmId, check_vm_name,
    real_vm_name,
};
use virtual_commando_xml::DomainDef;

use crate::apply::{self, DomainEdit, Outcome};
use crate::domain::{has_managed_save, lookup};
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
fn change(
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

/// Changes the title, and stores the name for `finish_rename`.
pub fn rename(connect: &Connect, id: &VmId, title: &str) -> Result<(), VcError> {
    check_vm_name(title).map_err(|problem| VcError::new(ErrorKind::Failed, problem.text()))?;
    change(connect, id, |definition| {
        let name = real_vm_name(title);
        // Other tools can make names with spaces, and those are fine as well.
        let is_new = ![Some(title), Some(name.as_str())].contains(&definition.name());
        definition.set_title(Some(title));
        let mut data = definition.app_data();
        data.pending_rename = is_new.then_some(name);
        definition.set_app_data(&data);
    })
}

pub fn finish_rename(connect: &Connect, id: &VmId) -> Result<(), VcError> {
    let virt = |error: Error| from_virt(&error);
    let domain = lookup(connect, id).map_err(virt)?;
    if domain.is_active().map_err(virt)? {
        // It was started again. The name stays pending.
        return Err(VcError::cancelled());
    }
    if has_managed_save(&domain).map_err(virt)? {
        // libvirt refuses that, and it is not a reason to give up the name.
        return Err(VcError::cancelled());
    }
    let definition = apply::read_for_edit(connect, id)?;
    let Some(name) = definition.app_data().pending_rename else {
        return Ok(());
    };
    let forget = |is_renamed: bool| {
        change(connect, id, |definition| {
            let mut data = definition.app_data();
            data.pending_rename = None;
            definition.set_app_data(&data);
            let is_ours = |title: &str| real_vm_name(title) == name;
            if !is_renamed && definition.title().is_some_and(is_ours) {
                definition.set_title(None);
            }
        })
    };
    if definition.name() != Some(name.as_str())
        && let Err(error) = domain.rename(&name, 0)
    {
        // Someone may have started it just now.
        if domain.is_active().is_ok_and(|active| active) {
            return Err(VcError::cancelled());
        }
        if connect.is_alive().is_ok_and(|alive| alive) {
            forget(false)?;
        }
        return Err(virt(error));
    }
    forget(true)
}

/// Asks the sources that know most first.
pub fn guest_addresses(connect: &Connect, id: &VmId) -> Result<Option<GuestAddresses>, VcError> {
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
                let addresses = useful(found);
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
