// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The arithmetic of IP subnets.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use virtual_commando_xml::{AddressFamily, Element, NetworkAddress};

/// The addresses that start with the same bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Subnet {
    base: IpAddr,
    prefix: u32,
}

impl Subnet {
    /// The subnet with `prefix` bits that `address` is in.
    pub fn around(address: IpAddr, prefix: u32) -> Option<Self> {
        let length = bits(address);
        if prefix > length {
            return None;
        }
        let host_bits = length - prefix;
        let number = to_number(address);
        let base = number
            .checked_shr(host_bits)
            .and_then(|it| it.checked_shl(host_bits));
        Some(Self {
            base: from_number(base.unwrap_or(0), address.is_ipv4()),
            prefix,
        })
    }

    pub fn of(address: &NetworkAddress<&Element>) -> Option<Self> {
        let ip: IpAddr = address.address()?.parse().ok()?;
        // libvirt takes the whole address then.
        let prefix = address.prefix_length().unwrap_or(bits(ip));
        Self::around(ip, prefix)
    }

    /// Reads `192.168.100.0/24`. The address can be any of the subnet.
    pub fn parse(text: &str) -> Option<Self> {
        let (address, prefix) = text.trim().split_once('/')?;
        Self::around(address.trim().parse().ok()?, prefix.trim().parse().ok()?)
    }

    pub fn family(&self) -> AddressFamily {
        if self.base.is_ipv4() {
            AddressFamily::Ipv4
        } else {
            AddressFamily::Ipv6
        }
    }

    pub fn prefix(&self) -> u32 {
        self.prefix
    }

    fn first(&self) -> u128 {
        to_number(self.base)
    }

    fn last(&self) -> u128 {
        let host_bits = bits(self.base) - self.prefix;
        let mask = 1_u128.checked_shl(host_bits).map_or(u128::MAX, |it| it - 1);
        self.first() | mask
    }

    pub fn contains(&self, address: IpAddr) -> bool {
        let same_family = address.is_ipv4() == self.base.is_ipv4();
        same_family && (self.first()..=self.last()).contains(&to_number(address))
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.contains(other.base) || other.contains(self.base)
    }

    /// Whether a computer can have it. The first and last IPv4 address of a
    /// subnet have other meanings.
    pub fn is_usable(&self, address: IpAddr) -> bool {
        let number = to_number(address);
        self.contains(address)
            && (address.is_ipv6() || (number != self.first() && number != self.last()))
    }

    /// The address that the host gets, which is the first one.
    pub fn host_address(&self) -> IpAddr {
        from_number(self.first() + 1, self.base.is_ipv4())
    }

    /// The first and last address for the guests. `None` if there is no space.
    pub fn guest_range(&self) -> Option<(IpAddr, IpAddr)> {
        let is_ipv4 = self.base.is_ipv4();
        let first = self.first() + 2;
        // DHCP needs no more than that, and libvirt refuses huge ranges.
        let last = (self.last() - 1).min(first + 0xfffd);
        (bits(self.base) - self.prefix >= 2 && first <= last)
            .then(|| (from_number(first, is_ipv4), from_number(last, is_ipv4)))
    }

    /// The address with the same place in `other`, if there is one.
    pub fn move_to(&self, address: IpAddr, other: &Self) -> Option<IpAddr> {
        if !self.contains(address) || self.base.is_ipv4() != other.base.is_ipv4() {
            return None;
        }
        let number = other
            .first()
            .checked_add(to_number(address) - self.first())?;
        let moved = (number <= other.last()).then(|| from_number(number, other.base.is_ipv4()))?;
        other.is_usable(moved).then_some(moved)
    }

    /// The next `192.168.x.0/24` that has nothing in common with `taken`.
    pub fn next_free(taken: &[Self]) -> Option<Self> {
        // 100 is where people expect virtual networks to begin, and most
        // routers at home are below.
        (100..=254).chain(1..100).find_map(|part| {
            let subnet = Self::around(Ipv4Addr::new(192, 168, part, 0).into(), 24)?;
            let is_free = !taken.iter().any(|taken| taken.overlaps(&subnet));
            is_free.then_some(subnet)
        })
    }
}

