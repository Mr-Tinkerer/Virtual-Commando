// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What is different between two definitions of a network, in plain language,
//! and how to take it back.

use gettextrs::gettext;
use virtual_commando_libvirt::{NetworkState, Subnet, is_same_network, move_subnet};
use virtual_commando_xml::{AddressFamily, DhcpHost, Element, NetworkAddress, NetworkDef};

use super::network_form::lease_time;
use super::networks::mode_name;

/// A page of the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Overview,
    Ipv4,
    Ipv6,
    Dhcp,
}

impl Section {
    pub const ALL: [Self; 4] = [Self::Overview, Self::Ipv4, Self::Ipv6, Self::Dhcp];

    pub fn title(self) -> String {
        match self {
            Self::Overview => gettext("Overview"),
            Self::Ipv4 => "IPv4".into(),
            Self::Ipv6 => "IPv6".into(),
            Self::Dhcp => "DHCP".into(),
        }
    }
}

/// A setting that has a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    Mode,
    Subnet(AddressFamily),
    Ranges(AddressFamily),
    LeaseTime(AddressFamily),
    /// For the guest with this MAC address or ID.
    Lease(AddressFamily, String),
    /// All that has no form.
    Other,
}

impl Setting {
    /// `None` if only the XML shows it.
    pub fn section(&self) -> Option<Section> {
        match self {
            Self::Mode => Some(Section::Overview),
            Self::Subnet(AddressFamily::Ipv6) => Some(Section::Ipv6),
            Self::Subnet(_) => Some(Section::Ipv4),
            Self::Ranges(_) | Self::LeaseTime(_) | Self::Lease(..) => Some(Section::Dhcp),
            Self::Other => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub setting: Setting,
    pub label: String,
    pub old: String,
    pub new: String,
}

const FAMILIES: [AddressFamily; 2] = [AddressFamily::Ipv4, AddressFamily::Ipv6];

pub fn addresses<'a>(
    network: &'a NetworkDef,
    family: &AddressFamily,
) -> impl Iterator<Item = NetworkAddress<&'a Element>> {
    let addresses = network.addresses();
    addresses.filter(move |address| address.family_or_default() == *family)
}

/// The first of that family.
pub fn address<'a>(
    network: &'a NetworkDef,
    family: &AddressFamily,
) -> Option<NetworkAddress<&'a Element>> {
    addresses(network, family).next()
}

pub fn subnet_text(network: &NetworkDef, family: &AddressFamily) -> String {
    let all = addresses(network, family).filter_map(|address| Subnet::of(&address));
    let all: Vec<_> = all.map(|subnet| subnet.to_string()).collect();
    if all.is_empty() {
        gettext("Off")
    } else {
        all.join(", ")
    }
}

pub fn ranges_text(address: &NetworkAddress<&Element>) -> String {
    let ranges = address.dhcp_ranges();
    let ranges: Vec<_> = ranges.iter().map(|(a, b)| format!("{a} – {b}")).collect();
    if ranges.is_empty() {
        gettext("Off")
    } else {
        ranges.join(", ")
    }
}

fn copy(address: &NetworkAddress<&Element>) -> NetworkAddress<Element> {
    NetworkAddress(address.element().clone())
}

/// `address` as it would be in the subnet of `other`, because a moved subnet
/// takes its DHCP along.
fn moved(
    address: &NetworkAddress<&Element>,
    other: &NetworkAddress<&Element>,
) -> NetworkAddress<Element> {
    let mut new = copy(address);
    if let Some(subnet) = Subnet::of(other).filter(|it| Subnet::of(address) != Some(*it))
        && move_subnet(&mut NetworkAddress(new.element_mut()), subnet).is_err()
    {
        return copy(address);
    }
    new
}

fn key(host: &DhcpHost<&Element>) -> String {
    let key = host.mac().or(host.id()).or(host.name());
    key.or(host.ip()).unwrap_or_default().to_lowercase()
}

