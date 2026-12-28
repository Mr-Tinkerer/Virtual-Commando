// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::borrow::{Borrow, BorrowMut};

use crate::fields::{document, element};
use crate::tree::Element;
use crate::value::values;

const NETWORK_ORDER: &[&str] = &[
    "name",
    "uuid",
    "title",
    "description",
    "metadata",
    "forward",
    "bridge",
    "mtu",
    "mac",
    "domain",
    "dns",
    "vlan",
    "bandwidth",
    "ip",
    "route",
    "portgroup",
];

values! {
    /// How a virtual network reaches the outside.
    ForwardMode {
        Nat = "nat",
        Route = "route",
        Open = "open",
        Bridge = "bridge",
        Private = "private",
        Vepa = "vepa",
        Passthrough = "passthrough",
        HostDevice = "hostdev",
    }

    AddressFamily {
        Ipv4 = "ipv4",
        Ipv6 = "ipv6",
    }
}

document! {
    /// The definition of a virtual network.
    NetworkDef root "network" also "forward@mode" "ip";

    name / set_name: str "name";
    uuid / set_uuid: str "uuid";
    title / set_title: str "title";
    description / set_description: str "description";
    /// The network card of the host that traffic has to leave through.
    forward_device / set_forward_device: str "forward@dev";
    bridge / set_bridge: str "bridge@name";
    stp / set_stp: on_off "bridge@stp";
    mac / set_mac: str "mac@address";
    /// The DNS domain that the guests are in.
    domain / set_domain: str "domain@name";
}

impl NetworkDef {
    pub fn new(name: &str) -> Self {
        let xml = Element::new("network").with("name", name).to_string();
        Self::parse(xml).expect("the text was escaped")
    }

    /// `None` for an isolated network.
    pub fn forward_mode(&self) -> Option<ForwardMode> {
        let forward = self.element().find("forward")?;
        // libvirt's default when there is only <forward/>.
        Some(forward.attribute("mode").unwrap_or("nat").into())
    }

    /// `None` isolates the network from the outside.
    pub fn set_forward_mode(&mut self, mode: Option<&ForwardMode>) {
        if self.forward_mode().as_ref() == mode {
            return;
        }
        let root = self.element_mut();
        let Some(mode) = mode else {
            root.remove("forward");
            return;
        };
        if root.find("forward").is_none() {
            root.insert_in_order(Element::new("forward"), NETWORK_ORDER);
        }
        let forward = root.find_or_add("forward");
        forward.set_attribute("mode", mode.as_str());
        if *mode != ForwardMode::Nat {
            // Address and port ranges, which only NAT has.
            forward.remove("nat");
        }
    }

    /// The host's addresses in this network, one for each subnet.
    pub fn addresses(&self) -> impl DoubleEndedIterator<Item = NetworkAddress<&Element>> {
        self.element()
            .elements()
            .filter(|child| child.name() == "ip")
            .map(NetworkAddress)
    }

    pub fn addresses_mut(
        &mut self,
    ) -> impl DoubleEndedIterator<Item = NetworkAddress<&mut Element>> {
        self.element_mut()
            .elements_mut()
            .filter(|child| child.name() == "ip")
            .map(NetworkAddress)
    }

    pub fn add_address(&mut self, address: NetworkAddress<Element>) {
        self.element_mut().insert_in_order(address.0, NETWORK_ORDER);
    }

    /// Removes the subnets of one family.
    pub fn remove_addresses(&mut self, family: &AddressFamily) {
        self.element_mut().remove_all(|child| {
            child.name() == "ip" && NetworkAddress(child).family_or_default() == *family
        });
    }
}

element! {
    /// A subnet of a virtual network.
    NetworkAddress at "network/ip"
        also "dhcp" "dhcp/range@start" "dhcp/range@end"
        "dhcp/range/lease@expiry" "dhcp/range/lease@unit" "dhcp/host";
    family / set_family: [AddressFamily] "@family";
    address / set_address: str "@address";
    netmask / set_netmask: str "@netmask";
    /// The other way to write the netmask, and the only one for IPv6.
    prefix / set_prefix: [u32] "@prefix";
}

impl<E: Borrow<Element>> NetworkAddress<E> {
    pub fn family_or_default(&self) -> AddressFamily {
        self.family().unwrap_or(AddressFamily::Ipv4)
    }

