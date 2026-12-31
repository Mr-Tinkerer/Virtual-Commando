// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The settings of the selected network. Each change is stored at once, so
//! nothing is lost when the user looks at another network.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::net::IpAddr;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_libvirt::{Lease, NetworkState, Subnet, add_subnet, is_static, move_subnet};
use virtual_commando_xml::{
    AddressFamily, DhcpHost, Element, ForwardMode, NetworkAddress, NetworkDef,
};

use super::networks::{VcNetworksPage, mode_name, mode_text, subnets};
use super::table::{Table, code, icon_button, pill, short_text, text};
use super::{CheckedRow, call, heading, network_dialogs, read_only_row, vms_by_card, vms_on};
use crate::library::VcVm;
use crate::logging::steps::{self, N_, Step};
use crate::widgets::{VcOsTile, VcXmlView, XmlStatus, check_schema, while_mapped};

/// There are no events for leases.
const LEASE_INTERVAL: Duration = Duration::from_secs(5);
/// The leases next to them have four columns.
const RANGES_WIDTH: i32 = 290;
/// So that each key does not start another check.
const CHECK_PAUSE: Duration = Duration::from_millis(300);

/// XML that is not stored yet, with the definition that it started from.
struct Draft {
    old: NetworkDef,
    text: String,
}

type Shown = (NetworkState, Vec<(VcVm, bool)>);

pub struct Details {
    pub root: gtk::Box,
    /// The two halves of the DHCP view.
    pub columns: gtk::Box,
    name: gtk::Label,
    mode: gtk::Label,
    text: gtk::Label,
    restart: gtk::Box,
    overview: gtk::Box,
    ipv4: gtk::Box,
    ipv6: gtk::Box,
    dhcp: gtk::Box,
    leases: Rc<Leases>,
    xml: Rc<Xml>,
    /// What the widgets show, with the VMs that use the network.
    shown: RefCell<Option<Shown>>,
}

fn column() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .build()
}

impl Details {
    pub fn new(page: &VcNetworksPage) -> Self {
        let name = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["title-3"])
            .build();
        let mode = pill("");
        let text = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dimmed"])
            .build();
        let header = adw::WrapBox::builder()
            .child_spacing(12)
            .line_spacing(6)
            .build();
        for widget in [&name, &mode, &text] {
            header.append(widget);
        }

        let (overview, ipv4, ipv6, dhcp) = (column(), column(), column(), column());
        let leases = Leases::new(page);
        let columns = gtk::Box::builder().spacing(24).build();
        dhcp.set_width_request(RANGES_WIDTH);
        // The rows in it want all the room.
        dhcp.set_hexpand(false);
        leases.root.set_hexpand(true);
        columns.append(&dhcp);
        columns.append(&leases.root);
        let xml = Xml::new(page);
        let stack = gtk::Stack::builder().vhomogeneous(false).build();
        let views = adw::ToggleGroup::builder()
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Start)
            .build();
        for (id, label, view) in [
            ("overview", gettext("Overview"), &overview),
            ("ipv4", "IPv4".into(), &ipv4),
            ("ipv6", "IPv6".into(), &ipv6),
            ("dhcp", "DHCP".into(), &columns),
            ("xml", "XML".into(), &xml.root),
        ] {
            views.add(adw::Toggle::builder().name(id).label(label).build());
            stack.add_named(view, Some(id));
        }
        views.set_active_name(Some("overview"));
        views
            .bind_property("active-name", &stack, "visible-child-name")
            .sync_create()
            .build();

        let restart = restart_bar(page);
        let root = column();
        root.append(&header);
        root.append(&restart);
        root.append(&views);
        root.append(&stack);
        Self {
            root,
            columns,
            name,
            mode,
            text,
            restart,
            overview,
            ipv4,
            ipv6,
            dhcp,
            leases,
            xml,
            shown: RefCell::default(),
        }
    }

    /// Only changes the widgets if something is different.
    pub fn show(&self, page: &VcNetworksPage, network: Option<&NetworkState>) {
        self.root.set_visible(network.is_some());
        let Some(network) = network else {
            self.shown.take();
            return;
        };
        let users = vms_on(page.connection(), &network.name);
        let new = Some((network.clone(), users));
        if *self.shown.borrow() == new {
            return;
        }
        let old = self.shown.replace(new);
        let definition = &network.definition;
        self.name.set_label(&network.name);
        self.mode
            .set_label(&mode_name(definition.forward_mode().as_ref()));
        self.text.set_label(&mode_text(definition));
        self.restart.set_visible(network.needs_restart);
        let form = Form {
            page: page.clone(),
            network: network.clone(),
        };
        let shown = self.shown.borrow();
        let users = shown.iter().flat_map(|(_, users)| users);
        fill(&self.overview, form.overview(users));
        fill(&self.ipv4, form.addresses(&AddressFamily::Ipv4));
        fill(&self.ipv6, form.addresses(&AddressFamily::Ipv6));
        fill(&self.dhcp, form.dhcp());
        if old.is_none_or(|(old, _)| old.uuid != network.uuid) {
            // Those of another network.
            self.leases.table.update(&[]);
        }
        self.leases.read(page);
        self.xml.show(network);
    }
}