pub fn changes(old: &NetworkDef, new: &NetworkDef) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut add = |setting, label: String, old: String, new: String| {
        if old != new {
            changes.push(Change {
                setting,
                label,
                old,
                new,
            });
        }
    };
    let mode = |network: &NetworkDef| mode_name(network.forward_mode().as_ref());
    if old.forward_mode() != new.forward_mode() {
        add(Setting::Mode, gettext("Mode"), mode(old), mode(new));
    }
    let has_both = subnets_of(old) > 1 || subnets_of(new) > 1;
    for family in FAMILIES {
        let is_ipv6 = family == AddressFamily::Ipv6;
        let label = if is_ipv6 {
            gettext("IPv6 subnet")
        } else {
            gettext("IPv4 subnet")
        };
        let subnet = |network| subnet_text(network, &family);
        add(
            Setting::Subnet(family.clone()),
            label,
            subnet(old),
            subnet(new),
        );
        let (Some(before), Some(now)) = (address(old, &family), address(new, &family)) else {
            continue;
        };
        let before = moved(&before, &now);
        let before = NetworkAddress(before.element());
        let label = |text: String| match (has_both, is_ipv6) {
            (true, true) => format!("{text} (IPv6)"),
            (true, false) => format!("{text} (IPv4)"),
            _ => text,
        };
        add(
            Setting::Ranges(family.clone()),
            label(gettext("Address range")),
            ranges_text(&before),
            ranges_text(&now),
        );
        let has_ranges = |address: &NetworkAddress<&Element>| !address.dhcp_ranges().is_empty();
        if has_ranges(&before) && has_ranges(&now) {
            add(
                Setting::LeaseTime(family.clone()),
                label(gettext("Lease time")),
                lease_time(before.lease_time()),
                lease_time(now.lease_time()),
            );
        }
        let ip = |address: &NetworkAddress<&Element>, wanted: &str| {
            let host = address.dhcp_hosts().find(|host| key(host) == wanted);
            host.and_then(|host| host.ip().map(str::to_owned))
                .unwrap_or_default()
        };
        let mut keys: Vec<String> = before.dhcp_hosts().map(|host| key(&host)).collect();
        for host in now.dhcp_hosts() {
            if !keys.contains(&key(&host)) {
                keys.push(key(&host));
            }
        }
        for key in keys {
            let (old, new) = (ip(&before, &key), ip(&now, &key));
            let label = gettext("Static lease of {mac}").replace("{mac}", &key);
            add(Setting::Lease(family.clone(), key), label, old, new);
        }
    }
    // What is still different without all that.
    let mut rest = new.clone();
    for change in &changes {
        restore(old, &mut rest, &change.setting);
    }
    if !is_same_network(old, &rest) {
        changes.push(Change {
            setting: Setting::Other,
            label: gettext("Settings that only the XML shows"),
            old: String::new(),
            new: String::new(),
        });
    }
    changes
}

fn subnets_of(network: &NetworkDef) -> usize {
    network.addresses().count()
}

/// Gives a setting in `network` the value that it has in `old`.
pub fn restore(old: &NetworkDef, network: &mut NetworkDef, setting: &Setting) {
    match setting {
        Setting::Mode => {
            network.set_forward_mode(old.forward_mode().as_ref());
            let forward = old.element().find("forward");
            if let Some((old, new)) = forward.zip(network.element_mut().find_mut("forward")) {
                // With another mode, that was gone.
                if new.find("nat").is_none()
                    && let Some(nat) = old.find("nat")
                {
                    new.push(nat.clone());
                }
            }
        }
        Setting::Subnet(family) => restore_subnet(old, network, family),
        Setting::Ranges(family) => change_address(old, network, family, |old, address| {
            let had_ranges = !address.dhcp_ranges().is_empty();
            address.set_dhcp_ranges(&old.dhcp_ranges());
            if !had_ranges {
                address.set_lease_time(old.lease_time());
            }
        }),
        Setting::LeaseTime(family) => change_address(old, network, family, |old, address| {
            address.set_lease_time(old.lease_time());
        }),
        Setting::Lease(family, wanted) => change_address(old, network, family, |old, address| {
            let hosts = address.dhcp_hosts();
            let hosts = hosts.filter(|host| key(host) != *wanted);
            let hosts = hosts.map(|host| DhcpHost(host.element().clone()));
            let mut hosts: Vec<_> = hosts.collect();
            let mut before = old.dhcp_hosts().enumerate();
            if let Some((index, host)) = before.find(|(_, host)| key(host) == *wanted) {
                let index = index.min(hosts.len());
                hosts.insert(index, DhcpHost(host.element().clone()));
            }
            address.set_dhcp_hosts(hosts);
        }),
        Setting::Other => {
            // The other way round: `old` with all changes that have a row.
            let mut new = old.clone();
            for change in changes(old, network) {
                if change.setting != Setting::Other {
                    restore(network, &mut new, &change.setting);
                }
            }
            *network = new;
        }
    }
}

