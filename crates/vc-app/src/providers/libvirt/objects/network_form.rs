// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages of a network's settings. They change the draft of the editor.

use std::cell::Cell;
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

use super::super::editor::{Mark, dot, set_dot};
use super::network_changes::{Section, Setting, address, addresses, restore};
use super::network_editor::VcNetworkEditor;
use super::networks::{mode_name, mode_text, subnets};
use super::table::{Table, code, icon_button, short_text, text};
use super::{CheckedRow, call, name_problem, network_dialogs, read_only_row, vms_by_card};
use crate::library::VcVm;
use crate::logging::steps;
use crate::widgets::{VcOsTile, while_mapped};

/// There are no events for leases.
const LEASE_INTERVAL: Duration = Duration::from_secs(5);

/// Puts the text of a row into the draft, and says whether that is possible.
type Try = Box<dyn Fn(&VcNetworkEditor) -> bool>;
type Update = Box<dyn Fn(&NetworkDef)>;

/// The widgets for one page. They are made again after a change that adds or
/// removes some.
pub struct Form {
    pub page: adw::PreferencesPage,
    marks: Vec<(gtk::Widget, Setting)>,
    tries: Vec<Try>,
    /// Show what follows from the other rows.
    updates: Vec<Update>,
}

impl Form {
    pub fn new(editor: &VcNetworkEditor, section: Section) -> Self {
        let mut form = Self {
            page: adw::PreferencesPage::new(),
            marks: Vec::new(),
            tries: Vec::new(),
            updates: Vec::new(),
        };
        match section {
            Section::Overview => form.overview(editor),
            Section::Ipv4 => form.addresses(editor, &AddressFamily::Ipv4),
            Section::Ipv6 => form.addresses(editor, &AddressFamily::Ipv6),
            Section::Dhcp => form.dhcp(editor),
        }
        form
    }

    /// Returns whether every text can be used.
    pub fn try_all(&self, editor: &VcNetworkEditor) -> bool {
        // Twice, because a row can wait for one after it.
        let run = || self.tries.iter().fold(true, |ok, it| it(editor) && ok);
        run() || run()
    }

    pub fn update(&self, network: &NetworkDef, mark: impl Fn(&Setting) -> Mark) {
        for (dot, setting) in &self.marks {
            set_dot(dot, mark(setting));
        }
        for update in &self.updates {
            update(network);
        }
    }