fn fill(content: &gtk::Box, groups: Vec<gtk::Widget>) {
    while let Some(child) = content.first_child() {
        content.remove(&child);
    }
    for group in groups {
        content.append(&group);
    }
}

fn restart_bar(page: &VcNetworksPage) -> gtk::Box {
    let bar = gtk::Box::builder()
        .spacing(12)
        .css_classes(["card", "waiting-bar"])
        .build();
    let text = gtk::Label::builder()
        .label(gettext(
            "The network is still running with its old settings. The new ones need a restart.",
        ))
        .wrap(true)
        .xalign(0.0)
        .hexpand(true)
        .build();
    let button = gtk::Button::with_mnemonic(&gettext("_Restart Network"));
    button.set_valign(gtk::Align::Center);
    button.connect_clicked(glib::clone!(
        #[weak]
        page,
        move |_| {
            if let Some(network) = page.network() {
                page.restart(&network);
            }
        }
    ));
    bar.append(&text);
    bar.append(&button);
    bar
}

/// Makes the widgets for one state of a network.
#[derive(Clone)]
struct Form {
    page: VcNetworksPage,
    network: NetworkState,
}

impl Form {
    /// The widgets are part of the page, so they must not hold it.
    fn on<W: IsA<glib::Object>, A: 'static>(
        &self,
        react: impl Fn(&Self, &W, A) + 'static,
    ) -> impl Fn(&W, A) + 'static {
        let (page, network) = (self.page.downgrade(), self.network.clone());
        move |widget, argument| {
            if let Some(page) = page.upgrade() {
                let form = Self {
                    page,
                    network: network.clone(),
                };
                react(&form, widget, argument);
            }
        }
    }

    /// Changes a copy of the definition and stores that.
    fn change(&self, step: Step, change: impl FnOnce(&mut NetworkDef)) {
        let mut new = self.network.definition.clone();
        change(&mut new);
        if new != self.network.definition {
            self.page.change(&self.network, step, new);
        }
    }

    fn address(&self, family: &AddressFamily) -> Option<NetworkAddress<&Element>> {
        let mut addresses = self.network.definition.addresses();
        addresses.find(|address| address.family_or_default() == *family)
    }

    fn overview<'a>(&self, users: impl Iterator<Item = &'a (VcVm, bool)>) -> Vec<gtk::Widget> {
        let definition = &self.network.definition;
        let group = adw::PreferencesGroup::new();
        let mode = definition.forward_mode();
        if matches!(mode, None | Some(ForwardMode::Nat)) {
            let row = network_dialogs::mode_row();
            row.set_selected(u32::from(mode.is_none()));
            let react = self.on(|form, row: &adw::ComboRow, ()| {
                let new = network_dialogs::selected_mode(row);
                let old = form.network.definition.forward_mode();
                let step = Step::new("network.mode", N_("Change a network's mode"));
                let step = step.change("mode", id_of(old.as_ref()), id_of(new.as_ref()));
                form.change(step, |network| network.set_forward_mode(new.as_ref()));
            });
            row.connect_selected_notify(move |row| react(row, ()));
            group.add(&row);
        } else {
            let row = read_only_row(&gettext("Mode"), &mode_name(mode.as_ref()));
            group.add(&row);
        }
        if matches!(mode, Some(ForwardMode::Nat | ForwardMode::Route)) {
            let device = definition.forward_device();
            let any = gettext("Any physical device");
            let title = gettext("Outgoing device");
            group.add(&read_only_row(&title, device.unwrap_or(&any)));
        }
        for (title, value) in [
            (gettext("Bridge"), definition.bridge()),
            (gettext("MAC address"), definition.mac()),
            (gettext("DNS domain"), definition.domain()),
            ("UUID".into(), definition.uuid()),
        ] {
            if let Some(value) = value {
                group.add(&read_only_row(&title, value));
            }
        }

        let used_by = adw::PreferencesGroup::builder()
            .title(gettext("Used By"))
            .build();
        let mut is_used = false;
        for (vm, runs) in users {
            is_used = true;
            let tile = VcOsTile::default();
            tile.set_vm(vm);
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(vm.display_name())
                .subtitle(if *runs {
                    gettext("Connected now")
                } else {
                    gettext("Not running")
                })
                .build();
            row.add_prefix(&tile);
            used_by.add(&row);
        }
        if !is_used {
            let row = adw::ActionRow::builder()
                .title(gettext("No virtual machine uses this network"))
                .css_classes(["dimmed"])
                .build();
            used_by.add(&row);
        }
        vec![group.upcast(), used_by.upcast()]
    }

    /// The switch and the subnet of one family.
    fn addresses(&self, family: &AddressFamily) -> Vec<gtk::Widget> {
        let is_ipv4 = *family == AddressFamily::Ipv4;
        let address = self.address(family);
        let group = adw::PreferencesGroup::new();
        let switch = adw::SwitchRow::builder()
            .title(if is_ipv4 {
                gettext("Use IPv4")
            } else {
                gettext("Use IPv6")
            })
            .subtitle(gettext("The host gets an address in this network"))
            .active(address.is_some())
            .build();
        let mode = self.network.definition.forward_mode();
        // The host is not part of the other networks.
        let can_have = matches!(
            mode,
            None | Some(ForwardMode::Nat | ForwardMode::Route | ForwardMode::Open)
        );
        switch.set_sensitive(can_have);
        let new_family = family.clone();
        let react = self.on(move |form, switch: &adw::SwitchRow, ()| {
            form.use_family(&new_family, switch.is_active());
        });
        switch.connect_active_notify(move |switch| react(switch, ()));
        group.add(&switch);
        let Some(address) = address else {
            return vec![group.upcast()];
        };

        let subnet = Subnet::of(&address);
        let old = subnet.map(|subnet| subnet.to_string()).unwrap_or_default();
        let row = CheckedRow::new(&gettext("Subnet"));
        row.row.set_text(&old);
        row.row.set_show_apply_button(true);
        let others: Vec<_> = self
            .page
            .networks()
            .iter()
            .filter(|other| other.uuid != self.network.uuid)
            .flat_map(|other| subnets(&other.definition))
            .chain(
                subnets(&self.network.definition)
                    .into_iter()
                    .filter(|it| Some(*it) != subnet),
            )
            .collect();
        let family = family.clone();
        let check = move |text: &str| subnet_problem(text, &family, &others);
        row.row.connect_changed({
            let (row, check) = (row.downgrade(), check.clone());
            move |_| {
                if let Some(row) = row.upgrade() {
                    row.show_problem(check(&row.text()).as_deref());
                }
            }
        });
        let react = self.on(move |form, row: &adw::EntryRow, ()| {
            let text = row.text();
            if check(&text).is_none()
                && let Some(new) = Subnet::parse(&text)
                && Some(new) != subnet
            {
                form.move_to(row, subnet, new);
            }
        });
        row.row.connect_apply(move |row| react(row, ()));
        group.add(&row.row);
        let host = address.address().unwrap_or_default();
        group.add(&read_only_row(&gettext("Address of the host"), host));

        let mut groups = vec![group.upcast()];
        let count = self
            .network
            .definition
            .addresses()
            .filter(|other| other.family_or_default() == address.family_or_default())
            .count();
        if count > 1 {
            let text = gettext("This network has more subnets. The XML view shows all of them.");
            groups.push(note(&text));
        }
        groups
    }

    fn use_family(&self, family: &AddressFamily, is_on: bool) {
        let name = if *family == AddressFamily::Ipv4 {
            "ipv4"
        } else {
            "ipv6"
        };
        if is_on == self.address(family).is_some() {
            return;
        }
        let state = |is_on: bool| if is_on { "on" } else { "off" }.to_owned();
        let step = Step::new(
            "network.addresses",
            N_("Turn the addresses of a network on or off"),
        );
        let step = step.change(name, state(!is_on), state(is_on));
        if !is_on {
            self.change(step, |network| network.remove_addresses(family));
        } else if *family == AddressFamily::Ipv6 {
            // Nobody else has the same one, if it is random.
            let part = |max: i32| glib::random_int_range(0, max);
            let (a, b, c) = (part(0x100), part(0x10000), part(0x10000));
            let subnet = Subnet::parse(&format!("fd{a:02x}:{b:x}:{c:x}::/64"));
            self.change(step, |network| {
                if let Some(subnet) = subnet {
                    add_subnet(network, subnet);
                }
            });
        } else {
            let form = self.clone();
            let free = call(form.page.connection(), |libvirt| libvirt.free_subnet());
            steps::spawn(async move {
                let free = free.await.ok().flatten();
                // Any other works too, and the user can change it.
                let free = free.or_else(|| Subnet::parse("10.0.100.0/24"));
                form.change(step, |network| {
                    if let Some(subnet) = free {
                        add_subnet(network, subnet);
                    }
                });
            });
        }
    }

    fn move_to(&self, row: &adw::EntryRow, old: Option<Subnet>, new: Subnet) {
        let mut definition = self.network.definition.clone();
        let result = definition
            .addresses_mut()
            .find(|address| Subnet::of(&NetworkAddress(address.element())) == old)
            .map(|mut address| move_subnet(&mut address, new));
        if let Some(Err(lease)) = result {
            let text = gettext(
                "The static lease for {address} has no place in this subnet. Remove it first.",
            );
            super::refuse(
                row,
                &gettext("Could Not Change the Subnet"),
                &text.replace("{address}", &lease),
            );
            return;
        }
        let old = old.map(|old| old.to_string()).unwrap_or_default();
        let step = Step::new("network.subnet", N_("Change a network's subnet"));
        let step = step.change("subnet", old, new.to_string());
        self.page.change(&self.network, step, definition);
    }

    fn dhcp(&self) -> Vec<gtk::Widget> {
        let mut groups = Vec::new();
        for family in [AddressFamily::Ipv4, AddressFamily::Ipv6] {
            let address = self.address(&family);
            if let Some(address) = address {
                groups.push(self.ranges(&family, &address).upcast());
            }
        }
        if groups.is_empty() {
            let text = gettext("DHCP needs a subnet. Turn on IPv4 or IPv6 for this network first.");
            return vec![note(&text)];
        }
        groups.push(self.static_leases().upcast());
        groups
    }

    /// Changes the first address of `family`.
    fn change_address(
        &self,
        family: &AddressFamily,
        step: Step,
        change: impl FnOnce(&mut NetworkAddress<&mut Element>),
    ) {
        self.change(step, |network| {
            let mut addresses = network.addresses_mut();
            let address = addresses.find(|address| address.family_or_default() == *family);
            if let Some(mut address) = address {
                change(&mut address);
            }
        });
    }

    fn ranges(
        &self,
        family: &AddressFamily,
        address: &NetworkAddress<&Element>,
    ) -> adw::PreferencesGroup {
        let ranges: Vec<(String, String)> = address
            .dhcp_ranges()
            .into_iter()
            .map(|(start, end)| (start.to_owned(), end.to_owned()))
            .collect();
        let subnet = Subnet::of(address);
        let has_both = subnets(&self.network.definition).len() > 1;
        let title = match (has_both, family) {
            (false, _) => gettext("Address Range"),
            (true, AddressFamily::Ipv6) => gettext("IPv6 Address Range"),
            (true, _) => gettext("IPv4 Address Range"),
        };
        let group = adw::PreferencesGroup::builder().title(title).build();
        let switch = adw::SwitchRow::builder()
            .title(gettext("Give out addresses"))
            .subtitle(gettext("Guests get their address by DHCP"))
            .active(!ranges.is_empty())
            .build();
        let all = subnet.and_then(|subnet| subnet.guest_range());
        switch.set_sensitive(!ranges.is_empty() || all.is_some());
        let this_family = family.clone();
        let react = self.on(move |form, switch: &adw::SwitchRow, ()| {
            let is_on = switch.is_active();
            let state = |is_on: bool| if is_on { "on" } else { "off" }.to_owned();
            let step = Step::new("network.dhcp", N_("Turn DHCP on or off"));
            let step = step.change("dhcp", state(!is_on), state(is_on));
            let all = all.filter(|_| is_on);
            let all = all.map(|(first, last)| (first.to_string(), last.to_string()));
            form.change_address(&this_family, step, |address| {
                let all: Vec<_> = all.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
                address.set_dhcp_ranges(&all);
            });
        });
        switch.connect_active_notify(move |switch| react(switch, ()));
        group.add(&switch);

        let Some(subnet) = subnet else {
            return group;
        };
        for index in 0..ranges.len() {
            for is_end in [false, true] {
                group.add(&self.range_row(family, subnet, &ranges, index, is_end));
            }
        }
        if !ranges.is_empty() {
            group.add(&self.lease_time_row(family, address.lease_time()));
        }
        group
    }

    /// The first or last address of a range.
    fn range_row(
        &self,
        family: &AddressFamily,
        subnet: Subnet,
        ranges: &[(String, String)],
        index: usize,
        is_end: bool,
    ) -> adw::EntryRow {
        let title = if is_end {
            gettext("End")
        } else {
            gettext("Start")
        };
        let row = CheckedRow::new(&title);
        let (start, end) = ranges[index].clone();
        let (old, other) = if is_end { (end, start) } else { (start, end) };
        row.row.set_text(&old);
        row.row.set_show_apply_button(true);
        let check = move |text: &str| -> Option<String> {
            let address = match address_problem(text, subnet) {
                Ok(address) => address,
                Err(problem) => return Some(problem),
            };
            let other: IpAddr = other.parse().ok()?;
            if is_end && address < other {
                Some(gettext("The end has to come after the start"))
            } else if !is_end && address > other {
                Some(gettext("The start has to come before the end"))
            } else {
                None
            }
        };
        row.row.connect_changed({
            let (row, check) = (row.downgrade(), check.clone());
            move |_| {
                if let Some(row) = row.upgrade() {
                    row.show_problem(check(&row.text()).as_deref());
                }
            }
        });
        let (family, ranges) = (family.clone(), ranges.to_vec());
        let react = self.on(move |form, row: &adw::EntryRow, ()| {
            let text = row.text().trim().to_owned();
            if check(&text).is_some() || text == old {
                return;
            }
            let step = Step::new("network.dhcp-range", N_("Change a network's DHCP range"));
            let key = if is_end { "end" } else { "start" };
            let step = step.change(key, old.clone(), text.clone());
            let mut ranges = ranges.clone();
            if is_end {
                ranges[index].1 = text;
            } else {
                ranges[index].0 = text;
            }
            form.change_address(&family, step, |address| {
                let ranges: Vec<_> = ranges
                    .iter()
                    .map(|(a, b)| (a.as_str(), b.as_str()))
                    .collect();
                address.set_dhcp_ranges(&ranges);
            });
        });
        row.row.connect_apply(move |row| react(row, ()));
        row.row
    }

    fn lease_time_row(&self, family: &AddressFamily, time: Option<u64>) -> adw::ComboRow {
        let mut times = vec![
            None,
            Some(10 * 60),
            Some(60 * 60),
            Some(12 * 60 * 60),
            Some(24 * 60 * 60),
            Some(7 * 24 * 60 * 60),
            Some(0),
        ];
        if !times.contains(&time) {
            times.insert(1, time);
        }
        let labels: Vec<_> = times.iter().map(|time| lease_time(*time)).collect();
        let labels: Vec<_> = labels.iter().map(String::as_str).collect();
        let row = adw::ComboRow::builder()
            .title(gettext("Lease time"))
            .subtitle(gettext(
                "How long a guest keeps its address without asking again",
            ))
            .model(&gtk::StringList::new(&labels))
            .build();
        let selected = times.iter().position(|it| *it == time).unwrap_or(0);
        row.set_selected(u32::try_from(selected).unwrap_or(0));
        let family = family.clone();
        let react = self.on(move |form, row: &adw::ComboRow, ()| {
            let new = times.get(row.selected() as usize).copied().flatten();
            let text = |time: Option<u64>| time.map_or("default".into(), |it| it.to_string());
            let step = Step::new("network.lease-time", N_("Change a network's lease time"));
            let step = step.change("seconds", text(time), text(new));
            form.change_address(&family, step, |address| address.set_lease_time(new));
        });
        row.connect_selected_notify(move |row| react(row, ()));
        row
    }

    fn static_leases(&self) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Static Leases"))
            .description(gettext("These guests always get the same address"))
            .build();
        let vms = vms_by_card(self.page.connection());
        for address in self.network.definition.addresses() {
            for host in address.dhcp_hosts() {
                group.add(&self.static_lease(&host, &vms));
            }
        }
        if self.address(&AddressFamily::Ipv4).is_some() {
            let add = adw::ButtonRow::builder()
                .title(gettext("_Add Static Lease"))
                .use_underline(true)
                .start_icon_name("list-add-symbolic")
                .build();
            let react = self.on(|form, _: &adw::ButtonRow, ()| {
                let step = Step::new("network.add-lease", N_("Open Add Static Lease"));
                step.target(&form.network.name).run(|| {
                    network_dialogs::add_lease(&form.page, &form.network);
                });
            });
            add.connect_activated(move |row| react(row, ()));
            group.add(&add);
        }
        group
    }

    fn static_lease(
        &self,
        host: &DhcpHost<&Element>,
        vms: &HashMap<String, VcVm>,
    ) -> adw::ActionRow {
        let mac = host.mac().or(host.id()).unwrap_or("—");
        let vm = vms.get(&mac.to_lowercase());
        let name = vm.map(VcVm::display_name);
        let name = name.or_else(|| host.name().map(str::to_owned));
        let name = name.unwrap_or_else(|| gettext("(unknown)"));
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&name)
            .subtitle(format!("{mac} → {}", host.ip().unwrap_or("—")))
            .build();
        if let Some(vm) = vm {
            let tile = VcOsTile::default();
            tile.set_vm(vm);
            row.add_prefix(&tile);
        }
        let label = gettext("Remove the static lease of “{name}”").replace("{name}", &name);
        let button = icon_button("user-trash-symbolic", &label);
        let host = host.element().clone();
        let react = self.on(move |form, _: &gtk::Button, ()| {
            let step = Step::new("network.remove-lease", N_("Remove a static lease"));
            form.change(step, |network| {
                for mut address in network.addresses_mut() {
                    let hosts: Vec<_> = address
                        .dhcp_hosts()
                        .filter(|other| *other.element() != host)
                        .map(|other| DhcpHost(other.element().clone()))
                        .collect();
                    if hosts.len() < address.dhcp_hosts().count() {
                        address.set_dhcp_hosts(hosts);
                    }
                }
            });
        });
        button.connect_clicked(move |button| react(button, ()));
        row.add_suffix(&button);
        row
    }
}

