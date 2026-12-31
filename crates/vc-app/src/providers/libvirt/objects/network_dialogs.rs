// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Adds networks and static leases.

use std::cell::RefCell;
use std::net::IpAddr;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_libvirt::{NetworkState, Subnet, clone_network, new_network};
use virtual_commando_xml::{AddressFamily, DhcpHost, ForwardMode, NetworkAddress};

use super::network_editor::VcNetworkEditor;
use super::network_form::{address_problem, subnet_problem};
use super::networks::{VcNetworksPage, subnets};
use super::{CheckedRow, FormDialog, call, cards, free_name, name_problem, toast};
use crate::library::VcVm;
use crate::logging::steps::{self, N_, Step};

/// NAT or isolated. The others need more settings than the forms have.
pub fn mode_row() -> adw::ComboRow {
    let modes = gtk::StringList::new(&[&gettext("NAT"), &gettext("Isolated")]);
    let row = adw::ComboRow::builder()
        .title(gettext("Mode"))
        .model(&modes)
        .build();
    let explain = |row: &adw::ComboRow| {
        row.set_subtitle(&if row.selected() == 0 {
            gettext("Guests can use the network of the host, but others can't reach them")
        } else {
            gettext("Guests can only reach each other and the host")
        });
    };
    explain(&row);
    row.connect_selected_notify(explain);
    row
}

pub fn selected_mode(row: &adw::ComboRow) -> Option<ForwardMode> {
    (row.selected() == 0).then_some(ForwardMode::Nat)
}

pub fn add(page: &VcNetworksPage) {
    let form = FormDialog::new(&gettext("Add Network"), &gettext("_Add"));
    let networks = page.networks();
    let taken: Vec<String> = networks.iter().map(|it| it.name.clone()).collect();
    let others: Vec<Subnet> = networks
        .iter()
        .flat_map(|network| subnets(&network.definition))
        .collect();

    let name = CheckedRow::new(&gettext("Name"));
    let mode = mode_row();
    form.add_group("", &[name.row.upcast_ref(), mode.upcast_ref()]);
    let subnet = CheckedRow::new(&gettext("IPv4 subnet"));
    let dhcp = adw::SwitchRow::builder()
        .title(gettext("Give out addresses"))
        .subtitle(gettext("Guests get their address by DHCP"))
        .active(true)
        .build();
    let rows = [subnet.row.upcast_ref(), dhcp.upcast_ref()];
    form.add_group(&gettext("Addresses"), &rows);
    let autostart = adw::SwitchRow::builder()
        .title(gettext("Start with the host"))
        .active(true)
        .build();
    form.add_group("", &[autostart.upcast_ref()]);

    let suggest = {
        let taken = taken.clone();
        move |mode: &adw::ComboRow| {
            let is_nat = selected_mode(mode).is_some();
            let start = if is_nat { "nat" } else { "isolated" };
            free_name(start, |name| taken.iter().any(|other| other == name))
        }
    };
    // The name follows the mode until the user types another one.
    let last = RefCell::new(suggest(&mode));
    name.row.set_text(&last.borrow());
    let row = name.row.clone();
    let handler = mode.connect_selected_notify(move |mode| {
        let new = suggest(mode);
        if row.text() == last.borrow().as_str() {
            row.set_text(&new);
        }
        last.replace(new);
    });
    form.keep(&mode, handler);

    form.check(&[&name, &subnet], {
        let (name, subnet, others) = (name.clone(), subnet.clone(), others.clone());
        move || {
            let problem = name_problem(&name.text(), &taken);
            let is_named = name.show_problem(problem.as_deref());
            let problem = subnet_problem(&subnet.text(), &AddressFamily::Ipv4, &others);
            subnet.show_problem(problem.as_deref()) && is_named
        }
    });
    // The host may use some of the subnets for something else.
    let free = call(page.connection(), |libvirt| libvirt.free_subnet());
    let row = subnet.row.clone();
    steps::spawn(async move {
        let free = free.await.ok().flatten();
        let free = free.or_else(|| Subnet::next_free(&others));
        if let Some(free) = free.filter(|_| row.text().is_empty()) {
            row.set_text(&free.to_string());
        }
    });

    let step = {
        let name = name.clone();
        move || Step::new("network.create", N_("Add a network")).target(name.text())
    };
    let work = {
        let (page, name) = (page.clone(), name.clone());
        move || {
            let (page, name) = (page.clone(), name.text());
            let mode = selected_mode(&mode);
            let (has_dhcp, autostart) = (dhcp.is_active(), autostart.is_active());
            let subnet = Subnet::parse(&subnet.text()).expect("it was checked");
            tracing::info!(?mode, %subnet, has_dhcp, autostart, "new network");
            let mut definition = new_network(&name, mode.as_ref(), subnet);
            if !has_dhcp {
                for mut address in definition.addresses_mut() {
                    address.set_dhcp_ranges(&[]);
                }
            }
            let work = call(page.connection(), |libvirt| {
                libvirt.create_network(definition, true, autostart)
            });
            async move {
                work.await?;
                page.read();
                let text = gettext("The network “{name}” is running");
                toast(&page, &text.replace("{name}", &name));
                Ok(())
            }
        }
    };
    form.connect_accept(&gettext("Could Not Add the Network"), step, work);
    form.present(page, &name.row);
}