    fn group(&self, title: &str) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder().title(title).build();
        self.page.add(&group);
        group
    }

    /// Shows a dot in front of the row while the setting is changed.
    fn mark(&mut self, setting: Setting) -> gtk::Widget {
        let dot = dot();
        self.marks.push((dot.clone(), setting));
        dot
    }

    fn overview(&mut self, editor: &VcNetworkEditor) {
        let definition = editor.draft();
        let group = self.group("");
        if editor.is_new() {
            let row = CheckedRow::new(&gettext("Name"));
            row.row.set_text(definition.name().unwrap_or_default());
            connect_text(editor, &row);
            group.add(&row.row);
            let networks = editor.page().networks().into_iter();
            let taken: Vec<String> = networks.map(|network| network.name).collect();
            self.tries.push(Box::new(move |editor| {
                let name = row.text();
                let problem = name_problem(&name, &taken);
                if problem.is_none() {
                    editor.set_name(&name);
                }
                row.show_problem(problem.as_deref())
            }));
        } else {
            let name = definition.name().unwrap_or_default();
            let row = read_only_row(&gettext("Name"), name);
            row.set_tooltip_text(Some(&gettext(
                "libvirt can't rename a network. Clone it to get one with another name.",
            )));
            group.add(&row);
        }
        let mode = definition.forward_mode();
        if matches!(mode, None | Some(ForwardMode::Nat)) {
            let row = network_dialogs::mode_row();
            row.set_selected(u32::from(mode.is_none()));
            row.connect_selected_notify(on(editor, |editor, row: &adw::ComboRow| {
                let new = network_dialogs::selected_mode(row);
                let old = editor.stored();
                editor.change(|network| {
                    if old.forward_mode() == new {
                        restore(&old, network, &Setting::Mode);
                    } else {
                        network.set_forward_mode(new.as_ref());
                    }
                });
                editor.rebuild();
            }));
            row.add_prefix(&self.mark(Setting::Mode));
            group.add(&row);
        } else {
            let row = read_only_row(&gettext("Mode"), &mode_name(mode.as_ref()));
            row.add_prefix(&self.mark(Setting::Mode));
            group.add(&row);
            group.set_description(Some(&mode_text(&definition)));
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
    }

    /// The switch and the subnet of one family.
    fn addresses(&mut self, editor: &VcNetworkEditor, family: &AddressFamily) {
        let definition = editor.draft();
        let is_ipv4 = *family == AddressFamily::Ipv4;
        let address = address(&definition, family);
        let group = self.group("");
        let switch = adw::SwitchRow::builder()
            .title(if is_ipv4 {
                gettext("Use IPv4")
            } else {
                gettext("Use IPv6")
            })
            .subtitle(gettext("The host gets an address in this network"))
            .active(address.is_some())
            .build();
        // The host is not part of the other networks.
        switch.set_sensitive(matches!(
            definition.forward_mode(),
            None | Some(ForwardMode::Nat | ForwardMode::Route | ForwardMode::Open)
        ));
        let new_family = family.clone();
        switch.connect_active_notify(on(editor, move |editor, switch: &adw::SwitchRow| {
            use_family(editor, &new_family, switch.is_active());
        }));
        group.add(&switch);
        let setting = Setting::Subnet(family.clone());
        let Some(address) = address else {
            switch.add_prefix(&self.mark(setting));
            return;
        };

        let subnet = Subnet::of(&address);
        let row = CheckedRow::new(&gettext("Subnet"));
        let old = subnet.map(|subnet| subnet.to_string()).unwrap_or_default();
        row.row.set_text(&old);
        row.row.add_prefix(&self.mark(setting));
        connect_text(editor, &row);
        group.add(&row.row);
        let host = address.address().unwrap_or_default();
        let host = read_only_row(&gettext("Address of the host"), host);
        group.add(&host);
        let family_now = family.clone();
        self.updates.push(Box::new(move |network| {
            let address = super::network_changes::address(network, &family_now);
            if let Some(address) = address.as_ref().and_then(|address| address.address()) {
                host.set_subtitle(address);
            }
        }));

        let networks = editor.page().networks().into_iter();
        let others = networks.filter(|other| other.uuid != editor.state().uuid);
        let others = others.flat_map(|other| subnets(&other.definition));
        let own = subnets(&definition).into_iter();
        let others: Vec<_> = others.chain(own.filter(|it| Some(*it) != subnet)).collect();
        let (family_now, origin) = (family.clone(), address.element().clone());
        self.tries.push(Box::new(move |editor| {
            let text = row.text();
            let problem = subnet_problem(&text, &family_now, &others);
            // Always from the start, because the text can be another subnet
            // for a moment while the user types.
            let mut moved = origin.clone();
            let problem = problem.or_else(|| {
                let new = Subnet::parse(&text).filter(|new| Some(*new) != subnet)?;
                let lease = move_subnet(&mut NetworkAddress(&mut moved), new).err()?;
                let text = gettext(
                    "The static lease for {address} has no place in this subnet. Remove it first.",
                );
                Some(text.replace("{address}", &lease))
            });
            if problem.is_none() {
                editor.set_address(&family_now, |address| {
                    *address.element_mut() = moved.clone();
                });
            }
            row.show_problem(problem.as_deref())
        }));

        if addresses(&definition, family).count() > 1 {
            let text = gettext("This network has more subnets. The XML view shows all of them.");
            group.set_description(Some(&text));
        }
    }

    fn dhcp(&mut self, editor: &VcNetworkEditor) {
        let definition = editor.draft();
        let mut has_subnet = false;
        for family in [AddressFamily::Ipv4, AddressFamily::Ipv6] {
            if let Some(address) = address(&definition, &family) {
                has_subnet = true;
                self.ranges(editor, &definition, &family, &address);
            }
        }
        if has_subnet {
            self.static_leases(editor, &definition);
        } else {
            let text = gettext("DHCP needs a subnet. Turn on IPv4 or IPv6 for this network first.");
            self.group("").add(&note(&text));
        }
        if !editor.is_new() {
            self.page.add(&editor.leases().group);
        }
    }

    fn ranges(
        &mut self,
        editor: &VcNetworkEditor,
        definition: &NetworkDef,
        family: &AddressFamily,
        address: &NetworkAddress<&Element>,
    ) {
        let count = address.dhcp_ranges().len();
        let subnet = Subnet::of(address);
        let has_both = subnets(definition).len() > 1;
        let title = match (has_both, family) {
            (false, _) => gettext("Address Range"),
            (true, AddressFamily::Ipv6) => gettext("IPv6 Address Range"),
            (true, _) => gettext("IPv4 Address Range"),
        };
        let group = self.group(&title);
        let switch = adw::SwitchRow::builder()
            .title(gettext("Give out addresses"))
            .subtitle(gettext("Guests get their address by DHCP"))
            .active(count > 0)
            .build();
        let all = subnet.and_then(|subnet| subnet.guest_range());
        switch.set_sensitive(count > 0 || all.is_some());
        let this_family = family.clone();
        switch.connect_active_notify(on(editor, move |editor, switch: &adw::SwitchRow| {
            let stored = editor.stored();
            editor.change(|network| {
                if switch.is_active() {
                    restore(&stored, network, &Setting::Ranges(this_family.clone()));
                }
            });
            let all = all.filter(|_| switch.is_active());
            let all = all.map(|(first, last)| (first.to_string(), last.to_string()));
            editor.set_address(&this_family, |address| {
                // The ones from before are better than all.
                if !switch.is_active() || address.dhcp_ranges().is_empty() {
                    let all: Vec<_> = all.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
                    address.set_dhcp_ranges(&all);
                }
            });
            editor.rebuild();
        }));
        switch.add_prefix(&self.mark(Setting::Ranges(family.clone())));
        group.add(&switch);
        let Some(subnet) = subnet.filter(|_| count > 0) else {
            return;
        };
        for index in 0..count {
            for is_end in [false, true] {
                self.range_row(editor, &group, family, address, subnet, (index, is_end));
            }
        }
        let row = lease_time_row(editor, family, address.lease_time());
        row.add_prefix(&self.mark(Setting::LeaseTime(family.clone())));
        group.add(&row);
    }

    /// The first or last address of the range with that index.
    fn range_row(
        &mut self,
        editor: &VcNetworkEditor,
        group: &adw::PreferencesGroup,
        family: &AddressFamily,
        address: &NetworkAddress<&Element>,
        subnet: Subnet,
        (index, is_end): (usize, bool),
    ) {
        let row = CheckedRow::new(&if is_end {
            gettext("End")
        } else {
            gettext("Start")
        });
        let (start, end) = address.dhcp_ranges()[index];
        row.row.set_text(if is_end { end } else { start });
        connect_text(editor, &row);
        group.add(&row.row);
        let family = family.clone();
        self.tries.push(Box::new(move |editor| {
            let mut problem = None;
            editor.set_address(&family, |address| {
                let ranges = address.dhcp_ranges().into_iter();
                let ranges = ranges.map(|(start, end)| (start.to_owned(), end.to_owned()));
                let mut ranges: Vec<_> = ranges.collect();
                let Some((start, end)) = ranges.get_mut(index) else {
                    return;
                };
                let (mine, other) = if is_end { (end, start) } else { (start, end) };
                let new = match address_problem(&row.text(), subnet) {
                    Ok(new) => new,
                    Err(text) => {
                        problem = Some(text);
                        return;
                    }
                };
                let other: Option<IpAddr> = other.parse().ok();
                if is_end && other.is_some_and(|start| new < start) {
                    problem = Some(gettext("The end has to come after the start"));
                } else if !is_end && other.is_some_and(|end| new > end) {
                    problem = Some(gettext("The start has to come before the end"));
                } else {
                    if mine.parse() != Ok(new) {
                        *mine = new.to_string();
                    }
                    let ranges = ranges.iter();
                    let ranges: Vec<_> = ranges.map(|(a, b)| (a.as_str(), b.as_str())).collect();
                    address.set_dhcp_ranges(&ranges);
                }
            });
            row.show_problem(problem.as_deref())
        }));
    }

    fn static_leases(&mut self, editor: &VcNetworkEditor, definition: &NetworkDef) {
        let group = self.group(&gettext("Static Leases"));
        group.set_description(Some(&gettext("These guests always get the same address")));
        let vms = vms_by_card(editor.page().connection());
        for address in definition.addresses() {
            for host in address.dhcp_hosts() {
                let mac = host.mac().or(host.id()).unwrap_or("—");
                let vm = vms.get(&mac.to_lowercase());
                let family = address.family_or_default();
                let row = static_lease(editor, &host, vm);
                let setting = Setting::Lease(family, mac.to_lowercase());
                row.add_prefix(&self.mark(setting));
                group.add(&row);
            }
        }
        if address(definition, &AddressFamily::Ipv4).is_some() {
            let add = adw::ButtonRow::builder()
                .title(gettext("_Add Static Lease"))
                .use_underline(true)
                .start_icon_name("list-add-symbolic")
                .build();
            add.connect_activated(on(editor, |editor, _: &adw::ButtonRow| {
                network_dialogs::add_lease(editor);
            }));
            group.add(&add);
        }
    }
}