impl CheckedRow {
    fn downgrade(&self) -> WeakRow {
        WeakRow(self.row.downgrade(), self.icon.downgrade())
    }
}

/// The row has the closures that use it.
#[derive(Clone)]
struct WeakRow(glib::WeakRef<adw::EntryRow>, glib::WeakRef<gtk::Image>);

impl WeakRow {
    fn upgrade(&self) -> Option<CheckedRow> {
        let (row, icon) = (self.0.upgrade()?, self.1.upgrade()?);
        Some(CheckedRow { row, icon })
    }
}

fn note(text: &str) -> gtk::Widget {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dimmed"])
        .build()
        .upcast()
}

/// For the log.
fn id_of(mode: Option<&ForwardMode>) -> String {
    mode.map_or("isolated".into(), ToString::to_string)
}

fn lease_time(seconds: Option<u64>) -> String {
    match seconds {
        None => gettext("Default"),
        Some(0) => gettext("Forever"),
        Some(seconds) => duration(seconds),
    }
}

/// In the largest unit that fits, such as "52 min".
fn duration(seconds: u64) -> String {
    let (count, text) = match seconds {
        0..60 => (seconds, gettext("{n} s")),
        3600..172_800 if seconds.is_multiple_of(3600) => (seconds / 3600, gettext("{n} h")),
        60..5400 => (seconds.div_ceil(60), gettext("{n} min")),
        5400..172_800 => ((seconds + 1800) / 3600, gettext("{n} h")),
        _ => ((seconds + 43_200) / 86_400, gettext("{n} days")),
    };
    text.replace("{n}", &count.to_string())
}

