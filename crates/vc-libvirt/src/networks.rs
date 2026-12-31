// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Virtual networks: what the Networks page shows and does.

use std::net::IpAddr;

use gettextrs::gettext;
use virt::connect::Connect;
use virt::error::{Error, ErrorNumber};
use virt::network::Network;
use virt::sys;
use virtual_commando_core::{BoxFuture, ErrorKind, VcError};
use virtual_commando_xml::{
    AddressFamily, DhcpHost, Element, ForwardMode, NetworkAddress, NetworkDef,
};

use crate::call::Call;
use crate::connection::LibvirtConnection;
use crate::object_error::network as virt;
use crate::raw;
use crate::subnet::Subnet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkState {
    pub uuid: String,
    pub name: String,
    pub active: bool,
    /// Whether it is still there after it stops.
    pub persistent: bool,
    pub autostart: bool,
    /// What it starts with the next time.
    pub definition: NetworkDef,
    /// What it runs with now, without what libvirt adds. `None` if that is all
    /// there is.
    pub live: Option<NetworkDef>,
    /// Whether it runs with other settings than those in `definition`.
    pub needs_restart: bool,
}

impl NetworkState {
    fn read(network: &Network) -> Result<Self, VcError> {
        let active = network.is_active().map_err(virt)?;
        let persistent = network.is_persistent().map_err(virt)?;
        let live = parse(network.xml_desc(0).map_err(virt)?)?;
        let definition = if active && persistent {
            stored(network)?
        } else {
            live.clone()
        };
        Ok(Self {
            uuid: network.uuid_string().map_err(virt)?,
            name: network.name().map_err(virt)?,
            active,
            persistent,
            // One that is gone after it stops can't start by itself.
            autostart: persistent && network.autostart().map_err(virt)?,
            needs_restart: !is_same_network(&live, &definition),
            live: (active && persistent).then(|| without_state(&live)),
            definition,
        })
    }
}

/// An address that DHCP has given to a guest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub mac: Option<String>,
    pub address: IpAddr,
    /// What the guest calls itself.
    pub hostname: Option<String>,
    /// In seconds since 1970. `None` if it never ends.
    pub expires: Option<i64>,
}

fn parse(xml: String) -> Result<NetworkDef, VcError> {
    NetworkDef::parse(xml).map_err(|error| VcError::internal(error.to_string()))
}

/// The settings for the next start.
fn stored(network: &Network) -> Result<NetworkDef, VcError> {
    let xml = match network.xml_desc(sys::VIR_NETWORK_XML_INACTIVE) {
        // The test driver does not know the flag, and changes a running
        // network at once.
        Err(error) if error.code().is(ErrorNumber::InvalidArg) => network.xml_desc(0),
        xml => xml,
    };
    parse(xml.map_err(virt)?)
}

/// Without what libvirt adds while the network runs.
fn without_state(definition: &NetworkDef) -> NetworkDef {
    let mut definition = definition.clone();
    let root = definition.element_mut();
    root.remove_attribute("connections");
    if let Some(forward) = root.find_mut("forward") {
        for interface in forward.elements_mut() {
            interface.remove_attribute("connections");
        }
        // The ports that NAT uses if nothing is set.
        let port = |name| forward.get(name);
        let is_default = forward
            .find("nat")
            .is_some_and(|nat| nat.elements().count() == 1)
            && port("nat/port@start") == Some("1024")
            && port("nat/port@end") == Some("65535");
        if is_default {
            forward.remove("nat");
        }
    }
    definition
}

/// Whether a network would run in the same way with both. The spaces and the
/// order of the parts make no difference.
pub fn is_same_network(one: &NetworkDef, other: &NetworkDef) -> bool {
    let parts = |definition: &NetworkDef| {
        let mut definition = without_state(definition);
        for mut address in definition.addresses_mut() {
            let hosts = address.dhcp_hosts();
            let mut hosts: Vec<_> = hosts.map(|it| DhcpHost(it.element().clone())).collect();
            hosts.sort_by_cached_key(|host| host.element().to_pretty_string());
            address.set_dhcp_hosts(hosts);
        }
        let parts = definition.element().elements();
        let mut parts: Vec<_> = parts.map(Element::to_pretty_string).collect();
        parts.sort();
        parts
    };
    parts(one) == parts(other)
}

fn lookup(connect: &Connect, uuid: &str) -> Result<Network, VcError> {
    connect.lookup_network_by_uuid_string(uuid).map_err(virt)
}