impl fmt::Display for Subnet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.base, self.prefix)
    }
}

fn bits(address: IpAddr) -> u32 {
    if address.is_ipv4() { 32 } else { 128 }
}

fn to_number(address: IpAddr) -> u128 {
    match address {
        IpAddr::V4(address) => u32::from(address).into(),
        IpAddr::V6(address) => address.into(),
    }
}

fn from_number(number: u128, is_ipv4: bool) -> IpAddr {
    if is_ipv4 {
        Ipv4Addr::from(number as u32).into()
    } else {
        Ipv6Addr::from(number).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subnet(text: &str) -> Subnet {
        Subnet::parse(text).unwrap()
    }

    fn range(text: &str) -> Option<String> {
        let (first, last) = subnet(text).guest_range()?;
        Some(format!("{first} {last}"))
    }

    #[test]
    fn subnets_are_read_and_written() {
        for (text, same) in [
            ("192.168.100.0/24", "192.168.100.0/24"),
            (" 10.1.2.3 / 8 ", "10.0.0.0/8"),
            ("1.2.3.4/0", "0.0.0.0/0"),
            ("fd00:1::5/64", "fd00:1::/64"),
            ("::1/0", "::/0"),
        ] {
            assert_eq!(subnet(text).to_string(), same);
        }
        for wrong in ["", "10.0.0.0", "10.0.0/8", "10.0.0.0/33", "a/24", "::/129"] {
            assert_eq!(Subnet::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn guests_get_what_the_host_leaves() {
        assert_eq!(
            subnet("192.168.7.0/24").host_address().to_string(),
            "192.168.7.1"
        );
        assert_eq!(
            range("192.168.7.0/24").unwrap(),
            "192.168.7.2 192.168.7.254"
        );
        assert_eq!(range("192.168.7.0/30").unwrap(), "192.168.7.2 192.168.7.2");
        assert_eq!(range("192.168.7.0/31"), None);
        assert_eq!(range("192.168.7.0/32"), None);
        assert_eq!(range("fd00::/64").unwrap(), "fd00::2 fd00::ffff");
        assert_eq!(range("::/0").unwrap(), "::2 ::ffff");
        let subnet = subnet("192.168.7.0/24");
        for (address, usable) in [
            ("192.168.7.0", false),
            ("192.168.7.1", true),
            ("192.168.7.255", false),
            ("192.168.8.1", false),
            ("::1", false),
        ] {
            assert_eq!(
                subnet.is_usable(address.parse().unwrap()),
                usable,
                "{address}"
            );
        }
    }

    #[test]
    fn addresses_move_with_their_subnet() {
        let moved = |address: &str, from: &str, to: &str| {
            let moved = subnet(from).move_to(address.parse().unwrap(), &subnet(to));
            moved.map(|address| address.to_string())
        };
        let (small, large) = ("10.0.0.0/28", "192.168.7.0/24");
        assert_eq!(moved("10.0.0.9", small, large).unwrap(), "192.168.7.9");
        assert_eq!(moved("192.168.7.9", large, small).unwrap(), "10.0.0.9");
        assert_eq!(moved("192.168.7.20", large, small), None);
        // It would be the broadcast address.
        assert_eq!(moved("192.168.7.15", large, small), None);
        assert_eq!(moved("10.1.0.9", small, large), None);
        assert_eq!(moved("10.0.0.9", small, "fd00::/64"), None);
    }

    #[test]
    fn the_next_free_subnet_touches_no_other() {
        let taken = [
            subnet("192.168.100.0/24"),
            subnet("192.168.101.128/25"),
            subnet("fd00::/64"),
        ];
        assert_eq!(
            Subnet::next_free(&[]).unwrap().to_string(),
            "192.168.100.0/24"
        );
        assert_eq!(
            Subnet::next_free(&taken).unwrap().to_string(),
            "192.168.102.0/24"
        );
        assert_eq!(Subnet::next_free(&[subnet("192.168.0.0/16")]), None);
        let upper = [subnet("192.168.64.0/18"), subnet("192.168.128.0/17")];
        assert_eq!(
            Subnet::next_free(&upper).unwrap().to_string(),
            "192.168.1.0/24"
        );
    }
}