/// What is wrong with the subnet of a network. `others` are in use.
pub fn subnet_problem(text: &str, family: &AddressFamily, others: &[Subnet]) -> Option<String> {
    let subnet = Subnet::parse(text).filter(|subnet| subnet.family() == *family);
    let Some(subnet) = subnet else {
        let text = gettext("A subnet looks like {example}");
        let example = if *family == AddressFamily::Ipv4 {
            "192.168.100.0/24"
        } else {
            "fd12:3456:789a::/64"
        };
        return Some(text.replace("{example}", example));
    };
    if subnet.guest_range().is_none() || subnet.prefix() == 0 {
        Some(gettext("There is no room for guests in this subnet"))
    } else if others.iter().any(|other| other.overlaps(&subnet)) {
        Some(gettext("Another network already uses these addresses"))
    } else {
        None
    }
}

/// Reads an address that a guest in `subnet` can have.
pub fn address_problem(text: &str, subnet: Subnet) -> Result<IpAddr, String> {
    let address: IpAddr = text
        .trim()
        .parse()
        .map_err(|_| gettext("This is not an IP address"))?;
    if subnet.is_usable(address) {
        Ok(address)
    } else {
        let text = gettext("This address is not in the subnet {subnet}");
        Err(text.replace("{subnet}", &subnet.to_string()))
    }
}