fn list(connect: &Connect) -> Result<Vec<NetworkState>, VcError> {
    let mut found = Vec::new();
    for network in connect.list_all_networks(0).map_err(virt)? {
        match NetworkState::read(&network) {
            Ok(state) => found.push(state),
            // It was deleted just now.
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    // The one that most people have comes first.
    found.sort_by_key(|network| {
        let name = network.name.to_lowercase();
        (name != "default", name, network.uuid.clone())
    });
    Ok(found)
}

/// The subnets that the host uses already.
fn taken(connect: &Connect) -> Vec<Subnet> {
    let networks = list(connect).unwrap_or_default();
    let mut taken: Vec<_> = networks
        .iter()
        .flat_map(|network| network.definition.addresses())
        .filter_map(|address| Subnet::of(&address))
        .collect();
    // libvirt can't tell those of another host.
    if connect.uri().is_ok_and(|uri| uri.contains(":///")) {
        let addresses = raw::host_addresses().into_iter();
        // Nearly every home network is that big.
        taken.extend(addresses.filter_map(|(_, address)| Subnet::around(address, 24)));
    }
    taken
}

fn create(
    connect: &Connect,
    definition: &NetworkDef,
    start: bool,
    autostart: bool,
) -> Result<String, VcError> {
    let name = definition.name().unwrap_or_default();
    // Defining it again would change the other one if the UUID matches too.
    if connect.lookup_network_by_name(name).is_ok() {
        return Err(VcError::new(
            ErrorKind::Conflict,
            gettext("There is already a virtual network with this name"),
        ));
    }
    let network = connect
        .define_network_xml(&definition.xml())
        .map_err(virt)?;
    let result = (|| {
        if start {
            network.create()?;
        }
        if autostart {
            network.set_autostart(true)?;
        }
        network.uuid_string()
    })();
    result.map_err(|error| {
        // It would stay there without having worked once.
        let _ = network.destroy();
        if let Err(error) = network.undefine() {
            tracing::warn!("Could not remove a new network: {error}");
        }
        virt(error)
    })
}

/// Stores `new` in place of `old`, and gives a running network what it can
/// take over without a restart.
fn change(
    connect: &Connect,
    uuid: &str,
    old: &NetworkDef,
    new: &NetworkDef,
) -> Result<(), VcError> {
    let network = lookup(connect, uuid)?;
    if stored(&network)? != *old {
        return Err(VcError::new(
            ErrorKind::Conflict,
            gettext("Another program changed this virtual network. Nothing was saved."),
        ));
    }
    // With another one, libvirt would make a new network.
    if new.uuid() != Some(uuid) || new.name() != old.name() {
        return Err(VcError::new(
            ErrorKind::Unsupported,
            gettext(
                "libvirt can't change the name or the UUID of a virtual network. Add a new one instead.",
            ),
        ));
    }
    connect.define_network_xml(&new.xml()).map_err(virt)?;
    if network.is_active().map_err(virt)? {
        let live = parse(network.xml_desc(0).map_err(virt)?)?;
        if let Err(error) = update_dhcp(&network, &live, new) {
            // `needs_restart` tells the user.
            tracing::info!("The running network can't take over a change: {error}");
        }
    }
    Ok(())
}

/// libvirt can change nothing else of a running network that this app shows.
fn update_dhcp(network: &Network, live: &NetworkDef, new: &NetworkDef) -> Result<(), Error> {
    let update = |command, section, index: usize, element: &Element| {
        network.update(
            command,
            section,
            index as i32,
            &element.to_string(),
            sys::VIR_NETWORK_UPDATE_AFFECT_LIVE,
        )
    };
    for (index, (old, new)) in live.addresses().zip(new.addresses()).enumerate() {
        if Subnet::of(&old) != Subnet::of(&new) {
            continue;
        }
        for (name, section) in [
            ("range", sys::VIR_NETWORK_SECTION_IP_DHCP_RANGE),
            ("host", sys::VIR_NETWORK_SECTION_IP_DHCP_HOST),
        ] {
            let of = |address: &Element| -> Vec<Element> {
                let dhcp = address.find("dhcp").into_iter();
                let all = dhcp.flat_map(Element::elements);
                all.filter(|it| it.name() == name).cloned().collect()
            };
            let (old, new) = (of(old.element()), of(new.element()));
            let is_in = |list: &[Element], element: &Element| {
                let text = element.to_pretty_string();
                list.iter().any(|it| it.to_pretty_string() == text)
            };
            // First, because a new one can have the same address.
            for element in old.iter().filter(|it| !is_in(&new, it)) {
                update(
                    sys::VIR_NETWORK_UPDATE_COMMAND_DELETE,
                    section,
                    index,
                    element,
                )?;
            }
            for element in new.iter().filter(|it| !is_in(&old, it)) {
                update(
                    sys::VIR_NETWORK_UPDATE_COMMAND_ADD_LAST,
                    section,
                    index,
                    element,
                )?;
            }
        }
    }
    Ok(())
}

fn delete(connect: &Connect, uuid: &str) -> Result<(), VcError> {
    let network = lookup(connect, uuid)?;
    // The last thing that refers to a network that isn't stored is itself.
    let persistent = network.is_persistent().map_err(virt)?;
    if network.is_active().map_err(virt)? {
        network.destroy().map_err(virt)?;
    }
    if persistent {
        network.undefine().map_err(virt)?;
    }
    Ok(())
}

fn leases(connect: &Connect, uuid: &str) -> Result<Vec<Lease>, VcError> {
    let network = lookup(connect, uuid)?;
    let mut leases = match raw::leases(&network) {
        Ok(leases) => leases,
        // Only networks with DHCP have them, and only while they run.
        Err(error)
            if [ErrorNumber::OperationInvalid, ErrorNumber::NoSupport]
                .iter()
                .any(|code| error.code().is(*code)) =>
        {
            Vec::new()
        }
        Err(error) => return Err(virt(error)),
    };
    leases.sort_by_key(|lease| lease.address);
    Ok(leases)
}

/// A new network for the page's presets: NAT or, without a mode, isolated. The
/// host has the first address, and the guests get the others by DHCP.
pub fn new_network(name: &str, mode: Option<&ForwardMode>, subnet: Subnet) -> NetworkDef {
    let mut definition = NetworkDef::new(name);
    definition.set_forward_mode(mode);
    add_subnet(&mut definition, subnet);
    definition
}

/// A new network with the settings of `definition`. What can only be there once
/// is different: each subnet moves to one that `next_subnet` gives for its
/// family, and libvirt chooses the rest.
pub fn clone_network(
    definition: &NetworkDef,
    name: &str,
    mut next_subnet: impl FnMut(&AddressFamily) -> Option<Subnet>,
) -> NetworkDef {
    let mut new = without_state(definition);
    new.set_name(Some(name));
    new.set_uuid(None);
    new.set_mac(None);
    let mode = new.forward_mode();
    // The other modes use a device of the host.
    if matches!(
        mode,
        None | Some(ForwardMode::Nat | ForwardMode::Route | ForwardMode::Open)
    ) {
        new.set_bridge(None);
    }
    for mut address in new.addresses_mut() {
        let Some(subnet) = next_subnet(&address.family_or_default()) else {
            continue;
        };
        // A smaller subnet can have no place for some of the static leases.
        while let Err(lease) = move_subnet(&mut address, subnet) {
            let hosts = address.dhcp_hosts();
            let hosts = hosts.filter(|host| host.ip() != Some(&*lease));
            let hosts = hosts.map(|host| DhcpHost(host.element().clone())).collect();
            address.set_dhcp_hosts(hosts);
        }
    }
    new
}

/// Adds a subnet with DHCP for all of it.
pub fn add_subnet(definition: &mut NetworkDef, subnet: Subnet) {
    let host = subnet.host_address().to_string();
    let mut address = NetworkAddress::new(&subnet.family(), &host, subnet.prefix());
    if let Some((first, last)) = subnet.guest_range() {
        address.set_dhcp_ranges(&[(&first.to_string(), &last.to_string())]);
    }
    definition.add_address(address);
}

/// Moves an address of the host with its DHCP to another subnet. Fails without
/// a change if a static lease has no place there.
pub fn move_subnet(address: &mut NetworkAddress<&mut Element>, new: Subnet) -> Result<(), String> {
    let old = Subnet::of(&NetworkAddress(address.element()));
    let moved = |text: &str| -> Option<String> {
        let address = old?.move_to(text.parse().ok()?, &new)?;
        Some(address.to_string())
    };
    let mut hosts = Vec::new();
    for host in address.dhcp_hosts() {
        let mut host = DhcpHost(host.element().clone());
        if let Some(ip) = host.ip().map(str::to_owned) {
            let ip = moved(&ip).ok_or(ip)?;
            host.set_ip(Some(&ip));
        }
        hosts.push(host);
    }
    let old_ranges = address.dhcp_ranges();
    let all = old.and_then(|old| old.guest_range());
    let all = all.map(|(first, last)| (first.to_string(), last.to_string()));
    let mut ranges = Vec::new();
    for (start, end) in &old_ranges {
        let is_all = all
            .as_ref()
            .is_some_and(|all| (&*all.0, &*all.1) == (*start, *end));
        let range = moved(start).zip(moved(end)).filter(|_| !is_all);
        let whole = || {
            let (first, last) = new.guest_range()?;
            Some((first.to_string(), last.to_string()))
        };
        ranges.extend(range.or_else(whole));
    }
    ranges.dedup();
    let ip = address.address().and_then(moved);
    address.set_address(Some(&ip.unwrap_or_else(|| new.host_address().to_string())));
    address.set_netmask(None);
    address.set_prefix(Some(new.prefix()));
    let ranges: Vec<_> = ranges
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    address.set_dhcp_ranges(&ranges);
    address.set_dhcp_hosts(hosts);
    Ok(())
}

/// Whether DHCP keeps the address of this lease for the guest.
pub fn is_static(definition: &NetworkDef, lease: &Lease) -> bool {
    let is_same = |host: DhcpHost<&Element>| {
        let has_mac = lease.mac.as_deref().zip(host.mac());
        has_mac.is_none_or(|(one, other)| one.eq_ignore_ascii_case(other))
            && host.ip().and_then(|ip| ip.parse().ok()) == Some(lease.address)
    };
    definition
        .addresses()
        .any(|address| address.dhcp_hosts().any(is_same))
}

type Answer<T> = BoxFuture<'static, Result<T, VcError>>;

/// Virtual networks. They have events, see `ObjectKind::Network`, except for
/// autostart and the leases.
impl LibvirtConnection {
    pub fn networks(&self) -> Answer<Vec<NetworkState>> {
        self.call(Call::poll("list networks"), list)
    }

    /// The next `192.168.x.0/24` that nothing on the host uses.
    pub fn free_subnet(&self) -> Answer<Option<Subnet>> {
        self.call(Call::read("find a free subnet"), |connect| {
            Ok(Subnet::next_free(&taken(connect)))
        })
    }

    /// Returns the UUID of the new network. If it does not start, it is not
    /// there afterwards.
    pub fn create_network(
        &self,
        definition: NetworkDef,
        start: bool,
        autostart: bool,
    ) -> Answer<String> {
        self.call(Call::change("create network"), move |connect| {
            create(connect, &definition, start, autostart)
        })
    }

    /// `old` is what the user saw. If the network is different by now, nothing
    /// changes.
    pub fn change_network(&self, uuid: &str, old: NetworkDef, new: NetworkDef) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("change network"), move |connect| {
            change(connect, &uuid, &old, &new)
        })
    }

    pub fn start_network(&self, uuid: &str) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("start network"), move |connect| {
            lookup(connect, &uuid)?.create().map_err(virt)
        })
    }

    /// Running VMs lose their connection to it.
    pub fn stop_network(&self, uuid: &str) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("stop network"), move |connect| {
            lookup(connect, &uuid)?.destroy().map_err(virt)
        })
    }

    pub fn restart_network(&self, uuid: &str) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("restart network"), move |connect| {
            let network = lookup(connect, &uuid)?;
            network.destroy().map_err(virt)?;
            network.create().map_err(virt)
        })
    }

    pub fn set_network_autostart(&self, uuid: &str, autostart: bool) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("set network autostart"), move |connect| {
            let network = lookup(connect, &uuid)?;
            network.set_autostart(autostart).map_err(virt)
        })
    }

    /// Stops it first.
    pub fn delete_network(&self, uuid: &str) -> Answer<()> {
        let uuid = uuid.to_owned();
        self.call(Call::change("delete network"), move |connect| {
            delete(connect, &uuid)
        })
    }

    /// The addresses that the guests have now. There are no events for them.
    pub fn leases(&self, uuid: &str) -> Answer<Vec<Lease>> {
        let uuid = uuid.to_owned();
        self.call(Call::poll("read leases"), move |connect| {
            leases(connect, &uuid)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_has_its_own_addresses() {
        let network = "<network connections='1'><name>a</name><uuid>1</uuid><forward mode='nat'/>\
             <bridge name='virbr0' stp='on'/><mac address='52:54:00:00:00:01'/>\
             <domain name='lan'/><ip address='10.0.0.1' prefix='16'><dhcp>\
             <range start='10.0.0.2' end='10.0.0.99'/>\
             <host mac='52:54:00:00:00:02' ip='10.0.0.7'/>\
             <host mac='52:54:00:00:00:03' ip='10.0.9.7'/></dhcp></ip></network>";
        let network = parse(network.into()).unwrap();
        let subnet = Subnet::parse("192.168.100.0/24");
        let new = clone_network(&network, "b", |_| subnet);
        assert_eq!((new.name(), new.uuid(), new.mac()), (Some("b"), None, None));
        assert_eq!((new.bridge(), new.domain()), (None, Some("lan")));
        assert_eq!(new.element().attribute("connections"), None);
        let address = new.addresses().next().unwrap();
        assert_eq!(address.address(), Some("192.168.100.1"));
        assert_eq!(address.dhcp_ranges(), [("192.168.100.2", "192.168.100.99")]);
        let hosts: Vec<_> = address.dhcp_hosts().collect();
        // The other one has no place there.
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].ip(), Some("192.168.100.7"));

        let bridged =
            "<network><name>a</name><forward mode='bridge'/><bridge name='br0'/></network>";
        let bridged = parse(bridged.into()).unwrap();
        assert_eq!(clone_network(&bridged, "b", |_| None).bridge(), Some("br0"));
    }

    #[test]
    fn what_libvirt_adds_is_no_change() {
        let stored = parse("<network><forward mode='nat'/></network>".into()).unwrap();
        let live = "<network connections='2'>\n  <forward mode='nat'>\n    <nat>\n      \
                    <port start='1024' end='65535'/>\n    </nat>\n  </forward>\n</network>";
        let live = parse(live.into()).unwrap();
        assert!(is_same_network(&live, &stored));
        let other = "<network><forward mode='nat'><nat><port start='1' end='9'/></nat>\
                     </forward></network>";
        let other = parse(other.into()).unwrap();
        assert!(!is_same_network(&other, &stored));
    }

    #[test]
    fn dhcp_moves_with_the_subnet() {
        let subnet = |text| Subnet::parse(text).unwrap();
        let mut network = new_network("a", None, subnet("10.0.0.0/24"));
        let mut address = network.addresses_mut().next().unwrap();
        address.set_dhcp_hosts(vec![DhcpHost::new("52:54:00:aa:00:01", "10.0.0.100")]);
        move_subnet(&mut address, subnet("192.168.7.0/24")).unwrap();
        assert_eq!(address.address(), Some("192.168.7.1"));
        assert_eq!(address.dhcp_ranges(), [("192.168.7.2", "192.168.7.254")]);
        let host = address.dhcp_hosts().next().unwrap();
        assert_eq!(host.ip(), Some("192.168.7.100"));

        // The whole subnet stays the whole subnet.
        address.set_dhcp_hosts(Vec::new());
        move_subnet(&mut address, subnet("10.0.0.0/16")).unwrap();
        assert_eq!(address.dhcp_ranges(), [("10.0.0.2", "10.0.255.254")]);
        address.set_dhcp_ranges(&[("10.0.0.50", "10.0.0.60")]);
        move_subnet(&mut address, subnet("10.9.0.0/24")).unwrap();
        assert_eq!(address.dhcp_ranges(), [("10.9.0.50", "10.9.0.60")]);

        address.set_dhcp_hosts(vec![DhcpHost::new("52:54:00:aa:00:01", "10.9.0.50")]);
        let before = address.element().clone();
        let result = move_subnet(&mut address, subnet("10.9.0.0/28"));
        assert_eq!(result, Err("10.9.0.50".into()));
        assert_eq!(*address.element(), before);
    }

    #[test]
    fn a_static_lease_has_the_same_card_and_address() {
        let subnet = Subnet::parse("10.0.0.0/24").unwrap();
        let mut network = new_network("a", None, subnet);
        let host = DhcpHost::new("52:54:00:AA:00:01", "10.0.0.9");
        for mut address in network.addresses_mut() {
            address.set_dhcp_hosts(vec![host.clone()]);
        }
        let lease = |mac: &str, address: &str| Lease {
            mac: Some(mac.into()),
            address: address.parse().unwrap(),
            hostname: None,
            expires: None,
        };
        let is_static = |mac, address| is_static(&network, &lease(mac, address));
        assert!(is_static("52:54:00:aa:00:01", "10.0.0.9"));
        assert!(!is_static("52:54:00:aa:00:01", "10.0.0.8"));
        assert!(!is_static("52:54:00:aa:00:02", "10.0.0.9"));
    }
}