fn restore_subnet(old: &NetworkDef, network: &mut NetworkDef, family: &AddressFamily) {
    let before = address(old, family);
    let subnet = before.as_ref().and_then(Subnet::of);
    let is_single = |network: &NetworkDef| addresses(network, family).count() == 1;
    if let (Some(before), Some(subnet)) = (before, subnet)
        && is_single(old)
        && is_single(network)
    {
        let mut addresses = network.addresses_mut();
        let now = addresses.find(|address| address.family_or_default() == *family);
        if let Some(mut now) = now
            && move_subnet(&mut now, subnet).is_ok()
        {
            // There are two ways to write the same.
            now.set_address(before.address());
            now.set_netmask(before.netmask());
            now.set_prefix(before.prefix());
            return;
        }
    }
    network.remove_addresses(family);
    for address in addresses(old, family) {
        network.add_address(copy(&address));
    }
}

/// Calls `change` with the address in `network`, and the one from `old` as it
/// would be there.
fn change_address(
    old: &NetworkDef,
    network: &mut NetworkDef,
    family: &AddressFamily,
    change: impl FnOnce(&NetworkAddress<&Element>, &mut NetworkAddress<&mut Element>),
) {
    let Some((before, now)) = address(old, family).zip(address(network, family)) else {
        return;
    };
    let before = moved(&before, &now);
    let mut addresses = network.addresses_mut();
    let now = addresses.find(|address| address.family_or_default() == *family);
    if let Some(mut now) = now {
        change(&NetworkAddress(before.element()), &mut now);
    }
}

/// What the running network only gets after a restart, also of the changes in
/// `draft` that are not stored yet.
pub fn waiting(state: &NetworkState, draft: &NetworkDef) -> Vec<Change> {
    let Some(live) = &state.live else {
        return Vec::new();
    };
    let unsaved = changes(&state.definition, draft);
    let mut waits = changes(live, draft);
    let moves = |family: &AddressFamily, waits: &[Change]| {
        let subnet = Setting::Subnet(family.clone());
        waits.iter().any(|change| change.setting == subnet)
    };
    let all = waits.clone();
    waits.retain(|change| match &change.setting {
        // The network takes these over when they are applied, unless it did
        // not work.
        Setting::Ranges(family) | Setting::LeaseTime(family) | Setting::Lease(family, _) => {
            let is_new = unsaved.iter().any(|it| it.setting == change.setting);
            !is_new || moves(family, &all)
        }
        _ => true,
    });
    waits
}

#[cfg(test)]
mod tests {
    use virtual_commando_xml::ForwardMode;

    use super::*;

    const NETWORK: &str = "<network><name>a</name>
        <forward mode='nat'><nat ipv6='yes'/></forward>
        <bridge name='virbr0' stp='on' delay='0'/>
        <ip address='192.168.122.1' netmask='255.255.255.0'><dhcp>
          <range start='192.168.122.2' end='192.168.122.200'><lease expiry='2' unit='hours'/></range>
          <host mac='52:54:00:00:00:01' ip='192.168.122.10'/>
          <host mac='52:54:00:00:00:02' name='b' ip='192.168.122.11'/>
        </dhcp></ip>
        <ip family='ipv6' address='fd00::1' prefix='64'/></network>";

    fn network() -> NetworkDef {
        NetworkDef::parse(NETWORK).unwrap()
    }

    /// Makes a change, and checks that each line and all of them go back.
    fn check(change: impl Fn(&mut NetworkDef), expected: &[&str]) {
        let old = network();
        let mut new = old.clone();
        change(&mut new);
        let found = changes(&old, &new);
        let text = |it: &Change| format!("{}: {} → {}", it.label, it.old, it.new);
        let texts: Vec<_> = found.iter().map(text).collect();
        assert_eq!(texts, expected);
        for change in &found {
            let mut one_less = new.clone();
            restore(&old, &mut one_less, &change.setting);
            let mut left = found.clone();
            left.retain(|it| it.setting != change.setting);
            let settings = |all: &[Change]| -> Vec<_> {
                all.iter().map(|change| change.setting.clone()).collect()
            };
            assert_eq!(
                settings(&changes(&old, &one_less)),
                settings(&left),
                "{}",
                one_less.xml()
            );
        }
        for change in &found {
            restore(&old, &mut new, &change.setting);
        }
        assert!(is_same_network(&old, &new), "{}", new.xml());
    }