#[derive(Clone, Debug, PartialEq)]
struct LeaseRow {
    key: String,
    vm: Option<VcVm>,
    name: String,
    address: IpAddr,
    mac: String,
    expires: String,
    /// For the order.
    until: i64,
}

/// The table of the addresses that guests have now.
struct Leases {
    root: gtk::Box,
    table: Table<LeaseRow>,
    empty: gtk::Label,
    is_reading: Cell<bool>,
}

impl Leases {
    fn new(page: &VcNetworksPage) -> Rc<Self> {
        let table: Table<LeaseRow> = Table::new(&gettext("Active leases"), false, |row| &row.key);
        let guest = table.column(
            &gettext("Guest"),
            |cell, row| {
                if let Some(vm) = &row.vm {
                    let tile = VcOsTile::default();
                    tile.set_vm(vm);
                    cell.append(&tile);
                }
                let name = text(&row.name);
                name.set_width_chars(10);
                cell.append(&name);
            },
            |a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        );
        guest.set_expand(true);
        table.column(
            &gettext("IP Address"),
            |cell, row| {
                let address = code(&row.address.to_string());
                address.set_selectable(true);
                cell.append(&address);
            },
            |a, b| a.address.cmp(&b.address),
        );
        table.column(
            "MAC",
            |cell, row| {
                cell.append(&code(&row.mac));
            },
            |a, b| a.mac.to_lowercase().cmp(&b.mac.to_lowercase()),
        );
        table.column(
            &gettext("Expires"),
            |cell, row| cell.append(&short_text(&row.expires)),
            |a, b| a.until.cmp(&b.until),
        );
        table.view.add_css_class("dense");
        let root = column();
        root.set_spacing(6);
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let text = heading(&gettext("Active Leases"));
        text.set_hexpand(true);
        title.append(&text);
        let refresh = icon_button("view-refresh-symbolic", &gettext("Read the leases again"));
        title.append(&refresh);
        root.append(&title);
        let scrolled = table.scrolled();
        root.append(&scrolled);
        let empty = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dimmed"])
            .build();
        root.append(&empty);

        let leases = Rc::new(Self {
            root,
            table,
            empty,
            is_reading: Cell::default(),
        });
        let read = glib::clone!(
            #[weak]
            page,
            #[weak]
            leases,
            move || leases.read(&page)
        );
        refresh.connect_clicked({
            let read = read.clone();
            move |_| read()
        });
        while_mapped(&leases.root, LEASE_INTERVAL, move |_| read());
        leases
    }