/// Opens the settings of a copy, which is only made when the user says so.
pub fn clone(page: &VcNetworksPage, network: &NetworkState) {
    let networks = page.networks();
    let name = free_name(&network.name, |name| {
        networks.iter().any(|other| other.name == name)
    });
    let mut taken: Vec<Subnet> = networks
        .iter()
        .flat_map(|network| subnets(&network.definition))
        .collect();
    let free = call(page.connection(), |libvirt| libvirt.free_subnet());
    let (page, network) = (page.clone(), network.clone());
    steps::spawn(async move {
        // The host may use some of the subnets for something else.
        let mut free = free.await.ok().flatten();
        let next = |family: &AddressFamily| {
            if *family == AddressFamily::Ipv6 {
                return random_subnet();
            }
            let next = free.take().or_else(|| Subnet::next_free(&taken));
            taken.extend(next);
            next
        };
        let definition = clone_network(&network.definition, &name, next);
        page.open_new(NetworkState {
            // It gets one from libvirt.
            uuid: String::new(),
            name,
            active: false,
            persistent: true,
            autostart: false,
            definition,
            live: None,
            needs_restart: false,
        });
    });
}

/// For IPv6. Nobody else has the same one, because it is random.
pub fn random_subnet() -> Option<Subnet> {
    let part = |max: i32| glib::random_int_range(0, max);
    let (a, b, c) = (part(0x100), part(0x10000), part(0x10000));
    Subnet::parse(&format!("fd{a:02x}:{b:x}:{c:x}::/64"))
}

/// The first address that no static lease has, or the one that the guest with
/// this card has now.
fn suggest_address(
    address: &NetworkAddress<&virtual_commando_xml::Element>,
    subnet: Subnet,
    leased: Option<IpAddr>,
) -> Option<IpAddr> {
    let used: Vec<IpAddr> = address
        .dhcp_hosts()
        .filter_map(|host| host.ip()?.parse().ok())
        .chain(address.address().and_then(|host| host.parse().ok()))
        .collect();
    if let Some(leased) = leased.filter(|it| subnet.contains(*it) && !used.contains(it)) {
        return Some(leased);
    }
    let (IpAddr::V4(first), IpAddr::V4(last)) = subnet.guest_range()? else {
        return None;
    };
    // Low ones are often taken by something that does not use DHCP.
    let all = u32::from(first)..=u32::from(last);
    let start = u32::from(first).saturating_add(8).min(u32::from(last));
    let mut candidates = (start..=u32::from(last)).chain(all);
    let is_free = |number: &u32| !used.contains(&std::net::Ipv4Addr::from(*number).into());
    let number = candidates.find(is_free)?;
    Some(std::net::Ipv4Addr::from(number).into())
}