    fn ipv4(network: &mut NetworkDef, change: impl Fn(&mut NetworkAddress<&mut Element>)) {
        change(&mut network.addresses_mut().next().unwrap());
    }

    #[test]
    fn every_change_goes_back() {
        check(|_| {}, &[]);
        check(
            |network| network.set_forward_mode(None),
            &["Mode: NAT → Isolated"],
        );
        check(
            |network| network.set_forward_mode(Some(&ForwardMode::Route)),
            &["Mode: NAT → Routed"],
        );
        check(
            |network| network.remove_addresses(&AddressFamily::Ipv4),
            &["IPv4 subnet: 192.168.122.0/24 → Off"],
        );
        let subnet = Subnet::parse("10.0.0.0/24").unwrap();
        check(
            |network| ipv4(network, |it| move_subnet(it, subnet).unwrap()),
            &["IPv4 subnet: 192.168.122.0/24 → 10.0.0.0/24"],
        );
        check(
            |network| ipv4(network, |it| it.set_dhcp_ranges(&[])),
            &["Address range (IPv4): 192.168.122.2 – 192.168.122.200 → Off"],
        );
        check(
            |network| {
                ipv4(network, |it| it.set_dhcp_hosts(Vec::new()));
                network.set_domain(Some("lan"));
            },
            &[
                "Static lease of 52:54:00:00:00:01: 192.168.122.10 → ",
                "Static lease of 52:54:00:00:00:02: 192.168.122.11 → ",
                "Settings that only the XML shows:  → ",
            ],
        );
        // All at once.
        check(
            |network| {
                network.set_forward_mode(None);
                network.set_bridge(Some("br7"));
                ipv4(network, |it| {
                    move_subnet(it, subnet).unwrap();
                    it.set_dhcp_ranges(&[("10.0.0.2", "10.0.0.9")]);
                    it.set_lease_time(None);
                    let mut hosts = vec![DhcpHost::new("52:54:00:00:00:03", "10.0.0.5")];
                    hosts.extend(it.dhcp_hosts().map(|it| DhcpHost(it.element().clone())));
                    hosts.pop();
                    it.set_dhcp_hosts(hosts);
                });
            },
            &[
                "Mode: NAT → Isolated",
                "IPv4 subnet: 192.168.122.0/24 → 10.0.0.0/24",
                "Address range (IPv4): 10.0.0.2 – 10.0.0.200 → 10.0.0.2 – 10.0.0.9",
                "Lease time (IPv4): 2 h → Default",
                "Static lease of 52:54:00:00:00:02: 10.0.0.11 → ",
                "Static lease of 52:54:00:00:00:03:  → 10.0.0.5",
                "Settings that only the XML shows:  → ",
            ],
        );
    }

    #[test]
    fn dhcp_does_not_wait_for_a_restart() {
        let stored = network();
        let mut state = NetworkState {
            uuid: String::new(),
            name: String::new(),
            active: true,
            persistent: true,
            autostart: false,
            definition: stored.clone(),
            live: Some(stored.clone()),
            needs_restart: false,
        };
        let mut draft = stored.clone();
        ipv4(&mut draft, |it| it.set_dhcp_ranges(&[]));
        assert_eq!(waiting(&state, &draft), []);
        draft.set_forward_mode(None);
        let settings = |state: &NetworkState| -> Vec<_> {
            let waits = waiting(state, &draft).into_iter();
            waits.map(|change| change.setting).collect()
        };
        assert_eq!(settings(&state), [Setting::Mode]);
        // It was stored, but the running network did not take it over.
        state.definition = draft.clone();
        let ranges = Setting::Ranges(AddressFamily::Ipv4);
        assert_eq!(settings(&state), [Setting::Mode, ranges]);
        state.live = None;
        assert_eq!(settings(&state), []);
    }
}