    fn read(self: &Rc<Self>, page: &VcNetworksPage) {
        let Some(network) = page.network().filter(|_| self.root.is_mapped()) else {
            return;
        };
        if self.is_reading.replace(true) {
            return;
        }
        let leases = call(page.connection(), |it| it.leases(&network.uuid));
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            page,
            async move {
                let leases = leases.await;
                this.is_reading.set(false);
                // The user can have picked another network meanwhile.
                let is_same = page.network().is_some_and(|now| now.uuid == network.uuid);
                match leases {
                    _ if !is_same => this.read(&page),
                    Ok(leases) => this.show(&page, &network, leases),
                    // The call has logged it.
                    Err(error) => {
                        this.empty.set_visible(true);
                        this.empty.set_label(error.summary());
                    }
                }
            }
        ));
    }

    fn show(&self, page: &VcNetworksPage, network: &NetworkState, leases: Vec<Lease>) {
        let vms = vms_by_card(page.connection());
        let now = glib::real_time() / 1_000_000;
        let rows: Vec<_> = leases
            .into_iter()
            .map(|lease| {
                let mac = lease.mac.clone().unwrap_or_default();
                let vm = vms.get(&mac.to_lowercase()).cloned();
                let name = vm.as_ref().map(VcVm::display_name);
                let name = name.or(lease.hostname.clone());
                let is_static = is_static(&network.definition, &lease);
                LeaseRow {
                    key: format!("{mac} {}", lease.address),
                    vm,
                    name: name.unwrap_or_else(|| gettext("(unknown)")),
                    address: lease.address,
                    mac,
                    expires: match lease.expires {
                        _ if is_static => gettext("static"),
                        None => gettext("never"),
                        Some(time) => {
                            duration(u64::try_from(time.saturating_sub(now)).unwrap_or(0))
                        }
                    },
                    until: match lease.expires {
                        Some(time) if !is_static => time,
                        _ => i64::MAX,
                    },
                }
            })
            .collect();
        self.table.update(&rows);
        self.table.view.set_visible(!rows.is_empty());
        self.empty.set_visible(rows.is_empty());
        self.empty.set_label(&if network.active {
            gettext("No guest has an address from this network now")
        } else {
            gettext("Guests get addresses while the network is running")
        });
    }
}