/// The widgets are part of the editor, so they must not hold it.
fn on<W: IsA<glib::Object>>(
    editor: &VcNetworkEditor,
    react: impl Fn(&VcNetworkEditor, &W) + 'static,
) -> impl Fn(&W) + 'static {
    let editor = editor.downgrade();
    move |widget| {
        if let Some(editor) = editor.upgrade() {
            react(&editor, widget);
        }
    }
}

fn connect_text(editor: &VcNetworkEditor, row: &CheckedRow) {
    let react = on(editor, |editor, _: &adw::EntryRow| editor.try_rows());
    row.row.connect_changed(react);
}

fn use_family(editor: &VcNetworkEditor, family: &AddressFamily, is_on: bool) {
    if is_on == address(&editor.draft(), family).is_some() {
        return;
    }
    let stored = editor.stored();
    let had_it = address(&stored, family).is_some();
    if !is_on {
        editor.change(|network| network.remove_addresses(family));
    } else if had_it {
        editor.change(|network| restore(&stored, network, &Setting::Subnet(family.clone())));
    } else if *family == AddressFamily::Ipv6 {
        let subnet = network_dialogs::random_subnet();
        editor.change(|network| {
            if let Some(subnet) = subnet {
                add_subnet(network, subnet);
            }
        });
    } else {
        let free = call(editor.page().connection(), |libvirt| libvirt.free_subnet());
        let editor = editor.clone();
        steps::spawn(async move {
            let free = free.await.ok().flatten();
            // Any other works too, and the user can change it.
            let free = free.or_else(|| Subnet::parse("10.0.100.0/24"));
            editor.change(|network| {
                if let Some(subnet) =
                    free.filter(|_| address(network, &AddressFamily::Ipv4).is_none())
                {
                    add_subnet(network, subnet);
                }
            });
            editor.rebuild();
        });
        return;
    }
    editor.rebuild();
}

