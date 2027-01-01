// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages on libvirt's test driver, which keeps everything in memory.

use std::sync::Arc;

use adw::subclass::prelude::*;
use virtual_commando_core::{ProviderRegistry, Uri};
use virtual_commando_libvirt::NetworkState;
use virtual_commando_xml::{DiskFormat, Element, ForwardMode, NetworkAddress};

use super::network_changes::Section;
use super::network_editor::VcNetworkEditor;
use super::table::Table;
use super::*;
use crate::library::Library;
use crate::ui_tests::{set_up, settle, texts, wait_until};

const HOST: &str = r"<node>
<domain type='test'>
  <name>web</name>
  <uuid>6695eb01-f6a4-8304-79aa-97f2502e193f</uuid>
  <memory>1024</memory>
  <os><type>hvm</type></os>
  <devices>
    <disk type='file' device='disk'>
      <driver name='qemu' type='qcow2'/>
      <source file='/images/web.qcow2'/>
      <target dev='vda' bus='virtio'/>
    </disk>
    <interface type='network'>
      <mac address='52:54:00:11:22:33'/>
      <source network='default'/>
    </interface>
  </devices>
</domain>
<network>
  <name>default</name>
  <uuid>6695eb01-f6a4-8304-79aa-97f2502e1930</uuid>
  <forward mode='nat'/>
  <bridge name='virbr0'/>
  <ip address='192.168.122.1' netmask='255.255.255.0'>
    <dhcp><range start='192.168.122.2' end='192.168.122.254'/></dhcp>
  </ip>
</network>
<network>
  <name>lab</name>
  <uuid>6695eb01-f6a4-8304-79aa-97f2502e1931</uuid>
  <bridge name='virbr1'/>
  <ip address='192.168.123.1' netmask='255.255.255.0'/>
</network>
<pool type='dir'>
  <name>images</name>
  <uuid>6695eb01-f6a4-8304-79aa-97f2502e1932</uuid>
  <capacity>1000000000000</capacity>
  <allocation>700000000000</allocation>
  <available>300000000000</available>
  <target><path>/images</path></target>
  <volume type='file'>
    <name>web.qcow2</name>
    <capacity>21474836480</capacity>
    <allocation>1073741824</allocation>
    <target><path>/images/web.qcow2</path><format type='qcow2'/></target>
  </volume>
  <volume type='file'>
    <name>old.qcow2</name>
    <capacity>21474836480</capacity>
    <allocation>1073741824</allocation>
    <target><path>/images/old.qcow2</path><format type='qcow2'/></target>
  </volume>
  <volume type='file'>
    <name>debian.iso</name>
    <capacity>1073741824</capacity>
    <allocation>1073741824</allocation>
    <target><path>/images/debian.iso</path><format type='raw'/></target>
  </volume>
</pool>
</node>";

pub struct Host {
    pub library: Rc<Library>,
    pub connection: VcConnection,
    pub window: adw::Window,
}

impl Host {
    pub fn new() -> Self {
        set_up();
        // Every process has its own.
        let name = format!("virtual-commando-objects-{}.xml", std::process::id());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, HOST).unwrap();
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(virtual_commando_libvirt::LibvirtProvider));
        let library = Rc::new(Library::new(registry));
        let uri = format!("test://{}", file.display());
        let connection = library.add(Uri::parse(&uri).unwrap());
        connection.open();
        wait_until(|| connection.state() == ConnectionState::Connected);
        std::fs::remove_file(&file).unwrap();
        let window = adw::Window::builder()
            .default_width(1100)
            .default_height(800)
            .build();
        Self {
            library,
            connection,
            window,
        }
    }

    fn networks(&self) -> VcNetworksPage {
        let page = VcNetworksPage::new(&self.connection);
        self.window.set_content(Some(&page));
        self.window.present();
        wait_until(|| !page.networks().is_empty());
        settle();
        page
    }

    fn storage(&self) -> VcStoragePage {
        let page = VcStoragePage::new(&self.connection, &self.library);
        self.window.set_content(Some(&page));
        self.window.present();
        wait_until(|| !page.volumes().is_empty());
        settle();
        page
    }

    fn dialog(&self) -> adw::Dialog {
        settle();
        self.window.visible_dialog().expect("a dialog")
    }

    /// Clicks a button of the dialog and waits until it is gone.
    fn accept(&self, label: &str) {
        let dialog = self.dialog();
        click(&dialog, label);
        wait_until(|| self.window.visible_dialog().as_ref() != Some(&dialog));
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.window.destroy();
    }
}