/// The definition as text, which the user can change.
struct Xml {
    root: gtk::Box,
    view: VcXmlView,
    apply: gtk::Button,
    discard: gtk::Button,
    /// By the UUID of the network.
    drafts: RefCell<HashMap<String, Draft>>,
    network: RefCell<Option<NetworkState>>,
    /// Goes up with each check, so that an old one is not shown.
    check: Cell<u32>,
}

impl Xml {
    fn new(page: &VcNetworksPage) -> Rc<Self> {
        let view: VcXmlView = glib::Object::new();
        view.set_note(&gettext(
            "The app keeps everything here that it has no form for.",
        ));
        view.set_height_request(420);
        let discard = gtk::Button::with_mnemonic(&gettext("_Discard"));
        let apply = gtk::Button::with_mnemonic(&gettext("_Apply"));
        apply.add_css_class("suggested-action");
        let buttons = gtk::Box::builder()
            .spacing(6)
            .halign(gtk::Align::End)
            .build();
        buttons.append(&discard);
        buttons.append(&apply);
        let root = column();
        root.set_spacing(0);
        root.append(&view);
        root.append(&buttons);
        let xml = Rc::new(Self {
            root,
            view,
            apply,
            discard,
            drafts: RefCell::default(),
            network: RefCell::default(),
            check: Cell::default(),
        });
        xml.view.connect_edited(glib::clone!(
            #[weak]
            xml,
            move |text| xml.edited(text)
        ));
        xml.view.connect_mode(glib::clone!(
            #[weak]
            xml,
            move || xml.update_diff()
        ));
        xml.discard.connect_clicked(glib::clone!(
            #[weak]
            xml,
            move |_| {
                Step::new("network.discard-xml", N_("Discard changed XML")).run(|| {
                    let network = xml.network.borrow().clone();
                    if let Some(network) = network {
                        xml.drafts.borrow_mut().remove(&network.uuid);
                        xml.show(&network);
                    }
                });
            }
        ));
        xml.apply.connect_clicked(glib::clone!(
            #[weak]
            xml,
            #[weak]
            page,
            move |_| xml.apply(&page)
        ));
        xml
    }