fn lease_time_row(
    editor: &VcNetworkEditor,
    family: &AddressFamily,
    time: Option<u64>,
) -> adw::ComboRow {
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
    row.connect_selected_notify(on(editor, move |editor, row: &adw::ComboRow| {
        let new = times.get(row.selected() as usize).copied().flatten();
        editor.set_address(&family, |address| address.set_lease_time(new));
        editor.edited();
    }));
    row
}

fn static_lease(
    editor: &VcNetworkEditor,
    host: &DhcpHost<&Element>,
    vm: Option<&VcVm>,
) -> adw::ActionRow {
    let mac = host.mac().or(host.id()).unwrap_or("—");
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
    button.connect_clicked(on(editor, move |editor, _: &gtk::Button| {
        editor.change(|network| {
            for mut address in network.addresses_mut() {
                let hosts = address.dhcp_hosts();
                let hosts = hosts.filter(|other| *other.element() != host);
                let hosts = hosts.map(|other| DhcpHost(other.element().clone()));
                let hosts: Vec<_> = hosts.collect();
                if hosts.len() < address.dhcp_hosts().count() {
                    address.set_dhcp_hosts(hosts);
                }
            }
        });
        editor.rebuild();
    }));
    row.add_suffix(&button);
    row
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

pub fn lease_time(seconds: Option<u64>) -> String {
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
pub struct Leases {
    pub group: adw::PreferencesGroup,
    table: Table<LeaseRow>,
    empty: gtk::Label,
    is_reading: Cell<bool>,
}

impl Leases {
    pub fn new(editor: &VcNetworkEditor) -> Rc<Self> {
        let table: Table<LeaseRow> = Table::new(&gettext("Active leases"), |row| &row.key);
        let guest = table.column(
            "guest",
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
            "address",
            &gettext("IP Address"),
            |cell, row| {
                let address = code(&row.address.to_string());
                address.set_selectable(true);
                cell.append(&address);
            },
            |a, b| a.address.cmp(&b.address),
        );
        table.column(
            "mac",
            "MAC",
            |cell, row| {
                cell.append(&code(&row.mac));
            },
            |a, b| a.mac.to_lowercase().cmp(&b.mac.to_lowercase()),
        );
        table.column(
            "expires",
            &gettext("Expires"),
            |cell, row| cell.append(&short_text(&row.expires)),
            |a, b| a.until.cmp(&b.until),
        );
        table.view.add_css_class("dense");
        let refresh = icon_button("view-refresh-symbolic", &gettext("Read the leases again"));
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Active Leases"))
            .header_suffix(&refresh)
            .build();
        group.add(&table.scrolled());
        let empty = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dimmed"])
            .build();
        group.add(&empty);

        let leases = Rc::new(Self {
            group,
            table,
            empty,
            is_reading: Cell::default(),
        });
        let read = glib::clone!(
            #[weak]
            editor,
            #[weak]
            leases,
            move || leases.read(&editor)
        );
        refresh.connect_clicked({
            let read = read.clone();
            move |_| read()
        });
        while_mapped(&leases.group, LEASE_INTERVAL, move |_| read());
        leases
    }

    fn read(self: &Rc<Self>, editor: &VcNetworkEditor) {
        if !self.group.is_mapped() || self.is_reading.replace(true) {
            return;
        }
        let network = editor.state();
        let leases = call(editor.page().connection(), |it| it.leases(&network.uuid));
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            editor,
            async move {
                let leases = leases.await;
                this.is_reading.set(false);
                match leases {
                    Ok(leases) => this.show(&editor, &editor.state(), leases),
                    // The call has logged it.
                    Err(error) => {
                        this.empty.set_visible(true);
                        this.empty.set_label(error.summary());
                    }
                }
            }
        ));
    }

    fn show(&self, editor: &VcNetworkEditor, network: &NetworkState, leases: Vec<Lease>) {
        let vms = vms_by_card(editor.page().connection());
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