    /// The length of the subnet's prefix, however it is written.
    pub fn prefix_length(&self) -> Option<u32> {
        self.prefix().or_else(|| {
            let netmask: std::net::Ipv4Addr = self.netmask()?.parse().ok()?;
            Some(u32::from(netmask).leading_ones())
        })
    }

    /// The first and last address of each range that DHCP hands out.
    pub fn dhcp_ranges(&self) -> Vec<(&str, &str)> {
        let dhcp = self.element().find("dhcp");
        dhcp.into_iter()
            .flat_map(Element::elements)
            .filter(|child| child.name() == "range")
            .filter_map(|range| Some((range.attribute("start")?, range.attribute("end")?)))
            .collect()
    }

    /// How long a guest keeps its address without asking again, in seconds.
    /// 0 means forever, and `None` libvirt's default of an hour.
    pub fn lease_time(&self) -> Option<u64> {
        let lease = self.element().find("dhcp/range/lease")?;
        let time: u64 = lease.attribute("expiry")?.parse().ok()?;
        let unit = match lease.attribute("unit") {
            Some("seconds") => 1,
            Some("hours") => 60 * 60,
            _ => 60,
        };
        time.checked_mul(unit)
    }

    /// The addresses that are reserved for one guest each.
    pub fn dhcp_hosts(&self) -> impl Iterator<Item = DhcpHost<&Element>> {
        let dhcp = self.element().find("dhcp");
        dhcp.into_iter()
            .flat_map(Element::elements)
            .filter(|child| child.name() == "host")
            .map(DhcpHost)
    }
}

impl NetworkAddress<Element> {
    pub fn new(family: &AddressFamily, address: &str, prefix: u32) -> Self {
        let mut element = Element::new("ip");
        if *family != AddressFamily::Ipv4 {
            element.set_attribute("family", family.as_str());
        }
        Self(
            element
                .with("@address", address)
                .with("@prefix", &prefix.to_string()),
        )
    }
}

impl<E: BorrowMut<Element>> NetworkAddress<E> {
    /// Without ranges and reserved addresses, there is no DHCP.
    pub fn set_dhcp_ranges(&mut self, ranges: &[(&str, &str)]) {
        if self.dhcp_ranges() == ranges {
            return;
        }
        // The rest of a range stays, such as its lease time.
        let dhcp = self.element().find("dhcp").into_iter();
        let old = dhcp.flat_map(Element::elements);
        let old: Vec<_> = old.filter(|it| it.name() == "range").cloned().collect();
        self.change_dhcp("range", |dhcp| {
            for (index, (start, end)) in ranges.iter().enumerate() {
                let range = old.get(index).or(old.first()).cloned();
                let mut range = range.unwrap_or_else(|| Element::new("range"));
                range.set_attribute("start", start);
                range.set_attribute("end", end);
                dhcp.insert_in_order(range, &["range", "host"]);
            }
        });
    }

    /// For all ranges, in seconds. See `lease_time`.
    pub fn set_lease_time(&mut self, seconds: Option<u64>) {
        if self.lease_time() == seconds {
            return;
        }
        let Some(dhcp) = self.element_mut().find_mut("dhcp") else {
            return;
        };
        for range in dhcp.elements_mut().filter(|it| it.name() == "range") {
            range.remove("lease");
            if let Some(seconds) = seconds {
                let (time, unit) = match seconds {
                    time if time % 3600 == 0 => (time / 3600, "hours"),
                    time if time % 60 == 0 => (time / 60, "minutes"),
                    time => (time, "seconds"),
                };
                let lease = range.find_or_add("lease");
                lease.set_attribute("expiry", &time.to_string());
                lease.set_attribute("unit", unit);
            }
        }
    }

    pub fn set_dhcp_hosts(&mut self, hosts: Vec<DhcpHost<Element>>) {
        self.change_dhcp("host", |dhcp| {
            for host in hosts {
                dhcp.insert_in_order(host.0, &["range", "host"]);
            }
        });
    }

    fn change_dhcp(&mut self, replaced: &str, add: impl FnOnce(&mut Element)) {
        let dhcp = self.element_mut().find_or_add("dhcp");
        dhcp.remove_all(|child| child.name() == replaced);
        add(dhcp);
        if dhcp.is_empty() {
            self.element_mut().remove("dhcp");
        }
    }
}