    fn show(self: &Rc<Self>, network: &NetworkState) {
        self.network.replace(Some(network.clone()));
        let text = {
            let mut drafts = self.drafts.borrow_mut();
            // Somebody applied the same change.
            drafts.retain(|uuid, draft| {
                *uuid != network.uuid || draft.text != network.definition.xml()
            });
            let draft = drafts.get(&network.uuid).map(|draft| draft.text.clone());
            draft.unwrap_or_else(|| network.definition.xml())
        };
        self.view.set_text(&text);
        self.update_diff();
        self.check(&text);
    }

    fn edited(self: &Rc<Self>, text: &str) {
        let network = self.network.borrow().clone();
        let Some(network) = network else { return };
        {
            let mut drafts = self.drafts.borrow_mut();
            if text == network.definition.xml() {
                drafts.remove(&network.uuid);
            } else {
                let draft = drafts.entry(network.uuid).or_insert_with(|| Draft {
                    old: network.definition,
                    text: String::new(),
                });
                text.clone_into(&mut draft.text);
            }
        }
        self.check(text);
    }

    fn check(self: &Rc<Self>, text: &str) {
        let check = self.check.get() + 1;
        self.check.set(check);
        let has_draft = {
            let network = self.network.borrow();
            let drafts = self.drafts.borrow();
            network
                .as_ref()
                .is_some_and(|it| drafts.contains_key(&it.uuid))
        };
        self.discard.set_sensitive(has_draft);
        if let Err(error) = NetworkDef::parse(text) {
            self.apply.set_sensitive(false);
            self.view.set_status(&XmlStatus::Broken(error.to_string()));
            return;
        }
        self.apply.set_sensitive(has_draft);
        self.view.set_status(&XmlStatus::Checking);
        let text = text.to_owned();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = xml)]
            self,
            async move {
                glib::timeout_future(CHECK_PAUSE).await;
                if xml.check.get() == check {
                    let status = check_schema("network.rng", text).await;
                    if xml.check.get() == check {
                        xml.view.set_status(&status);
                    }
                }
            }
        ));
    }

    fn update_diff(&self) {
        let network = self.network.borrow();
        if let Some(network) = network.as_ref().filter(|_| self.view.shows_diff()) {
            let old = network.definition.xml();
            self.view.set_diff(&old, &self.view.text());
        }
    }

    fn apply(self: &Rc<Self>, page: &VcNetworksPage) {
        let network = self.network.borrow().clone();
        let Some(mut network) = network else { return };
        let Some(new) = NetworkDef::parse(self.view.text()).ok() else {
            return;
        };
        if let Some(draft) = self.drafts.borrow().get(&network.uuid) {
            // If it is another one by now, the call tells the user.
            network.definition = draft.old.clone();
        }
        let step = Step::new("network.apply-xml", N_("Apply changed XML"));
        let is_done = page.change(&network, step, new);
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = xml)]
            self,
            #[weak]
            page,
            async move {
                if is_done.await.unwrap_or(false) {
                    xml.drafts.borrow_mut().remove(&network.uuid);
                    if let Some(network) = page.network() {
                        xml.show(&network);
                    }
                }
            }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_short() {
        for (seconds, text) in [
            (30, "30 s"),
            (600, "10 min"),
            (3500, "59 min"),
            (3600, "1 h"),
            (6000, "2 h"),
            (43_200, "12 h"),
            (86_400, "24 h"),
            (604_800, "7 days"),
        ] {
            assert_eq!(duration(seconds), text);
        }
    }

    #[test]
    fn subnets_are_checked() {
        let others = [Subnet::parse("192.168.100.0/24").unwrap()];
        let problem = |text, family| subnet_problem(text, &family, &others).is_some();
        assert!(!problem("192.168.101.0/24", AddressFamily::Ipv4));
        assert!(!problem("fd00::/64", AddressFamily::Ipv6));
        for text in ["192.168.0.0/16", "10.0.0.0/31", "fd00::/64", "10.0.0.0", ""] {
            assert!(problem(text, AddressFamily::Ipv4), "{text}");
        }
        let subnet = Subnet::parse("10.0.0.0/24").unwrap();
        assert!(address_problem(" 10.0.0.5 ", subnet).is_ok());
        for text in ["10.0.0.0", "10.0.1.5", "web", ""] {
            assert!(address_problem(text, subnet).is_err(), "{text}");
        }
    }
}