fn mac_problem(text: &str, used: &[String]) -> Option<String> {
    let bytes: Vec<_> = text.split(':').collect();
    let is_byte = |byte: &&str| byte.len() == 2 && u8::from_str_radix(byte, 16).is_ok();
    if bytes.len() != 6 || !bytes.iter().all(is_byte) {
        Some(
            gettext("A MAC address looks like {example}").replace("{example}", "52:54:00:12:34:56"),
        )
    } else if used.contains(&text.to_lowercase()) {
        Some(gettext("This card already has a static lease"))
    } else {
        None
    }
}

/// Adds it to the settings that are open, which still have to be applied.
pub fn add_lease(editor: &VcNetworkEditor) {
    let (network, definition) = (editor.state(), editor.draft());
    let connection = editor.page().connection().clone();
    let address = definition.addresses().find_map(|address| {
        let subnet = Subnet::of(&address)?;
        (subnet.family() == AddressFamily::Ipv4).then_some((address, subnet))
    });
    let Some((address, subnet)) = address else {
        return;
    };
    let form = FormDialog::new(&gettext("Add Static Lease"), &gettext("_Add"));
    let used: Vec<String> = address
        .dhcp_hosts()
        .filter_map(|host| host.mac().map(str::to_lowercase))
        .collect();
    let used_addresses: Vec<IpAddr> = address
        .dhcp_hosts()
        .filter_map(|host| host.ip()?.parse().ok())
        .chain(address.address().and_then(|host| host.parse().ok()))
        .collect();
    let guests: Vec<(String, VcVm)> = cards(&connection, Some(&network.name))
        .into_iter()
        .filter(|(mac, _)| !used.contains(mac))
        .collect();

    // The last choice is for something that is no VM of this app.
    let mut labels: Vec<String> = guests
        .iter()
        .map(|(mac, vm)| format!("{} · {mac}", vm.display_name()))
        .collect();
    labels.push(gettext("Another device"));
    let labels: Vec<_> = labels.iter().map(String::as_str).collect();
    let guest = adw::ComboRow::builder()
        .title(gettext("Guest"))
        .model(&gtk::StringList::new(&labels))
        .visible(!guests.is_empty())
        .build();
    let mac = CheckedRow::new(&gettext("MAC address"));
    let ip = CheckedRow::new(&gettext("IP address"));
    let rows = [
        guest.upcast_ref(),
        mac.row.upcast_ref(),
        ip.row.upcast_ref(),
    ];
    let group = form.add_group("", &rows);
    group.set_description(Some(&gettext(
        "A running guest gets the new address when its lease ends, or when it restarts.",
    )));

    let macs: Vec<String> = guests.iter().map(|(mac, _)| mac.clone()).collect();
    let show_guest = {
        let mac = mac.clone();
        move |guest: &adw::ComboRow| {
            let known = macs.get(guest.selected() as usize);
            mac.row.set_text(known.map_or("", String::as_str));
            mac.row.set_visible(known.is_none());
        }
    };
    show_guest(&guest);
    let handler = guest.connect_selected_notify(show_guest);
    form.keep(&guest, handler);

    // Suggests an address for the card, until the user types another one.
    let suggest = {
        let definition = definition.clone();
        let last = RefCell::new(String::new());
        let (mac, ip) = (mac.clone(), ip.clone());
        move |leases: &[virtual_commando_libvirt::Lease]| {
            let card = mac.text();
            let lease = leases.iter().find(|lease| {
                let other = lease.mac.as_deref().unwrap_or_default();
                lease.address.is_ipv4() && other.eq_ignore_ascii_case(&card)
            });
            let mut addresses = definition.addresses();
            let address = addresses.find(|address| Subnet::of(address) == Some(subnet));
            let leased = lease.map(|lease| lease.address);
            let new = address.and_then(|address| suggest_address(&address, subnet, leased));
            let new = new.map(|new| new.to_string()).unwrap_or_default();
            if ip.text() == *last.borrow() {
                last.replace(new.clone());
                ip.row.set_text(&new);
            }
        }
    };
    suggest(&[]);
    let suggest = Rc::new(suggest);
    let known: Rc<RefCell<Vec<_>>> = Rc::default();
    let handler = mac.row.connect_changed({
        let (known, suggest) = (Rc::clone(&known), Rc::clone(&suggest));
        move |_| suggest(&known.borrow())
    });
    form.keep(&mac.row, handler);
    let leases = call(&connection, |it| it.leases(&network.uuid));
    glib::spawn_future_local(async move {
        known.replace(leases.await.unwrap_or_default());
        suggest(&known.borrow());
    });

    form.check(&[&mac, &ip], {
        let (mac, ip) = (mac.clone(), ip.clone());
        move || {
            let has_card = mac.show_problem(mac_problem(&mac.text(), &used).as_deref());
            let problem = match address_problem(&ip.text(), subnet) {
                Ok(address) if used_addresses.contains(&address) => {
                    Some(gettext("This address is already taken"))
                }
                result => result.err(),
            };
            ip.show_problem(problem.as_deref()) && has_card
        }
    });
    let name = network.name.clone();
    let step = move || Step::new("network.create-lease", N_("Add a static lease")).target(&name);
    let work = {
        let (editor, ip) = (editor.clone(), ip.clone());
        move || {
            let (mac, ip) = (mac.text().to_lowercase(), ip.text());
            tracing::info!(mac, address = ip, "new static lease");
            editor.change(|network| {
                for mut address in network.addresses_mut() {
                    let here = Subnet::of(&NetworkAddress(address.element()));
                    if here == Some(subnet) {
                        let hosts = address.dhcp_hosts();
                        let hosts = hosts.map(|host| DhcpHost(host.element().clone()));
                        let mut hosts: Vec<_> = hosts.collect();
                        hosts.push(DhcpHost::new(&mac, &ip));
                        address.set_dhcp_hosts(hosts);
                    }
                }
            });
            editor.rebuild();
            std::future::ready(Ok(()))
        }
    };
    form.connect_accept(&gettext("Could Not Add the Static Lease"), step, work);
    form.present(editor, &ip.row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_lease_gets_a_free_address() {
        let subnet = Subnet::parse("10.0.0.0/29").unwrap();
        let mut network = new_network("a", None, subnet);
        let suggest = |network: &virtual_commando_xml::NetworkDef, leased: Option<&str>| {
            let address = network.addresses().next().unwrap();
            let leased = leased.map(|leased| leased.parse().unwrap());
            suggest_address(&address, subnet, leased).map(|it| it.to_string())
        };
        assert_eq!(suggest(&network, None).unwrap(), "10.0.0.6");
        assert_eq!(suggest(&network, Some("10.0.0.3")).unwrap(), "10.0.0.3");
        let hosts = [6, 3].map(|n| DhcpHost::new("52:54:00:00:00:01", &format!("10.0.0.{n}")));
        for mut address in network.addresses_mut() {
            address.set_dhcp_hosts(hosts.to_vec());
        }
        assert_eq!(suggest(&network, Some("10.0.0.3")).unwrap(), "10.0.0.2");
        let hosts = (2..=6).map(|n| DhcpHost::new("52:54:00:00:00:01", &format!("10.0.0.{n}")));
        for mut address in network.addresses_mut() {
            address.set_dhcp_hosts(hosts.clone().collect());
        }
        assert_eq!(suggest(&network, None), None);
    }

    #[test]
    fn mac_addresses_are_checked() {
        let used = ["52:54:00:aa:bb:cc".to_owned()];
        assert!(mac_problem("52:54:00:12:34:5F", &used).is_none());
        for wrong in [
            "",
            "52:54:00:12:34",
            "52:54:00:12:34:5g",
            "52:54:00:AA:BB:CC",
        ] {
            assert!(mac_problem(wrong, &used).is_some(), "{wrong}");
        }
    }
}
