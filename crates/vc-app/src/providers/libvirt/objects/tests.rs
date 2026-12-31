// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages on libvirt's test driver, which keeps everything in memory.

use std::sync::Arc;

use adw::subclass::prelude::*;
use virtual_commando_core::{ProviderRegistry, Uri};
use virtual_commando_libvirt::NetworkState;
use virtual_commando_xml::{DiskFormat, ForwardMode};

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

struct Host {
    library: Rc<Library>,
    connection: VcConnection,
    window: adw::Window,
}

impl Host {
    fn new() -> Self {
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

/// Types a new value and presses the button of the row.
fn change(row: &adw::EntryRow, text: &str) {
    row.set_text(text);
    row.emit_by_name::<()>("apply", &[]);
    settle();
}

fn show_view(page: &VcNetworksPage, name: &str) {
    let views = find(page, &|_: &adw::ToggleGroup| true).unwrap();
    views.set_active_name(Some(name));
    settle();
}

fn network(page: &VcNetworksPage, name: &str) -> NetworkState {
    let mut networks = page.networks().into_iter();
    networks.find(|network| network.name == name).unwrap()
}

/// The test driver does not show changes for the next start of a network.
fn stop(host: &Host, page: &VcNetworksPage) {
    click(page, "Stop “default”");
    host.accept("_Stop");
    wait_until(|| !network(page, "default").active);
    settle();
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
    ] {
        assert!(shows(&page, text), "{text}: {:#?}", texts(&page));
    }
    // The first one is selected.
    assert_eq!(page.network().unwrap().name, "default");
    assert!(shows(&page, "Forwarding to any physical device"));
    assert!(shows(&page, "web"));

    page.table().select(&network(&page, "lab").uuid);
    settle();
    assert!(shows(&page, "No virtual machine uses this network"));

    // Looking at every view changes nothing.
    let before = page.networks();
    for view in ["ipv4", "ipv6", "dhcp", "xml", "overview"] {
        show_view(&page, view);
    }
    page.read();
    settle();
    assert_eq!(page.networks(), before);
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
    wait_until(|| page.network().is_some_and(|network| network.name == "mine"));
    let new = page.network().unwrap();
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
    page.activate_action("network.delete", Some(&uuid)).unwrap();
    host.accept("_Delete");
    wait_until(|| page.networks().iter().all(|network| network.name != "mine"));
}

#[gtk::test]
fn the_views_change_the_network() {
    let host = Host::new();
    let page = host.networks();
    stop(&host, &page);
    let ranges = || {
        let network = page.network().unwrap().definition;
        let address = network.addresses().next().unwrap();
        let ranges = address.dhcp_ranges();
        let ranges: Vec<_> = ranges.iter().map(|(a, b)| format!("{a}-{b}")).collect();
        (ranges.join(" "), address.lease_time())
    };
    show_view(&page, "ipv4");
    let subnet: adw::EntryRow = row(&page, "Subnet");
    change(&subnet, "192.168.123.0/24");
    assert!(subnet.has_css_class("error"));
    change(&subnet, "10.1.0.0/24");
    wait_until(|| ranges().0 == "10.1.0.2-10.1.0.254");

    show_view(&page, "dhcp");
    let end: adw::EntryRow = row(&page, "End");
    change(&end, "10.1.0.1");
    assert!(end.has_css_class("error"));
    change(&end, "10.1.0.100");
    wait_until(|| ranges().0 == "10.1.0.2-10.1.0.100");
    settle();
    row::<adw::ComboRow>(&page, "Lease time").set_selected(3);
    wait_until(|| ranges().1 == Some(12 * 60 * 60));
    settle();

    let hosts = || {
        let network = page.network().unwrap().definition;
        let address = network.addresses().next().unwrap();
        let hosts = address.dhcp_hosts();
        let hosts: Vec<_> = hosts
            .map(|host| format!("{} {}", host.mac().unwrap(), host.ip().unwrap()))
            .collect();
        hosts.join(" ")
    };
    network_dialogs::add_lease(&page, &page.network().unwrap());
    let dialog = host.dialog();
    // The card of the only VM is already chosen.
    assert!(find(&dialog, &|row: &adw::EntryRow| row.title() == "MAC address").is_none());
    let address: adw::EntryRow = row(&dialog, "IP address");
    assert_eq!(address.text(), "10.1.0.10");
    address.set_text("10.1.0.1");
    assert!(!button(&dialog, "_Add").is_sensitive());
    address.set_text("10.1.0.7");
    host.accept("_Add");
    wait_until(|| hosts() == "52:54:00:11:22:33 10.1.0.7");
    settle();
    click(&page, "Remove the static lease of “web”");
    wait_until(|| hosts().is_empty());
    settle();

    row::<adw::SwitchRow>(&page, "Give out addresses").set_active(false);
    wait_until(|| ranges().0.is_empty());
    show_view(&page, "ipv6");
    row::<adw::SwitchRow>(&page, "Use IPv6").set_active(true);
    wait_until(|| networks::subnets(&page.network().unwrap().definition).len() == 2);
    settle();
    row::<adw::SwitchRow>(&page, "Use IPv6").set_active(false);
    wait_until(|| networks::subnets(&page.network().unwrap().definition).len() == 1);

    show_view(&page, "overview");
    row::<adw::ComboRow>(&page, "Mode").set_selected(1);
    wait_until(|| page.network().unwrap().definition.forward_mode().is_none());
}

#[gtk::test]
fn changed_xml_stays_until_it_is_applied() {
    let host = Host::new();
    let page = host.networks();
    stop(&host, &page);
    show_view(&page, "xml");
    let view = find(&page, &|_: &VcXmlView| true).unwrap();
    assert!(!button(&page, "_Apply").is_sensitive());
    view.type_text(
        &view
            .text()
            .replace("<bridge", "<domain name='lan'/><bridge"),
    );
    settle();
    let typed = view.text();
    assert!(button(&page, "_Apply").is_sensitive());

    // It is still there after a look at another network.
    page.table().select(&network(&page, "lab").uuid);
    settle();
    assert!(view.text().contains("lab") && !button(&page, "_Discard").is_sensitive());
    page.table().select(&network(&page, "default").uuid);
    settle();
    assert_eq!(view.text(), typed);

    view.type_text("<network>");
    settle();
    assert!(!button(&page, "_Apply").is_sensitive());
    view.type_text(&typed);
    settle();
    click(&page, "_Apply");
    wait_until(|| page.network().unwrap().definition.domain() == Some("lan"));
    settle();
    assert!(!button(&page, "_Apply").is_sensitive());
    assert!(!button(&page, "_Discard").is_sensitive());

    view.type_text("nothing");
    settle();
    click(&page, "_Discard");
    assert!(view.text().contains("<domain name"));
}

#[gtk::test]
fn the_networks_page_goes_away() {
    let host = Host::new();
    let page = host.networks();
    for view in ["ipv4", "dhcp", "xml"] {
        show_view(&page, view);
    }
    network_dialogs::add(&page);
    host.dialog().force_close();
    network_dialogs::add_lease(&page, &page.network().unwrap());
    host.dialog().force_close();
    let weak = page.downgrade();
    drop(page);
    host.window.set_content(gtk::Widget::NONE);
    settle();
    wait_until(|| weak.upgrade().is_none());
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
        let menu = find(view, &|menu: &gtk::PopoverMenu| {
            menu.parent().as_ref() == Some(view.upcast_ref())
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