fn find<T: IsA<gtk::Widget>>(
    widget: &impl IsA<gtk::Widget>,
    fits: &dyn Fn(&T) -> bool,
) -> Option<T> {
    let widget = widget.upcast_ref::<gtk::Widget>();
    if let Some(found) = widget.downcast_ref::<T>()
        && widget.is_visible()
        && fits(found)
    {
        return Some(found.clone());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(found) = find(&widget, fits) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

fn row<T: IsA<gtk::Widget> + IsA<adw::PreferencesRow>>(
    widget: &impl IsA<gtk::Widget>,
    title: &str,
) -> T {
    find(widget, &|row: &T| row.title() == title)
        .unwrap_or_else(|| panic!("no row {title}: {:#?}", texts(widget)))
}

/// By its label or tooltip.
fn button(widget: &impl IsA<gtk::Widget>, name: &str) -> gtk::Button {
    find(widget, &|button: &gtk::Button| {
        button.label().as_deref() == Some(name) || button.tooltip_text().as_deref() == Some(name)
    })
    .unwrap_or_else(|| panic!("no button {name}: {:#?}", texts(widget)))
}

fn click(widget: &impl IsA<gtk::Widget>, name: &str) {
    let button = button(widget, name);
    assert!(button.is_sensitive(), "{name}");
    button.emit_clicked();
    settle();
}

fn shows(widget: &impl IsA<gtk::Widget>, text: &str) -> bool {
    texts(widget).iter().any(|other| other.contains(text))
}

/// The test driver does not show changes for the next start of a network.
fn stop(host: &Host, page: &VcNetworksPage) {
    click(page, "Stop “default”");
    host.accept("_Stop");
    wait_until(|| !network(page, "default").active);
    settle();
}

/// Opens the settings of a network.
fn open(page: &VcNetworksPage, name: &str) -> VcNetworkEditor {
    page.open_settings(&network(page, name));
    let editor = page.editor().unwrap();
    wait_until(|| editor.imp().list.is_mapped());
    editor
}

/// Shows a page of the settings, or their XML.
fn show_view(editor: &VcNetworkEditor, section: Option<Section>) {
    let modes = editor.imp().mode.get();
    modes.set_active_name(Some(if section.is_some() { "settings" } else { "xml" }));
    if let Some(section) = section {
        editor.show_section(section);
    }
    settle();
}

fn apply(editor: &VcNetworkEditor) {
    click(editor, "_Apply");
    wait_until(|| !editor.has_changes());
    settle();
}

fn waits(editor: &VcNetworkEditor) -> Vec<String> {
    let waits = editor.imp().waits.borrow();
    waits.iter().map(|change| change.label.clone()).collect()
}

fn network(page: &VcNetworksPage, name: &str) -> NetworkState {
    let mut networks = page.networks().into_iter();
    networks.find(|network| network.name == name).unwrap()
}

#[gtk::test]
fn the_table_shows_every_network() {
    let host = Host::new();
    let page = host.networks();
    for text in [
        "default",
        "lab",
        "NAT",
        "Isolated",
        "virbr0",
        "192.168.123.0/24",
        "2 networks · 2 running",
    ] {
        assert!(shows(&page, text), "{text}: {:#?}", texts(&page));
    }
    page.table().view.emit_by_name::<()>("activate", &[&0u32]);
    settle();
    let editor = page.editor().unwrap();
    wait_until(|| editor.imp().list.is_mapped());
    assert_eq!(editor.state().name, "default");
    for text in ["Any physical device", "192.168.122.0/24"] {
        wait_until(|| shows(&editor, text));
    }

    // Shown, but grey, because libvirt can't change it.
    for title in ["Name", "Bridge", "UUID"] {
        let row: adw::ActionRow = row(&editor, title);
        assert!(row.has_css_class("read-only"), "{title}");
    }

    // Looking at every page changes nothing.
    for section in Section::ALL.map(Some).into_iter().chain([None]) {
        show_view(&editor, section);
        assert!(!editor.has_changes(), "{section:?}");
    }
    editor.close();
    settle();
    assert!(host.window.visible_dialog().is_none());

    // The users of the selected network are at the bottom.
    let users = page.imp().users.clone();
    wait_until(|| shows(&page, "Virtual Machines on “default”"));
    wait_until(|| shows(&users, "web") && shows(&users, "Connected now"));
    assert!(page.table().select(&network(&page, "lab").uuid));
    settle();
    wait_until(|| shows(&page, "Virtual Machines on “lab”"));
    wait_until(|| shows(&users, "No virtual machine uses this network"));
    // It stays selected when something changes.
    click(&page, "Stop “lab”");
    wait_until(|| !network(&page, "lab").active);
    settle();
    assert_eq!(page.table().selected().unwrap().network.name, "lab");
}

#[gtk::test]
fn a_network_can_be_added_stopped_and_deleted() {
    let host = Host::new();
    let page = host.networks();
    network_dialogs::add(&page);
    let dialog = host.dialog();
    let name: adw::EntryRow = row(&dialog, "Name");
    let subnet: adw::EntryRow = row(&dialog, "IPv4 subnet");
    wait_until(|| !subnet.text().is_empty());
    assert_eq!(name.text(), "nat");
    row::<adw::ComboRow>(&dialog, "Mode").set_selected(1);
    assert_eq!(name.text(), "isolated");
    name.set_text("mine");
    row::<adw::ComboRow>(&dialog, "Mode").set_selected(0);
    assert_eq!(name.text(), "mine");
    assert!(button(&dialog, "_Add").is_sensitive());
    for (row, wrong, right) in [
        (&name, "default", "mine"),
        (&subnet, "192.168.122.0/25", "10.9.8.0/24"),
    ] {
        row.set_text(wrong);
        assert!(!button(&dialog, "_Add").is_sensitive(), "{wrong}");
        assert!(row.has_css_class("error"));
        row.set_text(right);
        assert!(!row.has_css_class("error"));
    }
    host.accept("_Add");
    let find = || page.networks().into_iter().find(|it| it.name == "mine");
    wait_until(|| find().is_some());
    let new = find().unwrap();
    assert!(new.active && new.autostart);
    assert_eq!(new.definition.forward_mode(), Some(ForwardMode::Nat));
    assert_eq!(
        networks::subnets(&new.definition)[0].to_string(),
        "10.9.8.0/24"
    );

    // Nobody uses it, so it stops without a question.
    click(&page, "Stop “mine”");
    wait_until(|| !network(&page, "mine").active);
    settle();
    click(&page, "Start “mine”");
    wait_until(|| network(&page, "mine").active);

    let uuid = network(&page, "mine").uuid.to_variant();
    let editor = open(&page, "mine");
    page.activate_action("network.delete", Some(&uuid)).unwrap();
    host.accept("_Delete");
    wait_until(|| page.networks().iter().all(|network| network.name != "mine"));
    // Its settings go away with it.
    wait_until(|| !editor.is_mapped());
}

#[gtk::test]
fn the_settings_change_the_network() {
    let host = Host::new();
    let page = host.networks();
    stop(&host, &page);
    let editor = open(&page, "default");
    let draft = |read: &dyn Fn(&NetworkAddress<&Element>) -> String| {
        let network = editor.draft();
        let address = network.addresses().next().unwrap();
        read(&address)
    };
    let ranges = || draft(&network_changes::ranges_text);
    show_view(&editor, Some(Section::Ipv4));
    let subnet: adw::EntryRow = row(&editor, "Subnet");
    subnet.set_text("192.168.123.0/24");
    assert!(subnet.has_css_class("error"));
    assert!(!button(&editor, "_Apply").is_sensitive());
    assert!(!editor.imp().list.is_sensitive());
    subnet.set_text("192.168.122.0/24");
    assert!(!editor.has_changes());
    // While typing, it is another subnet for a moment.
    for text in ["10.1.0.0/2", "10.1.0.0/24"] {
        subnet.set_text(text);
    }
    assert_eq!(ranges(), "10.1.0.2 – 10.1.0.254");
    wait_until(|| shows(&editor, "10.1.0.1"));
    // It is not running.
    assert_eq!(waits(&editor), [""; 0]);

    show_view(&editor, Some(Section::Dhcp));
    let end: adw::EntryRow = row(&editor, "End");
    end.set_text("10.1.0.1");
    assert!(end.has_css_class("error"));
    // Both are wrong until the second one is right.
    let start: adw::EntryRow = row(&editor, "Start");
    end.set_text("10.1.0.20");
    start.set_text("10.1.0.50");
    assert!(start.has_css_class("error"));
    end.set_text("10.1.0.100");
    assert!(!start.has_css_class("error") && !end.has_css_class("error"));
    assert_eq!(ranges(), "10.1.0.50 – 10.1.0.100");
    row::<adw::ComboRow>(&editor, "Lease time").set_selected(3);
    let time = || draft(&|address| format!("{:?}", address.lease_time()));
    assert_eq!(time(), "Some(43200)");

    let hosts = || {
        draft(&|address| {
            let hosts = address.dhcp_hosts();
            let hosts: Vec<_> = hosts
                .map(|host| format!("{} {}", host.mac().unwrap(), host.ip().unwrap()))
                .collect();
            hosts.join(" ")
        })
    };
    network_dialogs::add_lease(&editor);
    let dialog = host.dialog();
    // The card of the only VM is already chosen.
    assert!(find(&dialog, &|row: &adw::EntryRow| row.title() == "MAC address").is_none());
    let address: adw::EntryRow = row(&dialog, "IP address");
    assert_eq!(address.text(), "10.1.0.10");
    address.set_text("10.1.0.1");
    assert!(!button(&dialog, "_Add").is_sensitive());
    address.set_text("10.1.0.7");
    host.accept("_Add");
    assert_eq!(hosts(), "52:54:00:11:22:33 10.1.0.7");

    // Nothing has happened to the network yet.
    page.read();
    settle();
    let stored = network(&page, "default").definition;
    assert_eq!(
        networks::subnets(&stored)[0].to_string(),
        "192.168.122.0/24"
    );
    apply(&editor);
    let stored = network(&page, "default").definition;
    assert_eq!(stored, editor.draft());
    assert_eq!(hosts(), "52:54:00:11:22:33 10.1.0.7");

    show_view(&editor, Some(Section::Dhcp));
    click(&editor, "Remove the static lease of “web”");
    settle();
    assert_eq!(hosts(), "");
    let switch = |title: &str, is_on: bool| {
        row::<adw::SwitchRow>(&editor, title).set_active(is_on);
        settle();
    };
    switch("Give out addresses", false);
    assert_eq!(ranges(), "Off");
    // The old range comes back.
    switch("Give out addresses", true);
    assert_eq!(ranges(), "10.1.0.50 – 10.1.0.100");
    show_view(&editor, Some(Section::Ipv6));
    let count = || networks::subnets(&editor.draft()).len();
    switch("Use IPv6", true);
    assert_eq!(count(), 2);
    switch("Use IPv6", false);
    assert_eq!(count(), 1);
    show_view(&editor, Some(Section::Ipv4));
    switch("Use IPv4", false);
    assert_eq!(count(), 0);
    switch("Use IPv4", true);
    wait_until(|| count() == 1);
    assert_eq!(ranges(), "10.1.0.50 – 10.1.0.100");

    show_view(&editor, Some(Section::Overview));
    row::<adw::ComboRow>(&editor, "Mode").set_selected(1);
    settle();
    assert!(editor.draft().forward_mode().is_none());
    click(&editor, "Re_vert");
    wait_until(|| !editor.has_changes());
    assert_eq!(editor.draft().forward_mode(), Some(ForwardMode::Nat));
}

#[gtk::test]
fn waiting_changes_can_be_undone() {
    let host = Host::new();
    let page = host.networks();
    let editor = open(&page, "default");
    let bar = editor.imp().waiting.get();
    assert!(!bar.reveals_child());
    row::<adw::ComboRow>(&editor, "Mode").set_selected(1);
    settle();
    assert!(bar.reveals_child());
    wait_until(|| shows(&bar, "Mode will change after the network restarts"));
    // The running network takes over DHCP changes when they are applied.
    show_view(&editor, Some(Section::Dhcp));
    row::<adw::ComboRow>(&editor, "Lease time").set_selected(1);
    assert_eq!(waits(&editor), ["Mode"]);
    show_view(&editor, Some(Section::Ipv4));
    row::<adw::EntryRow>(&editor, "Subnet").set_text("10.1.0.0/24");
    assert_eq!(waits(&editor), ["Mode", "IPv4 subnet", "Lease time"]);
    assert!(shows(
        &bar,
        "3 changes will apply after the network restarts"
    ));

    let review = || {
        let button = editor.imp().review_button.get();
        button.popup();
        let popover = button.popover().unwrap();
        wait_until(|| popover.is_mapped());
        popover
    };
    wait_until(|| shows(&review(), "192.168.122.0/24 → 10.1.0.0/24"));
    click(&review(), "Undo “IPv4 subnet”");
    let subnet = || networks::subnets(&editor.draft())[0].to_string();
    assert_eq!(subnet(), "192.168.122.0/24");
    assert_eq!(row::<adw::EntryRow>(&editor, "Subnet").text(), subnet());
    assert_eq!(waits(&editor), ["Mode"]);
    click(&review(), "_Undo All");
    assert!(!bar.reveals_child());
    // Only the lease time is left, which is not in the queue.
    assert_eq!(editor.imp().unsaved.borrow().len(), 1);

    // It asks before the rest gets lost.
    assert!(!editor.can_close());
    editor.close();
    wait_until(|| shows(&host.dialog(), "Apply Changes?"));
    host.accept("_Discard");
    wait_until(|| host.window.visible_dialog().is_none());
    let stored = network(&page, "default").definition;
    assert_eq!(stored.addresses().next().unwrap().lease_time(), None);
}

#[gtk::test]
fn the_xml_is_part_of_the_changes() {
    let host = Host::new();
    let page = host.networks();
    stop(&host, &page);
    let editor = open(&page, "default");
    show_view(&editor, None);
    let view = editor.imp().xml_view.get();
    let text = view.text();
    let typed = text.replace("<bridge", "<domain name='lan'/><bridge");
    view.type_text(&typed);
    settle();
    assert!(button(&editor, "_Apply").is_sensitive());
    show_view(&editor, Some(Section::Overview));
    wait_until(|| shows(&editor, "lan"));
    show_view(&editor, None);

    view.type_text("<network>");
    settle();
    assert!(!button(&editor, "_Apply").is_sensitive());
    assert!(!editor.imp().mode.is_sensitive());
    view.type_text(&typed);
    settle();
    apply(&editor);
    let stored = || network(&page, "default").definition;
    wait_until(|| stored().domain() == Some("lan"));

    // Another program changes it while nothing is open here, and then while
    // there are changes.
    let change = |domain: &str| {
        let old = stored();
        let mut new = old.clone();
        new.set_domain(Some(domain));
        let uuid = network(&page, "default").uuid;
        let work = call(&host.connection, |it| it.change_network(&uuid, old, new));
        gtk::glib::MainContext::default().block_on(work).unwrap();
        page.read();
        wait_until(|| stored().domain() == Some(domain));
    };
    change("other");
    wait_until(|| editor.draft().domain() == Some("other"));
    assert!(!editor.has_changes());
    view.type_text(&view.text().replace("other", "mine"));
    settle();
    change("third");
    assert_eq!(editor.draft().domain(), Some("mine"));
    click(&editor, "_Apply");
    wait_until(|| shows(&host.dialog(), "Could Not Change “default”"));
    host.accept("_Close");
    assert_eq!(stored().domain(), Some("third"));
    click(&editor, "Re_vert");
    wait_until(|| editor.draft().domain() == Some("third"));
}

#[gtk::test]
fn the_networks_page_goes_away() {
    let host = Host::new();
    let page = host.networks();
    let editor = open(&page, "default");
    for section in Section::ALL.map(Some).into_iter().chain([None]) {
        show_view(&editor, section);
    }
    network_dialogs::add_lease(&editor);
    host.dialog().force_close();
    settle();
    editor.force_close();
    network_dialogs::add(&page);
    host.dialog().force_close();
    let weak = (page.downgrade(), editor.downgrade());
    drop((page, editor));
    host.window.set_content(gtk::Widget::NONE);
    settle();
    wait_until(|| weak.0.upgrade().is_none() && weak.1.upgrade().is_none());
}

#[gtk::test]
fn a_network_can_be_cloned() {
    let host = Host::new();
    let page = host.networks();
    let clone = |name: &str| {
        let uuid = network(&page, name).uuid.to_variant();
        page.activate_action("network.clone", Some(&uuid)).unwrap();
        wait_until(|| page.editor().is_some_and(|editor| editor.is_mapped()));
        settle();
        page.editor().unwrap()
    };
    // Nothing is there until Create.
    let editor = clone("default");
    assert_eq!(editor.draft().name(), Some("default-2"));
    assert!(editor.can_close());
    editor.close();
    settle();
    drop(editor);
    page.read();
    settle();
    assert_eq!(page.networks().len(), 2);
    wait_until(|| page.editor().is_none());

    let editor = clone("default");
    let name: adw::EntryRow = row(&editor, "Name");
    name.set_text("lab");
    assert!(name.has_css_class("error"));
    assert!(!button(&editor, "_Create").is_sensitive());
    name.set_text("copy");
    wait_until(|| shows(&editor, "copy"));
    let subnet = networks::subnets(&editor.draft())[0];
    let others = page.networks().into_iter();
    let mut others = others.flat_map(|network| networks::subnets(&network.definition));
    assert!(others.all(|other| !other.overlaps(&subnet)));
    show_view(&editor, Some(Section::Dhcp));
    show_view(&editor, None);
    assert!(editor.imp().xml_view.text().contains("<name>copy</name>"));
    // It asks, because the name would get lost.
    editor.close();
    wait_until(|| shows(&host.dialog(), "Create the Network?"));
    host.accept("_Cancel");
    click(&editor, "_Create");
    let new = || page.networks().into_iter().find(|it| it.name == "copy");
    wait_until(|| new().is_some());
    settle();
    let new = new().unwrap();
    assert!(!new.active);
    assert_ne!(new.uuid, network(&page, "default").uuid);
    assert_eq!(networks::subnets(&new.definition), [subnet]);
    assert_eq!(new.definition.forward_mode(), Some(ForwardMode::Nat));
    assert_eq!(page.table().selected().unwrap().network.name, "copy");
    wait_until(|| host.window.visible_dialog().is_none());
}

/// The names of the visible rows, with one dot for each level.
fn tree(table: &Table<(&'static str, &'static str)>) -> Vec<String> {
    let model = table.view.model().unwrap();
    let rows = model.iter::<glib::Object>().map(Result::unwrap);
    let rows = rows.map(|row| row.downcast::<gtk::TreeListRow>().unwrap());
    let texts = rows.map(|row| {
        let place = find(&table.view, &|it: &gtk::TreeExpander| {
            it.list_row().as_ref() == Some(&row)
        });
        let name = place.map(|place| place.widget_name());
        ".".repeat(row.depth() as usize) + &name.unwrap_or_default()
    });
    texts.collect()
}

#[gtk::test]
fn rows_can_be_below_others() {
    set_up();
    let table: Table<(&str, &str)> = Table::new_tree(
        "",
        |row| row.0,
        |row| Some(row.1).filter(|it| !it.is_empty()),
    );
    let fill = |cell: &gtk::Box, row: &(&str, &str)| cell.append(&table::text(row.0));
    let name = table.column("name", "Name", fill, |a, b| a.0.cmp(b.0));
    let window = gtk::Window::builder().child(&table.view).build();
    window.present();
    let mut rows = vec![("c", "b"), ("a", ""), ("b", "a"), ("d", "gone"), ("e", "a")];
    // Two that are based on each other, and one on top of them.
    rows.extend([("x", "y"), ("y", "x"), ("z", "x")]);
    table.update(&rows);
    settle();
    let all = ["a", ".b", "..c", ".e", "d", "x", ".z", "y"];
    wait_until(|| tree(&table) == all);

    let model = table.view.model().unwrap();
    let row = |index| {
        let row = model.item(index);
        row.and_downcast::<gtk::TreeListRow>().unwrap()
    };
    row(1).set_expanded(false);
    settle();
    let closed = ["a", ".b", ".e", "d", "x", ".z", "y"];
    assert_eq!(tree(&table), closed);
    // It stays like that when something changes, and also for a new row.
    table.update(&rows);
    settle();
    assert_eq!(tree(&table), closed);
    rows.push(("f", "b"));
    table.update(&rows);
    settle();
    assert_eq!(tree(&table), closed);
    table
        .view
        .sort_by_column(Some(&name), gtk::SortType::Descending);
    settle();
    assert_eq!(tree(&table), ["y", "x", ".z", "d", "a", ".e", ".b"]);
    row(6).set_expanded(true);
    settle();
    assert_eq!(tree(&table)[6..], [".b", "..f", "..c"]);
    // The base goes away.
    rows.retain(|row| row.0 != "a");
    table.update(&rows);
    settle();
    let left = ["y", "x", ".z", "e", "d", "b", ".f", ".c"];
    assert_eq!(tree(&table), left);
    table.update(&[]);
    assert_eq!(model.n_items(), 0);
    window.destroy();
}

#[gtk::test]
fn columns_can_be_hidden_and_resized() {
    let host = Host::new();
    let page = host.networks();
    let columns = |page: &VcNetworksPage| {
        let columns = page.table().view.columns();
        let columns = columns.iter::<gtk::ColumnViewColumn>();
        columns.map(Result::unwrap).collect::<Vec<_>>()
    };
    let titles = |page: &VcNetworksPage| {
        let visible = columns(page).into_iter().filter(|it| it.is_visible());
        let titles = visible.map(|it| it.title().unwrap().to_string());
        titles.collect::<Vec<_>>()
    };
    let all = ["Name", "Mode", "Device", "Subnet", "DHCP", "Autostart", ""];
    assert_eq!(titles(&page), all);
    let run = |page: &VcNetworksPage, name: &str| {
        let action = format!("columns.{name}");
        page.table().view.activate_action(&action, None).unwrap();
        settle();
    };
    run(&page, "dhcp");
    // One column has to stay.
    run(&page, "name");
    assert_eq!(titles(&page).len(), all.len() - 1);
    assert!(columns(&page)[0].is_resizable() && columns(&page)[0].expands());
    columns(&page)[0].set_fixed_width(300);
    let settings = crate::settings::app();
    let saved = || settings.value("network-columns").print(false);
    wait_until(|| saved().contains("300") && saved().contains("dhcp"));

    // The first column takes over the space of a hidden one.
    run(&page, "mode");
    assert!(columns(&page)[0].expands());
    assert_eq!(columns(&page)[0].fixed_width(), -1);
    run(&page, "mode");
    columns(&page)[0].set_fixed_width(300);
    wait_until(|| saved().contains("300") && !saved().contains("mode"));

    // The next page starts with that.
    let next = host.networks();
    assert_eq!(titles(&next), titles(&page));
    assert_eq!(columns(&next)[0].fixed_width(), 300);
    assert!(!columns(&next)[0].expands());
    run(&next, "reset");
    wait_until(|| saved() == "{}");
    for page in [&page, &next] {
        assert_eq!(titles(page), all);
        assert_eq!(columns(page)[0].fixed_width(), -1);
        assert!(columns(page)[0].expands());
    }
}

fn all<T: IsA<gtk::Widget>>(widget: &impl IsA<gtk::Widget>, found: &mut Vec<T>) {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(widget.clone().downcast::<T>());
        all(&widget, found);
        child = widget.next_sibling();
    }
}

/// What is in a menu, with what each item does.
fn items_of(menu: &gtk::PopoverMenu) -> Vec<String> {
    fn add(menu: &gtk::gio::MenuModel, items: &mut Vec<String>) {
        for index in 0..menu.n_items() {
            let value = |name| {
                let value = menu.item_attribute_value(index, name, None);
                value.map(|value| value.to_string()).unwrap_or_default()
            };
            items.push(["label", "action", "target"].map(value).join(" "));
            if let Some(section) = menu.item_link(index, "section") {
                add(&section, items);
            }
        }
    }
    let mut items = Vec::new();
    add(&menu.menu_model().expect("a menu"), &mut items);
    items
}

/// A right-click on each row shows what its button shows.
fn check_menus(view: &gtk::ColumnView) {
    let mut buttons: Vec<gtk::MenuButton> = Vec::new();
    all(view, &mut buttons);
    assert!(!buttons.is_empty());
    wait_until(|| buttons.iter().all(|button| button.width() > 0));
    let controllers = view.observe_controllers();
    let clicks = controllers.iter::<glib::Object>().map(Result::unwrap);
    let mut clicks = clicks.filter_map(|it| it.downcast::<gtk::GestureClick>().ok());
    let click = clicks.find(|it| it.button() == 3).unwrap();
    for button in buttons {
        let popover = button.popover().and_downcast::<gtk::PopoverMenu>();
        let expected = items_of(&popover.unwrap());
        // Beside the texts in the row.
        let bounds = button.compute_bounds(view).unwrap();
        let (x, y) = (20.0, bounds.y() + bounds.height() / 2.0);
        click.emit_by_name::<()>("pressed", &[&1, &x, &f64::from(y)]);
        let page = view.ancestor(adw::Bin::static_type()).unwrap();
        let menu = find(&page, &|menu: &gtk::PopoverMenu| {
            menu.parent().as_ref() == Some(&page)
        });
        let menu = menu.expect("a menu at the pointer");
        assert_eq!(items_of(&menu), expected);
        assert!(!menu.has_arrow());
        menu.popdown();
        settle();
        wait_until(|| menu.parent().is_none());
    }
}

/// The titles of the columns, each with whether a click on it sorts.
fn check_sorting(view: &gtk::ColumnView) {
    for column in view.columns().iter::<gtk::ColumnViewColumn>() {
        let column = column.unwrap();
        let title = column.title().unwrap_or_default();
        assert_eq!(column.sorter().is_some(), !title.is_empty(), "{title}");
        if !title.is_empty() {
            for order in [gtk::SortType::Ascending, gtk::SortType::Descending] {
                view.sort_by_column(Some(&column), order);
                settle();
            }
        }
    }
    view.sort_by_column(None, gtk::SortType::Ascending);
}

#[gtk::test]
fn rows_have_one_menu_and_every_column_sorts() {
    let host = Host::new();
    let page = host.networks();
    check_menus(&page.table().view);
    check_sorting(&page.table().view);
    let page = host.storage();
    check_menus(&page.table().view);
    check_sorting(&page.table().view);
}

/// Picks an item of the menu of a volume.
fn pick(page: &VcStoragePage, action: &str, volume: &str) {
    page.activate_action(&format!("volume.{action}"), Some(&volume.to_variant()))
        .unwrap();
    settle();
}

fn volume_names(page: &VcStoragePage) -> Vec<String> {
    let volumes = page.volumes();
    let mut names: Vec<_> = volumes.iter().map(|it| it.name().to_owned()).collect();
    names.sort();
    names
}

#[gtk::test]
fn the_storage_page_shows_who_uses_what() {
    let host = Host::new();
    let page = host.storage();
    for text in [
        "images",
        "Directory · /images",
        "Volumes in “images”",
        "3 volumes · 1 not used by any VM",
        "ISO image",
        "20 GiB",
        "web",
    ] {
        assert!(shows(&page, text), "{text}: {:#?}", texts(&page));
    }
    let all = texts(&page);
    let count = |text: &str| all.iter().filter(|other| *other == text).count();
    assert_eq!(count("Not used by any VM"), 1);
    assert_eq!(count("No VM"), 1);

    // Its own VM needs it.
    pick(&page, "delete", "web.qcow2");
    wait_until(|| host.window.visible_dialog().is_some());
    wait_until(|| shows(&host.dialog(), "“web” uses it"));
    host.accept("_Close");
    assert_eq!(page.volumes().len(), 3);
}

#[gtk::test]
fn volumes_are_made_resized_copied_and_deleted() {
    let host = Host::new();
    let page = host.storage();
    click(&page, "_New Volume");
    let dialog = host.dialog();
    let name: adw::EntryRow = row(&dialog, "Name");
    assert_eq!(name.text(), "disk");
    name.set_text("old");
    assert!(!button(&dialog, "_Create").is_sensitive());
    // That is another file.
    row::<adw::ComboRow>(&dialog, "Format").set_selected(1);
    assert!(button(&dialog, "_Create").is_sensitive());
    name.set_text("data");
    row::<adw::SpinRow>(&dialog, "Size (GiB)").set_value(3.0);
    host.accept("_Create");
    let capacity = |name: &str| {
        let mut volumes = page.volumes().into_iter();
        let volume = volumes.find(|volume| volume.name() == name);
        volume.and_then(|volume| volume.definition.capacity())
    };
    wait_until(|| capacity("data.img") == Some(3 << 30));

    pick(&page, "resize", "data.img");
    row::<adw::SpinRow>(&host.dialog(), "Grow by (GiB)").set_value(2.0);
    wait_until(|| shows(&host.dialog(), "5 GiB"));
    let form = host.dialog();
    // The test driver can't do it, so the form stays.
    host.accept("_Resize");
    wait_until(|| shows(&host.dialog(), "Could Not Resize the Volume"));
    host.accept("_Close");
    assert_eq!(host.dialog(), form);
    assert!(button(&form, "_Resize").is_sensitive());
    form.force_close();
    assert_eq!(capacity("data.img"), Some(3 << 30));

    pick(&page, "clone", "old.qcow2");
    let name: adw::EntryRow = row(&host.dialog(), "Name of the copy");
    assert_eq!(name.text(), "old-copy.qcow2");
    host.accept("_Clone");
    wait_until(|| capacity("old-copy.qcow2").is_some());

    pick(&page, "delete", "old-copy.qcow2");
    wait_until(|| host.window.visible_dialog().is_some());
    host.accept("_Delete");
    wait_until(|| volume_names(&page) == ["data.img", "debian.iso", "old.qcow2", "web.qcow2"]);
    let jobs = host.library.jobs().jobs().clone();
    wait_until(|| jobs.n_items() == 0);
}

#[gtk::test]
fn new_volumes_have_more_options() {
    let host = Host::new();
    let page = host.storage();
    click(&page, "_New Volume");
    let dialog = host.dialog();
    row::<adw::ExpanderRow>(&dialog, "Advanced").set_expanded(true);
    let kind: adw::ComboRow = row(&dialog, "Format");
    let full: adw::SwitchRow = row(&dialog, "Allocate the entire volume now");
    let backing: adw::EntryRow = row(&dialog, "Backing file");
    let size: adw::SpinRow = row(&dialog, "Size (GiB)");
    assert!(!full.is_active() && backing.is_sensitive());
    kind.set_selected(1);
    assert!(full.is_active() && !backing.is_sensitive());
    size.set_value(1000.0);
    // There is less space.
    assert!(!button(&dialog, "_Create").is_sensitive());
    full.set_active(false);
    assert!(button(&dialog, "_Create").is_sensitive());
    kind.set_selected(0);
    assert!(!full.is_active());

    size.set_value(5.0);
    for wrong in ["old.qcow2", "/images/none"] {
        backing.set_text(wrong);
        assert!(!button(&dialog, "_Create").is_sensitive());
        wait_until(|| backing.has_css_class("error"));
    }
    backing.set_text("/images/old.qcow2");
    assert!(!full.is_sensitive());
    wait_until(|| button(&dialog, "_Create").is_sensitive());
    // As large as the image that it is based on.
    assert_eq!(size.value(), 20.0);
    size.set_value(19.0);
    assert!(!button(&dialog, "_Create").is_sensitive());
    size.set_value(30.0);
    host.accept("_Create");
    let new = || {
        let mut volumes = page.volumes().into_iter();
        volumes.find(|volume| volume.name() == "disk.qcow2")
    };
    wait_until(|| new().is_some());
    let new = new().unwrap().definition;
    assert_eq!(new.backing_path(), Some("/images/old.qcow2"));
    assert_eq!(new.backing_format(), Some(DiskFormat::Qcow2));
    // It is below that one, which can hide it.
    settle();
    let expander = || {
        find(&page, &|it: &gtk::TreeExpander| {
            it.widget_name() == "disk.qcow2"
        })
    };
    let parent = expander().unwrap().list_row().unwrap().parent().unwrap();
    assert!(parent.is_expandable());
    parent.set_expanded(false);
    page.read_volumes();
    settle();
    assert!(expander().is_none() && shows(&page, "old.qcow2"));
}

#[gtk::test]
fn a_volume_needs_another_pool_to_move_to() {
    let host = Host::new();
    let page = host.storage();
    pick(&page, "move", "web.qcow2");
    wait_until(|| shows(&host.dialog(), "There Is No Other Pool"));
    host.accept("_Close");
    storage_dialogs::add_pool(&page);
    row::<adw::EntryRow>(&host.dialog(), "Name").set_text("fast");
    row::<adw::EntryRow>(&host.dialog(), "Folder on the host").set_text("/srv/fast");
    host.accept("_Add");
    wait_until(|| page.pools().len() == 2);
    wait_until(|| page.pool().is_some_and(|pool| pool.name == "fast"));
    page.show_next(page.pools()[1].uuid.clone());
    wait_until(|| page.volumes().len() == 3);
    pick(&page, "move", "web.qcow2");
    let dialog = host.dialog();
    wait_until(|| shows(&dialog, "“web” uses it"));
    let target: adw::ComboRow = row(&dialog, "New storage pool");
    assert!(target.subtitle().unwrap().starts_with("/srv/fast"));
    // The test driver has no files.
    host.accept("_Move");
    wait_until(|| shows(&host.dialog(), "Could Not Move the Volume"));
    host.accept("_Close");
    host.dialog().force_close();
}

#[gtk::test]
fn a_pool_can_be_added_stopped_and_deleted() {
    let host = Host::new();
    let page = host.storage();
    storage_dialogs::add_pool(&page);
    let dialog = host.dialog();
    let folder: adw::EntryRow = row(&dialog, "Folder on the host");
    assert!(!button(&dialog, "_Add").is_sensitive() && !folder.has_css_class("error"));
    for wrong in ["images", "/", "/images/"] {
        folder.set_text(wrong);
        assert!(folder.has_css_class("error"), "{wrong}");
        assert!(!button(&dialog, "_Add").is_sensitive());
    }
    row::<adw::EntryRow>(&dialog, "Name").set_text("iso");
    folder.set_text("/srv/iso");
    host.accept("_Add");
    let is_selected = || page.pool().is_some_and(|pool| pool.name == "iso");
    wait_until(is_selected);
    let pool = || {
        let mut pools = page.pools().into_iter();
        pools.find(|pool| pool.name == "iso")
    };
    assert!(pool().unwrap().active && pool().unwrap().autostart);
    wait_until(|| shows(&page, "No Volumes"));

    let run = |name: &str| {
        let actions = &page.imp().actions;
        wait_until(|| actions.is_action_enabled(name));
        page.activate_action(&format!("pool.{name}"), None).unwrap();
    };
    run("autostart");
    wait_until(|| !pool().unwrap().autostart);
    run("stop");
    host.accept("_Stop");
    wait_until(|| shows(&page, "This Pool Is Not Running"));
    assert!(!button(&page, "_New Volume").is_sensitive());
    run("start");
    wait_until(|| pool().unwrap().active && shows(&page, "No Volumes"));
    run("refresh");
    run("delete");
    host.accept("_Delete");
    wait_until(|| pool().is_none());
    wait_until(|| page.volumes().len() == 3);
    assert_eq!(page.pool().unwrap().name, "images");
}

#[gtk::test]
fn the_storage_page_goes_away() {
    let host = Host::new();
    let page = host.storage();
    let pool = page.pool().unwrap();
    let volume = page.volumes()[0].clone();
    storage_dialogs::add_pool(&page);
    host.dialog().force_close();
    storage_dialogs::new_volume(&page, &pool);
    host.dialog().force_close();
    storage_dialogs::resize(&page, &pool, &volume);
    host.dialog().force_close();
    storage_dialogs::clone(&page, &pool, &volume);
    host.dialog().force_close();
    let weak = page.downgrade();
    drop(page);
    host.window.set_content(gtk::Widget::NONE);
    settle();
    wait_until(|| weak.upgrade().is_none());
}