element! {
    /// An address that DHCP always gives to the same guest.
    DhcpHost at "network/ip/dhcp/host";
    mac / set_mac: str "@mac";
    name / set_name: str "@name";
    ip / set_ip: str "@ip";
    /// Identifies an IPv6 guest, which has no `mac` here.
    id / set_id: str "@id";
}

impl DhcpHost<Element> {
    pub fn new(mac: &str, ip: &str) -> Self {
        Self(Element::new("host").with("@mac", mac).with("@ip", ip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: &str = "<network>
  <name>default</name>
  <forward mode='nat'>
    <nat>
      <port start='1024' end='65535'/>
    </nat>
  </forward>
  <bridge name='virbr0' stp='on' delay='0'/>
  <ip address='192.168.122.1' netmask='255.255.255.0'>
    <dhcp>
      <range start='192.168.122.2' end='192.168.122.254'/>
      <host mac='52:54:00:00:00:01' name='web' ip='192.168.122.10'/>
    </dhcp>
  </ip>
</network>
";

    #[test]
    fn the_default_network_is_read() {
        let mut network = NetworkDef::parse(DEFAULT).unwrap();
        assert_eq!(network.forward_mode(), Some(ForwardMode::Nat));
        assert_eq!(
            (network.bridge(), network.stp()),
            (Some("virbr0"), Some(true))
        );
        let address = network.addresses().next().unwrap();
        assert_eq!(address.family_or_default(), AddressFamily::Ipv4);
        assert_eq!(address.prefix_length(), Some(24));
        let range = ("192.168.122.2", "192.168.122.254");
        assert_eq!(address.dhcp_ranges(), [range]);
        assert_eq!(address.dhcp_hosts().next().unwrap().name(), Some("web"));

        let mut address = network.addresses_mut().next().unwrap();
        address.set_dhcp_ranges(&[range]);
        assert_eq!(network.xml(), DEFAULT);
        let mut address = network.addresses_mut().next().unwrap();
        address.set_dhcp_ranges(&[]);
        assert_eq!(address.dhcp_hosts().count(), 1);
        address.set_dhcp_hosts(Vec::new());
        assert!(address.element().find("dhcp").is_none());
        network.set_forward_mode(None);
        assert_eq!(network.forward_mode(), None);
    }

    #[test]
    fn a_lease_time_survives_other_ranges() {
        let mut network = NetworkDef::parse(DEFAULT).unwrap();
        let mut address = network.addresses_mut().next().unwrap();
        assert_eq!(address.lease_time(), None);
        for (seconds, xml) in [
            (90, "expiry='90' unit='seconds'"),
            (120, "expiry='2' unit='minutes'"),
            (7200, "expiry='2' unit='hours'"),
            (0, "expiry='0' unit='hours'"),
        ] {
            address.set_lease_time(Some(seconds));
            assert_eq!(address.lease_time(), Some(seconds));
            assert!(address.element().to_string().contains(xml), "{xml}");
        }
        let ranges = [
            ("192.168.122.5", "192.168.122.9"),
            ("192.168.122.20", "192.168.122.29"),
        ];
        address.set_dhcp_ranges(&ranges);
        assert_eq!(address.dhcp_ranges(), ranges);
        assert_eq!(address.element().to_string().matches("<lease").count(), 2);
        address.set_lease_time(None);
        assert!(!address.element().to_string().contains("<lease"));
    }

    #[test]
    fn a_new_network_is_in_libvirts_order() {
        let mut network = NetworkDef::new("a & b");
        let mut address = NetworkAddress::new(&AddressFamily::Ipv4, "10.0.0.1", 24);
        address.set_dhcp_ranges(&[("10.0.0.2", "10.0.0.9")]);
        network.add_address(address);
        network.add_address(NetworkAddress::new(&AddressFamily::Ipv6, "fd00::1", 64));
        network.set_forward_mode(Some(&ForwardMode::Nat));
        assert_eq!(
            network.xml(),
            "<network>
  <name>a &amp; b</name>
  <forward mode='nat'/>
  <ip address='10.0.0.1' prefix='24'>
    <dhcp>
      <range start='10.0.0.2' end='10.0.0.9'/>
    </dhcp>
  </ip>
  <ip family='ipv6' address='fd00::1' prefix='64'/>
</network>"
        );
        network.remove_addresses(&AddressFamily::Ipv4);
        assert_eq!(network.addresses().count(), 1);
    }
}
