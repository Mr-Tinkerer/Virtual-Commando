// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The editor on libvirt's test driver, which keeps VMs only in memory.

use std::sync::Arc;

use tracing_subscriber::prelude::*;
use virtual_commando_core::{ProviderRegistry, Time, Uri};
use virtual_commando_xml::{
    Controller, Disk, DiskBus, Element, Firmware, HostDevice, Interface, NicModel, NicSource,
    UsbDevice, UserBackend, WatchdogAction,
};

use super::add::Kind;
use super::form::Key;
use super::*;
use crate::library::{ConnectionState, Library, Node, items};
use crate::logging;
use crate::ui_tests::{set_up, settle, texts, wait_until};
use crate::widgets::VcXmlView;

const VM: &str = r"<domain type='test'>
  <name>web</name>
  <uuid>6695eb01-f6a4-8304-79aa-97f2502e193f</uuid>
  <description>Two
lines &amp; more</description>
  <memory unit='KiB'>2097152</memory>
  <currentMemory unit='KiB'>1048576</currentMemory>
  <vcpu placement='static' current='2'>4</vcpu>
  <os>
    <type arch='x86_64' machine='q35'>hvm</type>
    <boot dev='hd'/>
    <bootmenu enable='yes'/>
  </os>
  <cpu mode='custom' match='exact'><model fallback='allow'>Nehalem</model></cpu>
  <on_poweroff>destroy</on_poweroff>
  <devices>
    <disk type='file' device='disk'>
      <driver name='qemu' type='qcow2' cache='writeback' discard='unmap'/>
      <source file='/images/web.qcow2'/>
      <target dev='vda' bus='virtio'/>
      <serial>abc</serial>
    </disk>
    <disk type='file' device='cdrom'>
      <driver name='qemu' type='raw'/>
      <source file='/images/debian.iso'/>
      <target dev='sda' bus='sata'/>
      <readonly/>
    </disk>
    <disk type='network' device='disk'>
      <driver name='qemu' type='raw'/>
      <source protocol='nbd' name='x'><host name='example.org' port='10809'/></source>
      <target dev='sdb' bus='usb' removable='on'/>
    </disk>
    <controller type='usb' index='0' model='qemu-xhci' ports='15'/>
    <filesystem type='mount' accessmode='mapped'>
      <source dir='/srv/share'/>
      <target dir='share'/>
    </filesystem>
    <interface type='network'>
      <mac address='52:54:00:11:22:33'/>
      <source network='default'/>
      <model type='e1000e'/>
      <link state='down'/>
    </interface>
    <interface type='bridge'>
      <mac address='52:54:00:11:22:34'/>
      <source bridge='br7'/>
      <model type='ne2k_pci'/>
    </interface>
    <channel type='unix'>
      <target type='virtio' name='org.qemu.guest_agent.0'/>
    </channel>
    <input type='tablet' bus='usb'/>
    <tpm model='tpm-tis'><backend type='passthrough'><device path='/dev/tpm3'/></backend></tpm>
    <graphics type='vnc' port='-1' autoport='yes' listen='127.0.0.1'>
      <listen type='address' address='127.0.0.1'/>
    </graphics>
    <sound model='ich9'/>
    <video><model type='qxl' ram='65536' vram='65536' vgamem='16384' heads='2' primary='yes'/></video>
    <hostdev mode='subsystem' type='usb' managed='yes'>
      <source><vendor id='0x046d'/><product id='0xc52b'/></source>
    </hostdev>
    <watchdog model='itco' action='reset'/>
    <memballoon model='virtio'/>
    <rng model='virtio'>
      <rate bytes='1024' period='2000'/>
      <backend model='egd' type='tcp'><source mode='connect' host='10.0.0.1' service='708'/></backend>
    </rng>
  </devices>
</domain>";

struct Setup {
    _library: Library,
    window: gtk::Window,
    editor: VcHardwareEditor,
}

impl Setup {
    fn new(page: Option<&str>) -> Self {
        set_up();
        // Every process has its own.
        let name = format!("virtual-commando-{}.xml", std::process::id());
        let file = std::env::temp_dir().join(name);
        let network = "<network><name>default</name><uuid>6695eb01-f6a4-8304-79aa-97f2502e1930</uuid>\
                       <forward/><bridge name='virbr0'/><ip address='192.168.122.1' netmask='255.255.255.0'/></network>";
        let isolated = "<network><name>lab</name><uuid>6695eb01-f6a4-8304-79aa-97f2502e1931</uuid>\
                        <bridge name='virbr1'/><ip address='192.168.123.1' netmask='255.255.255.0'/></network>";
        let pool = "<pool type='dir'><name>images</name><uuid>6695eb01-f6a4-8304-79aa-97f2502e1932</uuid>\
                    <target><path>/images</path></target></pool>";
        let node = format!("<node>{VM}{network}{isolated}{pool}</node>");
        std::fs::write(&file, node).unwrap();

        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(virtual_commando_libvirt::LibvirtProvider));
        let library = Library::new(registry);
        let uri = format!("test://{}", file.display());
        let connection = library.add(Uri::parse(&uri).unwrap());
        connection.open();
        wait_until(|| connection.state() == ConnectionState::Connected);
        std::fs::remove_file(&file).unwrap();
        let vms = items::<VcVm>(connection.vms());
        let window = gtk::Window::builder()
            .default_width(1100)
            .default_height(800)
            .child(&adw::Bin::new())
            .build();
        window.present();
        let editor = open(&window.child().unwrap(), &vms[0], page);
        wait_until(|| editor.imp().current_form.borrow().is_some());
        settle();
        Self {
            _library: library,
            window,
            editor,
        }
    }

    fn definition(&self) -> DomainDef {
        self.editor.read(|edit| edit.definition.clone()).unwrap()
    }

    fn pages(&self) -> Vec<Page> {
        let items = self.editor.imp().items.borrow();
        items.iter().map(|(page, _)| page.clone()).collect()
    }

    fn show(&self, page: Page) {
        self.editor.show_page(page);
        settle();
    }

    /// The row with this title on the current page.
    fn row<T: IsA<gtk::Widget> + IsA<adw::PreferencesRow>>(&self, title: &str) -> T {
        self.find_row(title).unwrap_or_else(|| {
            let form = self.editor.imp().form.child().expect("a form");
            panic!("no row {title}: {:#?}", texts(&form))
        })
    }

    /// It can be inside of a closed Advanced row.
    fn find_row<T: IsA<gtk::Widget> + IsA<adw::PreferencesRow>>(&self, title: &str) -> Option<T> {
        fn find<T: IsA<gtk::Widget> + IsA<adw::PreferencesRow>>(
            widget: &gtk::Widget,
            title: &str,
        ) -> Option<T> {
            if let Some(row) = widget.downcast_ref::<T>()
                && row.title() == title
                && row.is_visible()
            {
                return Some(row.clone());
            }
            let mut child = widget.first_child();
            while let Some(widget) = child {
                if let Some(found) = find(&widget, title) {
                    return Some(found);
                }
                child = widget.next_sibling();
            }
            None
        }
        let form = self.editor.imp().form.child().expect("a form");
        find(&form, title)
    }

    fn device(&self, tag: &str) -> Element {
        let definition = self.definition();
        definition.device(&DeviceRef::new(tag, 0)).unwrap().clone()
    }

    fn banner(&self) -> Option<String> {
        let imp = self.editor.imp();
        let is_shown = imp.waiting.reveals_child();
        is_shown.then(|| imp.waiting_text.label().into())
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        // Libadwaita crashes when a dialog without its window closes again.
        if self.editor.root().is_some() {
            self.editor.force_close();
        }
        self.window.destroy();
    }
}

#[gtk::test]
fn looking_at_every_page_changes_nothing() {
    let setup = Setup::new(Some("disk 1"));
    assert_eq!(setup.editor.page(), Page::Device(DeviceRef::new("disk", 1)));
    let before = setup.definition().xml();
    let pages = setup.pages();
    assert!(pages.len() > 15, "{pages:#?}");
    for page in pages {
        setup.show(page.clone());
        assert_eq!(setup.editor.page(), page);
        assert!(!setup.editor.has_changes(), "{page:?}");
        setup.editor.show_xml_mode();
        settle();
        assert!(!setup.editor.has_changes(), "{page:?} as XML");
        setup.editor.imp().mode.set_active_name(Some("settings"));
        settle();
    }
    assert_eq!(setup.definition().xml(), before);
    assert_eq!(setup.banner(), None);
}

#[gtk::test]
fn forms_and_xml_stay_in_sync() {
    let setup = Setup::new(Some("interface 0"));
    let imp = setup.editor.imp();
    setup
        .row::<adw::SwitchRow>("Cable connected")
        .set_active(true);
    assert!(Interface(&setup.device("interface")).link_up());
    assert!(imp.apply_button.is_sensitive());

    setup.editor.show_xml_mode();
    settle();
    let view: VcXmlView = imp.xml_view.get();
    assert!(!view.text().contains("<link"), "{}", view.text());
    let edit = |from: &str, to: &str| {
        let text = view.text();
        assert!(text.contains(from), "{text}");
        view.type_text(&text.replace(from, to));
        settle();
    };
    edit("e1000e", "rtl8139");
    assert_eq!(setup.device("interface").get("model@type"), Some("rtl8139"));

    // Half of a tag.
    edit("</interface>", "</inter");
    assert!(!imp.apply_button.is_sensitive() && imp.revert_button.is_sensitive());
    assert!(!imp.mode.is_sensitive());
    edit("</inter", "</interface>");
    assert!(imp.apply_button.is_sensitive());

    imp.mode.set_active_name(Some("settings"));
    settle();
    let model: adw::ComboRow = setup.row("Model");
    let selected = model.selected_item().and_downcast::<gtk::StringObject>();
    assert_eq!(selected.unwrap().string(), "rtl8139");

    // A wrong text blocks Apply, and changes nothing.
    let mac: adw::EntryRow = setup.row("MAC address");
    mac.set_text("52:54");
    assert!(!imp.apply_button.is_sensitive());
    assert_eq!(
        setup.device("interface").get("mac@address"),
        Some("52:54:00:11:22:33")
    );
    mac.set_text("52:54:00:aa:bb:cc");
    assert!(imp.apply_button.is_sensitive());

    setup.editor.revert();
    wait_until(|| !setup.editor.has_changes());
    settle();
    assert_eq!(
        setup.row::<adw::EntryRow>("MAC address").text(),
        "52:54:00:11:22:33"
    );
}

/// Puts the characters in one by one, where the cursor is.
fn type_into(row: &adw::EntryRow, text: &str) {
    row.set_text("");
    for c in text.chars() {
        let mut position = row.position();
        row.insert_text(&c.to_string(), &mut position);
        row.set_position(position);
        settle();
    }
}

#[gtk::test]
fn spaces_can_be_typed() {
    let setup = Setup::new(None);
    let description: adw::EntryRow = setup.row("Description");
    type_into(&description, " one two  three ");
    assert_eq!(description.text(), " one two  three ");
    assert_eq!(setup.definition().description(), Some("one two  three"));

    // A change from elsewhere is still shown, also back to the same text.
    let set = |text: &str| {
        let text = text.to_owned();
        setup
            .editor
            .change(|edit| edit.definition.set_description(Some(&text)));
    };
    set("four");
    assert_eq!(description.text(), "four");
    set("one two  three");
    assert_eq!(description.text(), "one two  three");

    // All rows for a text work like that, with any page.
    let device = |tag: &str| {
        let pages = setup.pages();
        let is_it = |page: &Page| matches!(page, Page::Device(device) if device.tag == tag);
        pages.into_iter().find(is_it).expect("a page")
    };
    for (tag, title, text) in [
        ("disk", "Serial number", "my disk 1"),
        ("rng", "Computer", "my host"),
        ("filesystem", "Folder on the host", "/srv/my own files"),
        ("filesystem", "Name in the guest", "my own files"),
    ] {
        setup.show(device(tag));
        let row: adw::EntryRow = setup.row(title);
        type_into(&row, text);
        assert_eq!(row.text(), text, "{title}");
    }
    let serial = Disk(&setup.device("disk")).serial().map(str::to_owned);
    assert_eq!(serial.as_deref(), Some("my disk 1"));
}

#[gtk::test]
fn what_waits_can_be_undone() {
    let setup = Setup::new(Some("disk 0"));
    let bus: adw::ComboRow = setup.row("Bus");
    let sata = (0..bus.model().unwrap().n_items())
        .find(|&position| {
            let item = bus.model().unwrap().item(position);
            item.and_downcast::<gtk::StringObject>().unwrap().string() == "SATA"
        })
        .expect("SATA");
    bus.set_selected(sata);
    settle();
    assert_eq!(
        Disk(&setup.device("disk")).bus(),
        Some(DiskBus::Sata),
        "the bus"
    );
    let banner = setup.banner().expect("a banner");
    assert!(banner.contains("Hard Disk › Bus"), "{banner}");
    let groups = setup.editor.imp().groups.borrow().clone();
    let line = &groups[0].lines[0];
    assert_eq!((line.old.as_str(), line.new.as_str()), ("VirtIO", "SATA"));

    setup.editor.show_page(Page::Cpu);
    setup.row::<adw::SpinRow>("Maximum").set_value(8.0);
    settle();
    let banner = setup.banner().expect("a banner");
    assert!(banner.contains("2 changes"), "{banner}");
    let groups = setup.editor.imp().groups.borrow().clone();
    let cpu = groups.iter().find(|group| group.page == Some(Page::Cpu));
    let line = &cpu.unwrap().lines[0];
    assert_eq!(
        (line.old.as_str(), line.new.as_str()),
        ("2, up to 4", "2, up to 8")
    );

    setup.editor.undo(&line.undo);
    settle();
    assert_eq!(setup.definition().max_vcpus(), 4);
    setup.editor.undo_all();
    settle();
    assert_eq!(setup.banner(), None);
    assert!(
        !setup.editor.has_changes(),
        "{:#?}",
        setup.editor.imp().unsaved.borrow()
    );
}

#[gtk::test]
fn every_kind_of_device_can_be_added() {
    let setup = Setup::new(None);
    let context = glib::MainContext::default();
    for kind in [
        Kind::HardDisk,
        Kind::CdDrive,
        Kind::NetworkCard,
        Kind::UsbDevice,
        Kind::SharedFolder,
        Kind::RandomNumbers,
        Kind::SpiceAgent,
        Kind::InputDevice,
        Kind::SerialPort,
        Kind::TextConsole,
        Kind::HardDisk,
    ] {
        let before = setup.definition().devices().count();
        add::add(&setup.editor, kind);
        settle();
        if kind == Kind::HardDisk {
            let Page::Device(place) = setup.editor.page() else {
                panic!("not its page");
            };
            context.block_on(storage::create_image(&setup.editor, &place));
            settle();
        }
        // A disk can bring its controller.
        assert!(setup.definition().devices().count() > before, "{kind:?}");
        assert!(matches!(setup.editor.page(), Page::Device(_)), "{kind:?}");
    }
    let volumes: Vec<_> = setup
        .editor
        .read(|edit| edit.new_volumes().map(|new| new.path.clone()).collect())
        .unwrap();
    assert_eq!(volumes, ["/images/web-2.qcow2", "/images/web-3.qcow2"]);
    let serial: adw::EntryRow = setup.row("Serial number");
    assert_eq!(serial.text().len(), 16);
    setup
        .row::<adw::EntryRow>("New image")
        .set_text("data.qcow2");
    setup.row::<adw::SpinRow>("Size (GiB)").set_value(7.0);
    settle();
    let last = setup.editor.read(|edit| edit.new_volumes().last().cloned());
    let last = last.flatten().unwrap();
    assert_eq!(last.path, "/images/data.qcow2");
    assert_eq!(last.definition.capacity(), Some(7 << 30));

    let place = match setup.editor.page() {
        Page::Device(place) => place,
        page => panic!("{page:?}"),
    };
    setup.editor.remove(&place);
    settle();
    let left = setup.editor.read(|edit| edit.new_volumes().count());
    assert_eq!(left, Some(1));
}

#[gtk::test]
fn a_new_disk_starts_without_an_image() {
    let setup = Setup::new(None);
    let context = glib::MainContext::default();
    let is_shown = |title: &str| setup.find_row::<adw::PreferencesRow>(title).is_some();
    add::add(&setup.editor, Kind::HardDisk);
    settle();
    let page = setup.editor.page();
    let Page::Device(place) = page.clone() else {
        panic!("{page:?}");
    };
    let source = || Disk(setup.definition().device(&place).unwrap()).source();
    let row: adw::ActionRow = setup.row("Image");
    assert_eq!(row.subtitle().as_deref(), Some("No image yet"));
    for title in ["New image", "Size (GiB)", "Bus", "Advanced"] {
        assert!(!is_shown(title), "{title}");
    }

    // Apply leads back to it, and changes nothing.
    let stored = setup.pages().len();
    setup.show(Page::Overview);
    assert!(!context.block_on(setup.editor.apply()));
    settle();
    answer(&open_dialog().expect("an error"), "close");
    assert_eq!(setup.editor.page(), page);
    assert_eq!(setup.pages().len(), stored);
    assert!(setup.editor.has_changes());

    // Creating an image shows its settings.
    let chosen = Rc::new(Cell::new(false));
    let list = images::choose(&setup.editor, false, None, {
        let chosen = Rc::clone(&chosen);
        move |_, choice| chosen.set(matches!(choice, images::Choice::New))
    });
    wait_until(|| list.is_loaded());
    assert!(list.create_row().is_sensitive());
    ActionRowExt::activate(list.create_row());
    assert!(chosen.get());
    context.block_on(storage::create_image(&setup.editor, &place));
    settle();
    let new = Some(DiskSource::File("/images/web-2.qcow2".into()));
    assert_eq!(source(), new);
    for title in ["New image", "Size (GiB)", "Format", "Bus", "Advanced"] {
        assert!(is_shown(title), "{title}");
    }
    // Another click keeps what the user entered.
    setup.row::<adw::SpinRow>("Size (GiB)").set_value(7.0);
    context.block_on(storage::create_image(&setup.editor, &place));
    settle();
    assert_eq!(setup.row::<adw::SpinRow>("Size (GiB)").value(), 7.0);
    assert_eq!(source(), new);

    // It does not look as if the file was there already.
    let row: adw::ActionRow = setup.row("Image");
    assert_eq!(
        row.subtitle().as_deref(),
        Some("Apply creates /images/web-2.qcow2")
    );

    // Another image instead leaves nothing to create.
    let before = setup.editor.read(Clone::clone).unwrap();
    setup.editor.change(|edit| {
        let disk = edit.definition.device_mut(&place).unwrap();
        Disk(disk).set_source(Some(&DiskSource::File("/images/old.qcow2".into())));
    });
    let count = setup.editor.read(|edit| edit.new_volumes().count());
    assert_eq!(count, Some(0));
    setup.editor.change(|edit| *edit = before);

    // Once it exists, it is like any other image.
    assert!(context.block_on(setup.editor.apply()));
    settle();
    // libvirt sorts the disks, and the page follows.
    let Page::Device(place) = setup.editor.page() else {
        panic!("the page is gone");
    };
    let definition = setup.definition();
    assert_eq!(Disk(definition.device(&place).unwrap()).source(), new);
    assert!(!is_shown("New image") && !is_shown("Size (GiB)"));
    assert!(is_shown("Bus") && is_shown("Image"));
}

#[gtk::test]
fn applied_changes_reach_the_vm() {
    let setup = Setup::new(None);
    setup
        .editor
        .change(|edit| edit.definition.set_title(Some("Web & more")));
    let context = glib::MainContext::default();
    assert!(context.block_on(setup.editor.apply()));
    settle();
    assert!(!setup.editor.has_changes());
    wait_until(|| setup.editor.vm().display_name() == "Web & more");
    assert_eq!(setup.definition().title(), Some("Web & more"));
}

#[gtk::test]
fn changes_that_are_not_applied_survive_a_renaming() {
    let setup = Setup::new(None);
    let editor = &setup.editor;
    let imp = editor.imp();
    let context = glib::MainContext::default();
    let rename = |title: &str| {
        let vm = editor.vm();
        let provider = vm.connection().unwrap().provider().unwrap();
        context
            .block_on(provider.rename(&vm.id(), title, None))
            .unwrap();
        wait_until(|| vm.display_name() == title);
        settle();
    };
    let shown = || {
        let row: adw::ActionRow = setup.find_row("Display Name (title)").unwrap();
        row.subtitle().unwrap_or_default()
    };
    editor.change(|edit| edit.definition.set_description(Some("Mine")));
    rename("Sigma");
    assert_eq!(shown(), "Sigma");
    assert_eq!(imp.unsaved.borrow().len(), 1);

    // Also in the XML, and after a text that cannot be read.
    editor.show_xml_mode();
    settle();
    let view: VcXmlView = imp.xml_view.get();
    rename("Tau");
    let text = view.text();
    assert!(text.contains("<title>Tau</title>"), "{text}");
    view.type_text("<title>");
    settle();
    rename("Upsilon");
    assert_eq!(view.text(), "<title>");
    view.type_text(&text);
    settle();
    let text = view.text();
    assert!(text.contains("<title>Upsilon</title>"), "{text}");
    assert_eq!(imp.unsaved.borrow().len(), 1);

    assert!(context.block_on(editor.apply()));
    settle();
    assert_eq!(setup.definition().title(), Some("Upsilon"));
    assert_eq!(setup.definition().description(), Some("Mine"));
}

#[gtk::test]
fn a_disk_that_cannot_grow_stops_the_restart() {
    let setup = Setup::new(None);
    let view = VcMainView::new(Rc::new(Library::new(ProviderRegistry::new())));
    setup.editor.imp().opened_from.set(Some(view.upcast_ref()));
    // No storage pool has its image.
    setup.editor.change(|edit| {
        edit.definition.set_title(Some("Web & more"));
        edit.grow_disk("vda", 1 << 50);
    });
    let context = glib::MainContext::default();
    context.block_on(setup.editor.apply_and_restart());
    settle();
    assert_eq!(setup.editor.vm().busy(), None);
    answer(&open_dialog().expect("an error"), "close");
    assert_eq!(setup.definition().title(), Some("Web & more"));
    // The rest was applied.
    assert!(!setup.editor.has_changes());
}

#[gtk::test]
fn a_restart_goes_to_the_tab_of_the_vm() {
    let setup = Setup::new(None);
    let view = VcMainView::new(Rc::new(Library::new(ProviderRegistry::new())));
    setup.editor.imp().opened_from.set(Some(view.upcast_ref()));
    let vm = setup.editor.vm().clone();
    view.open(Node::Vm(vm.clone()), true);
    view.open(Node::Home, true);
    let context = glib::MainContext::default();
    context.block_on(setup.editor.apply_and_restart());
    assert_eq!(view.current_tab().unwrap().vm(), Some(vm.clone()));
    // This driver has no console to show, so another test looks at that.
    wait_until(|| vm.busy().is_none());
}

#[gtk::test]
fn nothing_waits_for_the_shutdown_of_a_temporary_vm() {
    let setup = Setup::new(None);
    let view = VcMainView::new(Rc::new(Library::new(ProviderRegistry::new())));
    setup.editor.imp().opened_from.set(Some(view.upcast_ref()));
    let card = DeviceRef::new("interface", 0);
    for is_temporary in [false, true] {
        let mut state = setup.editor.imp().state.borrow_mut();
        state.as_mut().unwrap().persistent = !is_temporary;
        drop(state);
        setup.editor.update_buttons();
        let button = &setup.editor.imp().restart_button;
        assert_eq!(button.get_visible(), !is_temporary);
        let editor = setup.editor.clone();
        let device = card.clone();
        setup
            .editor
            .spawn(|_| async move { editor.ask_to_remove(device).await });
        wait_until(|| open_dialog().is_some());
        let dialog = open_dialog().unwrap();
        assert_eq!(dialog.has_response("later"), !is_temporary);
        answer(&dialog, "cancel");
        wait_until(|| open_dialog().is_none());
    }
}

#[gtk::test]
fn it_fits_into_a_narrow_window() {
    let setup = Setup::new(Some("disk 0"));
    let imp = setup.editor.imp();
    assert!(imp.revert_button.is_mapped());
    // Without the main window, the dialog has a window of its own.
    let window = setup.editor.root().and_downcast::<gtk::Window>().unwrap();
    window.set_default_size(360, 600);
    wait_until(|| imp.split_view.is_collapsed() && !imp.revert_button.is_mapped());
    // It shows while the VM runs, but needs the main window.
    imp.restart_button.set_visible(true);
    settle();
    let content = imp.content_page.get();
    let (needed, ..) = content.measure(gtk::Orientation::Horizontal, -1);
    assert!(needed <= 360, "it needs {needed}");
}

#[gtk::test]
fn the_xml_view_shows_a_section_or_everything() {
    let setup = Setup::new(Some("cpu"));
    let imp = setup.editor.imp();
    let view: VcXmlView = imp.xml_view.get();
    let scope = view.imp().scope.get();
    setup.editor.show_xml_mode();
    settle();
    assert!(view.text().starts_with("<vcpu"), "{}", view.text());
    let memory = setup.definition().memory();

    // Something from elsewhere, or half of a tag.
    for wrong in ["<memory>1</memory>", "<vcpu>3"] {
        view.type_text(wrong);
        settle();
        assert!(!imp.apply_button.is_sensitive() && !scope.is_sensitive());
    }
    view.type_text("<vcpu>3</vcpu>");
    settle();
    assert_eq!(setup.definition().vcpus(), 3);
    assert_eq!(setup.definition().memory(), memory);
    assert!(imp.apply_button.is_sensitive() && scope.is_sensitive());

    scope.set_active_name(Some("all"));
    settle();
    let text = view.text();
    assert!(text.starts_with("<domain") && text.contains("<vcpu>3</vcpu>"));
    view.type_text(&text.replace("<vcpu>3<", "<vcpu>2<"));
    settle();
    assert_eq!(setup.definition().vcpus(), 2);
    // The choice stays on every page.
    setup.show(Page::Device(DeviceRef::new("interface", 0)));
    assert!(view.text().starts_with("<domain"));
    scope.set_active_name(Some("section"));
    settle();
    assert!(view.text().starts_with("<interface"), "{}", view.text());
}

#[gtk::test]
fn added_vcpus_come_with_a_hint() {
    let setup = Setup::new(Some("cpu"));
    let hint = || {
        let title = "The guest may leave added vCPUs switched off";
        setup.find_row::<adw::ActionRow>(title).is_some()
    };
    let count: adw::SpinRow = setup.row("vCPUs");
    let help = count.subtitle();
    assert!(setup.editor.is_running() && !hint());
    count.set_value(3.0);
    assert!(hint());
    assert_eq!(count.subtitle(), help);
    count.set_value(1.0);
    assert!(!hint());

    // These wait until the VM is off, and then it starts with them.
    setup.row::<adw::SpinRow>("Maximum").set_value(8.0);
    count.set_value(6.0);
    assert!(!hint());
    setup.editor.undo_all();
    assert!(!hint());

    // The test driver does not say which ones were added, as QEMU does.
    let set_live = |xml: Option<&str>| {
        let mut state = setup.editor.imp().state.borrow_mut();
        state.as_mut().unwrap().live = xml.map(|xml| DomainDef::parse(xml).unwrap());
    };
    set_live(Some(&VM.replace(
        "<os>",
        "<vcpus><vcpu id='0' enabled='yes' hotpluggable='no'/>\
         <vcpu id='1' enabled='yes' hotpluggable='yes'/></vcpus><os>",
    )));
    setup.editor.edited();
    assert!(hint());
    // Off.
    set_live(None);
    setup.row::<adw::SpinRow>("vCPUs").set_value(4.0);
    assert!(!hint());
}

#[gtk::test]
fn the_topology_sets_the_maximum() {
    let setup = Setup::new(Some("cpu"));
    let number = |title| setup.row::<adw::SpinRow>(title);
    let switch: adw::SwitchRow = setup.row("Set the topology");
    let (count, max) = (number("vCPUs"), number("Maximum"));
    assert!(max.is_sensitive());
    setup.editor.change(|edit| edit.definition.set_vcpus(2, 2));
    switch.set_active(true);
    let (cores, threads) = (number("Cores per socket"), number("Threads per core"));
    assert!(cores.is_visible() && !max.is_sensitive());
    assert_eq!((cores.value(), max.value()), (2.0, 2.0));
    cores.set_value(4.0);
    threads.set_value(2.0);
    assert_eq!((count.value(), max.value()), (8.0, 8.0));

    // The topology only decides about the maximum.
    count.set_value(9.0);
    assert_eq!((count.value(), max.value()), (8.0, 8.0));
    count.set_value(3.0);
    assert_eq!((count.value(), max.value()), (3.0, 8.0));
    // More than the host allows.
    cores.set_value(cores.adjustment().upper());
    assert!(max.value() <= max.adjustment().upper());

    switch.set_active(false);
    settle();
    assert!(!cores.is_visible() && max.is_sensitive());
    assert_eq!(setup.definition().topology(), None);
}

#[gtk::test]
fn numa_cells_follow_the_vcpus() {
    let setup = Setup::new(Some("cpu"));
    let hint = || {
        let title = "The vCPUs are divided between NUMA cells";
        setup.find_row::<adw::ActionRow>(title).is_some()
    };
    assert!(!hint());
    // As if the VM had them from the start.
    let vm = VM.replace(
        "</model></cpu>",
        "</model><numa><cell id='0' cpus='0-1' memory='1' unit='GiB'/>\
         <cell id='1' cpus='2-3' memory='1' unit='GiB'/></numa></cpu>",
    );
    let vm = DomainDef::parse(&vm).unwrap();
    {
        let mut state = setup.editor.imp().state.borrow_mut();
        state.as_mut().unwrap().running = Some(vm.clone());
    }
    let cells = |domain: &DomainDef| -> Vec<_> {
        let cells = domain.numa_cells();
        cells
            .map(|cell| cell.attribute("cpus").map(str::to_owned))
            .collect()
    };
    let before = cells(&vm);
    setup.editor.change(|edit| edit.definition = vm.clone());
    settle();
    assert!(hint());
    setup.row::<adw::SpinRow>("Maximum").set_value(2.0);
    settle();
    let definition = setup.definition();
    assert_eq!(cells(&definition), [Some("0-1".to_owned()), None]);

    // One line for all of it, which also undoes all of it.
    let changes = virtual_commando_xml::diff(&vm, &definition);
    let groups = changes::groups(&vm, &definition, &changes);
    let lines: Vec<_> = groups.iter().flat_map(|group| &group.lines).collect();
    let [line] = &lines[..] else {
        panic!("{lines:#?}");
    };
    setup.editor.undo(&line.undo);
    settle();
    assert_eq!(setup.definition().max_vcpus(), 4);
    assert_eq!(cells(&setup.definition()), before);
}

#[gtk::test]
fn sliders_and_numbers_show_the_same() {
    let setup = Setup::new(Some("memory"));
    let row: adw::SpinRow = setup.row("Memory (MiB)");
    let help = row.subtitle();
    let slider = row.next_sibling().and_downcast::<adw::PreferencesRow>();
    let slider = slider.and_then(|slider| slider.child());
    let slider = slider.and_downcast::<gtk::Scale>().expect("a slider");
    assert_eq!(slider.value(), row.value());
    slider.set_value(1000.0);
    settle();
    assert_eq!((slider.value(), row.value()), (1024.0, 1024.0));
    assert_eq!(setup.definition().memory(), Some(1 << 30));
    row.set_value(700.0);
    settle();
    assert_eq!(slider.value(), 700.0);
    // The dot says that it changed, and the help stays.
    assert_eq!(row.subtitle(), help);
}

#[gtk::test]
fn the_memory_is_never_less_than_its_modules() {
    let setup = Setup::new(Some("memory"));
    let module = "<memory model='dimm'><target><size unit='MiB'>512</size></target></memory>";
    setup.editor.change(|edit| {
        edit.definition.add_device(Element::parse(module).unwrap());
    });
    settle();
    let max: adw::SpinRow = setup.row("Maximum (MiB)");
    max.set_value(64.0);
    settle();
    assert_eq!(max.value(), 576.0);
    assert_eq!(setup.definition().max_memory(), Some(576 << 20));
    assert_eq!(setup.definition().memory(), Some(64 << 20));
}

#[gtk::test]
fn another_image_format_needs_a_yes() {
    let setup = Setup::new(None);
    setup.show(Page::Device(DeviceRef::new("disk", 0)));
    let format = || setup.definition().disks().next().unwrap().format();
    let row: adw::ComboRow = setup.row("Image format");
    let before = format();
    let old = row.selected();
    row.set_selected(old + 1);
    wait_until(|| open_dialog().is_some());
    assert_eq!((format(), row.selected()), (before.clone(), old));
    answer(&open_dialog().unwrap(), "change");
    assert_ne!(format(), before);
    // Back to what is right.
    row.set_selected(old);
    assert_eq!(format(), before);
    assert!(open_dialog().is_none());
}

#[gtk::test]
fn the_advanced_row_stays_open() {
    let setup = Setup::new(None);
    setup.show(Page::Device(DeviceRef::new("disk", 0)));
    let advanced = || setup.row::<adw::ExpanderRow>("Advanced");
    assert!(!advanced().is_expanded());
    advanced().set_expanded(true);
    // The list does this when a closed dialog gives it the focus.
    let list = &setup.editor.imp().list;
    list.emit_by_name::<()>("row-selected", &[&list.selected_row()]);
    settle();
    assert!(advanced().is_expanded());
    setup.editor.rebuild();
    settle();
    assert!(advanced().is_expanded());
    setup.show(Page::Device(DeviceRef::new("disk", 2)));
    assert!(!advanced().is_expanded());
}

#[gtk::test]
fn the_image_list_marks_the_current_one_and_stays_up_to_date() {
    let setup = Setup::new(None);
    let source = Disk(&setup.device("disk")).source();
    let list = images::choose(&setup.editor, false, source, |_, _| {});
    wait_until(|| list.is_loaded());
    assert_eq!(list.names(), [""; 0]);
    list.show_files(&["web.qcow2"]);
    assert_eq!(list.names(), ["web.qcow2 *"]);
    // ISO files are for drives.
    list.show_files(&["a.qcow2", "debian.iso", "web.qcow2"]);
    assert_eq!(list.names(), ["a.qcow2", "web.qcow2 *"]);
    list.show_files(&["a.qcow2"]);
    assert_eq!(list.names(), ["a.qcow2"]);
}

#[gtk::test]
fn a_chosen_image_gets_its_real_format() {
    let setup = Setup::new(None);
    let folder = std::env::temp_dir().join(format!("vc-images-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let pick = |name: &str, start: &[u8]| {
        let mut content = start.to_vec();
        content.resize(4096, 0);
        let path = folder.join(name);
        std::fs::write(&path, content).unwrap();
        let picked = Rc::new(RefCell::new(None));
        let list = images::choose(&setup.editor, false, None, {
            let picked = Rc::clone(&picked);
            move |_, choice| {
                let images::Choice::Existing(image) = choice else {
                    panic!("a new image");
                };
                picked.replace(Some(image.format.to_string()));
            }
        });
        let source = DiskSource::File(path.to_str().unwrap().into());
        glib::spawn_future_local(async move { list.check_and_pick(source, None).await });
        wait_until(|| picked.borrow().is_some() || open_dialog().is_some());
        picked
    };
    assert_eq!(pick("a.vhd", b"conectix").borrow().as_deref(), Some("vpc"));
    assert_eq!(pick("a.img", b"").borrow().as_deref(), Some("raw"));
    for (response, format) in [
        ("other", Some("qcow2")),
        ("named", Some("raw")),
        ("cancel", None),
    ] {
        let picked = pick("b.img", b"QFI\xfb\0\0\0\x03");
        assert_eq!(*picked.borrow(), None);
        answer(&open_dialog().expect("a question"), response);
        assert_eq!(picked.borrow().as_deref(), format);
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[gtk::test]
fn the_usb_controller_has_a_model_and_ports() {
    let setup = Setup::new(None);
    let place = |setup: &Setup| {
        let pages = setup.pages();
        let mut pages = pages.into_iter().filter(|page| {
            matches!(page, Page::Device(device) if device.tag == "controller"
                && Controller(setup.definition().device(device).unwrap()).is_usb())
        });
        let page = pages.next().expect("a USB controller");
        assert_eq!(pages.next(), None);
        page
    };
    setup.show(place(&setup));
    let ports: adw::SpinRow = setup.row("Ports");
    ports.set_value(8.0);
    let usb = |setup: &Setup| -> Vec<_> {
        let definition = setup.definition();
        let usb = definition.controllers().filter(Controller::is_usb);
        usb.map(|c| (c.model().map(str::to_owned), c.ports()))
            .collect()
    };
    assert_eq!(usb(&setup), [(Some("qemu-xhci".into()), Some(8))]);
    setup.row::<adw::ComboRow>("Model").set_selected(1);
    settle();
    // It has three parts for older devices, which have no pages.
    assert_eq!(usb(&setup).len(), 4);
    assert!(!ports.is_visible());
    assert_eq!(setup.editor.page(), place(&setup));

    // The value of its other row is only there to read.
    let index: adw::ActionRow = setup.row("Index");
    assert!(index.has_css_class("read-only"));
    setup.row::<adw::ComboRow>("Model").set_selected(2);
    settle();
    assert_eq!(usb(&setup), [(None, None)]);
}

#[gtk::test]
fn a_network_card_offers_every_connection() {
    let setup = Setup::new(Some("interface 0"));
    let row: adw::ComboRow = setup.row("Connection");
    assert_eq!(row.model().unwrap().n_items(), 5);
    let network: adw::ComboRow = setup.row("Network");
    let selected = network.selected_item().and_downcast::<gtk::StringObject>();
    assert_eq!(selected.unwrap().string(), "NAT: default");
    let address: adw::ActionRow = setup.row("IP address · from the guest agent");
    assert!(address.has_css_class("read-only"));
    assert!(address.subtitle().unwrap().starts_with("192.168."));
}

#[gtk::test]
fn a_display_has_its_server_settings() {
    let setup = Setup::new(Some("graphics 0"));
    let choose = |title: &str, position: u32| {
        setup.row::<adw::ComboRow>(title).set_selected(position);
        settle();
    };
    let is_visible =
        |title: &str| texts(&setup.editor.imp().form.child().unwrap()).contains(&title.to_owned());
    assert_eq!(setup.row::<adw::ComboRow>("Address").selected(), 1);
    assert!(!is_visible("OpenGL") && !is_visible("Port"));

    let password = setup.row::<adw::EntryRow>("Password (empty for none)");
    password.set_text("longer than eight");
    assert!(password.has_css_class("error"));
    password.set_text("secret");
    choose("Address", 2);
    setup
        .row::<adw::SwitchRow>("Automatic port")
        .set_active(false);
    settle();
    setup.row::<adw::SpinRow>("Port").set_value(5907.0);
    choose("Display type", 0);
    let graphics = setup.device("graphics");
    assert_eq!(graphics.attribute("type"), Some("spice"));
    assert_eq!(graphics.get("listen@address"), Some("0.0.0.0"));
    assert_eq!(graphics.attribute("port"), Some("5907"));
    assert_eq!(graphics.attribute("passwd"), Some("secret"));

    // OpenGL does not work over a network.
    assert!(is_visible("OpenGL"));
    let gl = setup.row::<adw::SwitchRow>("OpenGL");
    assert!(!gl.is_sensitive());
    choose("Listen type", 1);
    assert!(!is_visible("Address") && !is_visible("Automatic port") && !is_visible("Port"));
    assert!(gl.is_sensitive());
    gl.set_active(true);
    settle();
    let graphics = setup.device("graphics");
    assert_eq!(graphics.get("gl@enable"), Some("yes"));
    assert_eq!(graphics.attribute("port"), None);

    // libmks (Beta) has no server.
    choose("Display type", 1);
    let graphics = setup.device("graphics");
    assert_eq!(graphics.attribute("type"), Some("dbus"));
    assert_eq!(graphics.get("gl@enable"), Some("yes"));
    assert!(!is_visible("Listen type") && !is_visible("Password (empty for none)"));
    assert!(is_visible("OpenGL"));

    choose("Display type", 0);
    choose("Listen type", 0);
    let hosts = setup.editor.options().addresses.clone();
    assert!(!is_visible("Interface"));
    if let Some(last) = hosts.last() {
        choose("Address", 3);
        let interface = setup.row::<adw::ComboRow>("Interface");
        assert_eq!(interface.model().unwrap().n_items(), hosts.len() as u32);
        interface.set_selected(hosts.len() as u32 - 1);
        settle();
        let address = last.address.to_string();
        let graphics = setup.device("graphics");
        assert_eq!(graphics.get("listen@address"), Some(address.as_str()));
        choose("Address", 0);
        assert!(!is_visible("Interface"));
        assert_eq!(setup.device("graphics").get("listen@address"), None);
    }
}

#[gtk::test]
fn the_help_is_about_the_chosen_option() {
    let setup = Setup::new(None);
    setup.show(Page::Device(DeviceRef::new("disk", 0)));
    let row: adw::ComboRow = setup.row("Cache");
    let before = row.subtitle();
    row.set_selected(0);
    settle();
    assert_ne!(row.subtitle(), before);
}

#[gtk::test]
fn the_boot_order_has_its_own_xml() {
    let setup = Setup::new(None);
    setup.show(Page::Boot);
    let imp = setup.editor.imp();
    let view: VcXmlView = imp.xml_view.get();
    let nic = DeviceRef::new("interface", 0);
    setup
        .editor
        .change(|edit| edit.definition.set_boot_order(std::slice::from_ref(&nic)));
    setup.editor.show_xml_mode();
    settle();
    let text = view.text();
    assert!(text.starts_with("<os"), "{text}");
    assert!(text.contains("<boot order=") && !text.contains("<memory"));
    assert!(view.imp().scope.is_sensitive());

    view.type_text(&text.replace("<boot order='1'/>", ""));
    settle();
    assert!(setup.definition().boot_order().is_empty());
    // It can go on from there.
    view.type_text(&text);
    settle();
    assert_eq!(setup.definition().boot_order(), [nic]);
    view.type_text("<os/>");
    settle();
    assert!(!imp.apply_button.is_sensitive());
}

#[gtk::test]
fn another_kind_of_firmware_needs_a_yes() {
    let setup = Setup::new(None);
    let row: adw::ComboRow = setup.row("Firmware");
    // The test driver only offers BIOS.
    let uefi = Firmware::Uefi { secure_boot: false };
    setup
        .editor
        .change(|edit| edit.definition.set_firmware(uefi));
    let before = Some(uefi);
    let other = 0;
    assert_eq!(row.selected(), 1);
    for (response, is_changed) in [("cancel", false), ("change", true)] {
        row.set_selected(other);
        wait_until(|| open_dialog().is_some());
        assert_eq!(setup.definition().firmware(), before);
        assert_ne!(row.selected(), other);
        answer(&open_dialog().unwrap(), response);
        assert_eq!(setup.definition().firmware() != before, is_changed);
    }
}

/// Without the main window, it has a window of its own.
fn open_dialog() -> Option<adw::AlertDialog> {
    let windows = gtk::Window::list_toplevels();
    let mut dialogs = windows.iter().filter_map(find_dialog);
    dialogs.next()
}

fn answer(dialog: &adw::AlertDialog, response: &str) {
    dialog.emit_by_name_with_details::<()>(
        "response",
        gtk::glib::Quark::from_str(response),
        &[&response],
    );
    dialog.force_close();
    settle();
}

fn find_dialog(widget: &gtk::Widget) -> Option<adw::AlertDialog> {
    if let Some(dialog) = widget.downcast_ref::<adw::AlertDialog>() {
        return Some(dialog.clone());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(dialog) = find_dialog(&widget) {
            return Some(dialog);
        }
        child = widget.next_sibling();
    }
    None
}

/// Chooses the option with this text, and returns the help below it.
fn choose(row: &adw::ComboRow, text: &str) -> String {
    let model = row.model().unwrap();
    let texts: Vec<_> = (0..model.n_items())
        .map(|at| model.item(at).and_downcast::<gtk::StringObject>().unwrap())
        .map(|item| item.string().to_string())
        .collect();
    let at = texts.iter().position(|other| other == text);
    let at = at.unwrap_or_else(|| panic!("no option {text}: {texts:?}"));
    row.set_selected(at as u32);
    settle();
    row.subtitle().unwrap_or_default().into()
}

#[gtk::test]
fn a_graphics_card_only_has_the_settings_of_its_model() {
    let setup = Setup::new(Some("video 0"));
    let has = |title: &str| texts(&setup.editor).iter().any(|text| text == title);
    assert!(has("Screens") && has("Video memory") && !has("3D acceleration"));
    let size: adw::ComboRow = setup.row("Resolution at the start");
    choose(&size, "3840 × 2160");
    let video = setup.device("video");
    assert_eq!(video.get("model@vgamem"), Some("32768"));
    assert_eq!(video.get("model@ram"), Some("65536"));

    choose(&setup.row("Model"), "VirtIO");
    assert!(!has("Video memory"));
    // The display has no OpenGL.
    let acceleration: adw::SwitchRow = setup.row("3D acceleration");
    assert!(!acceleration.is_sensitive());
    setup.show(Page::Device(DeviceRef::new("graphics", 0)));
    choose(&setup.row("Display type"), "libmks (Beta)");
    setup.row::<adw::SwitchRow>("OpenGL").set_active(true);
    setup.show(Page::Device(DeviceRef::new("video", 0)));
    let acceleration: adw::SwitchRow = setup.row("3D acceleration");
    assert!(acceleration.is_sensitive());
    acceleration.set_active(true);
    let path = "model/acceleration@accel3d";
    assert_eq!(setup.device("video").get(path), Some("yes"));

    setup.show(Page::Device(DeviceRef::new("graphics", 0)));
    setup.row::<adw::SwitchRow>("OpenGL").set_active(false);
    assert_eq!(setup.device("video").get(path), None);
}

#[gtk::test]
fn a_second_graphics_card_can_be_the_main_one() {
    let setup = Setup::new(Some("video 0"));
    add::add(&setup.editor, Kind::GraphicsCard);
    settle();
    let second = DeviceRef::new("video", 1);
    assert_eq!(setup.editor.page(), Page::Device(second.clone()));
    setup
        .row::<adw::SwitchRow>("Main graphics card")
        .set_active(true);
    settle();
    let main: adw::SwitchRow = setup.row("Main graphics card");
    assert!(main.is_active() && !main.is_sensitive());
    assert_eq!(setup.definition().main_video(), 1);
}

#[gtk::test]
fn sound_has_a_card_and_an_output() {
    let setup = Setup::new(Some("sound 0"));
    choose(&setup.row("Connections"), "Only line out");
    assert_eq!(setup.device("sound").get("codec@type"), Some("output"));
    let help = choose(&setup.row("Model"), "USB");
    assert!(help.contains("surround"), "{help}");
    setup
        .row::<adw::SwitchRow>("Surround sound")
        .set_active(true);
    let sound = setup.device("sound");
    assert_eq!(sound.to_string(), "<sound model='usb' multichannel='yes'/>");

    for _ in 0..2 {
        add::add(&setup.editor, Kind::SoundOutput);
        settle();
    }
    let first = Page::Device(DeviceRef::new("audio", 0));
    setup.show(first);
    choose(&setup.row("Plays through"), "PulseAudio");
    setup
        .row::<adw::EntryRow>("Server, or the path of its socket")
        .set_text("host.example");
    let fixed: adw::SwitchRow = setup.row("Always the same format");
    fixed.set_active(true);
    choose(&setup.row("Sample rate"), "48000 Hz");
    assert_eq!(
        setup.device("audio").to_string(),
        "<audio id='1' type='pulseaudio' serverName='host.example'>\n  \
         <output fixedSettings='yes' mixingEngine='yes'>\n    \
         <settings frequency='48000'/>\n  </output>\n</audio>"
    );
    fixed.set_active(false);
    assert_eq!(setup.device("audio").get("output/settings@frequency"), None);
    choose(&setup.row("Plays through"), "No sound");
    let audio = setup.device("audio");
    assert_eq!(audio.to_string(), "<audio id='1' type='none'/>");

    setup.show(Page::Device(DeviceRef::new("sound", 0)));
    choose(&setup.row("Sound output"), "2 · No sound");
    assert_eq!(setup.device("sound").get("audio@id"), Some("2"));
}

#[gtk::test]
fn the_watchdog_of_the_chipset_stays() {
    let setup = Setup::new(Some("watchdog 0"));
    let is_grey = || {
        let remove: adw::ButtonRow = setup.row("_Remove Device…");
        !remove.is_sensitive()
    };
    assert!(is_grey());
    add::add(&setup.editor, Kind::Watchdog);
    settle();
    let second = DeviceRef::new("watchdog", 1);
    assert_eq!(setup.editor.page(), Page::Device(second.clone()));
    assert!(!is_grey());
    let help = choose(&setup.row("When the guest hangs"), "Pause");
    assert!(help.contains("look at it"), "{help}");
    let definition = setup.definition();
    let actions: Vec<_> = definition.watchdogs().map(|it| it.action()).collect();
    assert_eq!(
        actions,
        [Some(WatchdogAction::Pause), Some(WatchdogAction::Pause)]
    );
}

#[gtk::test]
fn the_memory_balloon_can_be_off() {
    let setup = Setup::new(Some("memballoon 0"));
    let has = |text: &str| {
        texts(&setup.editor)
            .iter()
            .any(|other| other.contains(text))
    };
    setup
        .row::<adw::SwitchRow>("Return unused memory")
        .set_active(true);
    setup
        .row::<adw::SpinRow>("Ask for memory use (seconds)")
        .set_value(5.0);
    let balloon = setup.device("memballoon");
    assert_eq!(balloon.get("@freePageReporting"), Some("on"));
    assert_eq!(balloon.get("stats@period"), Some("5"));
    choose(&setup.row("Model"), "None");
    assert!(!has("Return unused memory"));
    let balloon = setup.device("memballoon");
    assert_eq!(balloon.to_string(), "<memballoon model='none'/>");
    setup.show(Page::Memory);
    assert!(has("always has the maximum"));
}

#[gtk::test]
fn an_input_device_only_shows_what_it_has() {
    let setup = Setup::new(Some("input 0"));
    let has = |title: &str| texts(&setup.editor).iter().any(|text| text == title);
    assert!(has("Connection") && !has("Device of the host"));
    let help = choose(&setup.row("Type"), "Device of the host");
    assert!(help.contains("switches"), "{help}");
    assert!(!has("Connection") && has("Keys to switch"));
    let path: adw::EntryRow = setup.row("Device of the host");
    path.set_text("/dev/input/by-id/keyboard");
    setup
        .row::<adw::SwitchRow>("Switch all together")
        .set_active(true);
    settle();
    let input = setup.device("input");
    assert_eq!(input.get("@bus"), None);
    assert_eq!(input.get("source@dev"), Some("/dev/input/by-id/keyboard"));
    assert_eq!(input.get("source@grab"), Some("all"));
    choose(&setup.row("Type"), "Keyboard");
    assert_eq!(
        setup.device("input").to_string(),
        "<input type='keyboard' bus='usb'/>"
    );
}

#[gtk::test]
fn a_serial_port_can_go_to_many_places() {
    let setup = Setup::new(None);
    add::add(&setup.editor, Kind::SerialPort);
    settle();
    let has = |title: &str| texts(&setup.editor).iter().any(|text| text == title);
    assert!(!has("Path on the host") && !has("Port"));
    choose(&setup.row("Connected to"), "A file");
    assert!(has("Path on the host") && has("Keep the old contents"));
    let path = setup.row::<adw::EntryRow>("Path on the host").text();
    assert!(path.starts_with("/tmp/") && path.ends_with("-serial.log"));
    choose(&setup.row("Connected to"), "The network (TCP)");
    assert!(!has("Path on the host") && has("Port"));
    let help = choose(&setup.row("Connection"), "Make one");
    assert!(help.contains("run first"), "{help}");
    setup.row::<adw::SwitchRow>("Telnet").set_active(true);
    settle();
    let serial = setup.device("serial");
    assert_eq!(serial.get("source@mode"), Some("connect"));
    assert_eq!(serial.get("source@path"), None);
    assert_eq!(serial.get("protocol@type"), Some("telnet"));
    choose(&setup.row("Model"), "USB");
    let serial = setup.device("serial");
    assert_eq!(serial.get("target@type"), Some("usb-serial"));
}

#[gtk::test]
fn a_hidden_field_with_a_wrong_value_blocks_nothing() {
    let setup = Setup::new(None);
    let imp = setup.editor.imp();
    let is_blocked = || !imp.list.is_sensitive() && !imp.apply_button.is_sensitive();
    let is_free = || imp.list.is_sensitive() && imp.apply_button.is_sensitive();
    add::add(&setup.editor, Kind::SerialPort);
    settle();
    choose(&setup.row("Connected to"), "A file");
    let path: adw::EntryRow = setup.row("Path on the host");
    path.set_text("");
    settle();
    assert!(is_blocked() && path.has_css_class("error"));
    // It is still there with this choice.
    choose(&setup.row("Connected to"), "A socket");
    assert!(is_blocked() && path.has_css_class("error"));
    choose(&setup.row("Connected to"), "The network (TCP)");
    assert!(is_free());
    choose(&setup.row("Connected to"), "A file");
    assert!(is_free() && !path.has_css_class("error"));
    let stored = setup.device("serial").get("source@path").map(str::to_owned);
    assert_eq!(Some(path.text().as_str()), stored.as_deref());

    // Here, the whole Advanced row goes away.
    setup.show(Page::Device(DeviceRef::new("tpm", 0)));
    choose(&setup.row("Type"), "Emulated");
    choose(&setup.row("Store the data in"), "Another folder");
    let path: adw::EntryRow = setup.row("Path on the host");
    path.set_text("/srv/documents");
    settle();
    assert!(is_blocked());
    choose(&setup.row("Type"), "The host's TPM");
    assert!(is_free());
}

#[gtk::test]
fn a_wrong_value_is_used_when_another_setting_makes_it_right() {
    let setup = Setup::new(Some("tpm 0"));
    let imp = setup.editor.imp();
    choose(&setup.row("Type"), "Emulated");
    choose(&setup.row("Store the data in"), "Another folder");
    let path: adw::EntryRow = setup.row("Path on the host");
    path.set_text("/srv/data");
    settle();
    assert!(!imp.apply_button.is_sensitive());
    // Only a folder needs "tpm" in its name.
    choose(&setup.row("Store the data in"), "A file");
    assert!(imp.apply_button.is_sensitive() && !path.has_css_class("error"));
    assert_eq!(path.text(), "/srv/data");
    let tpm = setup.device("tpm");
    assert_eq!(tpm.get("backend/source@path"), Some("/srv/data"));
}

#[gtk::test]
fn firmware_messages_use_the_address_of_the_firmware() {
    let setup = Setup::new(None);
    add::add(&setup.editor, Kind::SerialPort);
    settle();
    let has = |title: &str| texts(&setup.editor).iter().any(|text| text == title);
    assert!(!has("Address in the guest"));
    let help = choose(&setup.row("Model"), "Firmware messages");
    assert!(help.contains("built without them"), "{help}");
    assert!(has("Address in the guest"));
    let iobase = || {
        setup
            .device("serial")
            .get("address@iobase")
            .map(str::to_owned)
    };
    assert_eq!(iobase().as_deref(), Some("0x402"));

    let help = choose(&setup.row("Address in the guest"), "0xe9");
    assert!(help.contains("The firmware does not"), "{help}");
    assert_eq!(iobase().as_deref(), Some("0xe9"));

    // Such as a port from before the app set an address.
    setup.editor.change(|edit| {
        let place = DeviceRef::new("serial", 0);
        edit.definition
            .device_mut(&place)
            .unwrap()
            .remove("address");
    });
    settle();
    let row: adw::ComboRow = setup.row("Address in the guest");
    assert_eq!(row.selected(), 1);
    choose(&row, "0x402");
    assert_eq!(iobase().as_deref(), Some("0x402"));
    assert_eq!(setup.device("serial").get("address@type"), Some("isa"));

    choose(&setup.row("Model"), "ISA");
    assert!(!has("Address in the guest"));
    assert_eq!(iobase(), None);
}

#[gtk::test]
fn a_controller_with_disks_stays() {
    let setup = Setup::new(None);
    setup.editor.change(|edit| {
        let xml = "<controller type='scsi' index='0' model='lsilogic'/>";
        let controller = virtual_commando_xml::Element::parse(xml).unwrap();
        edit.definition.add_device(controller);
    });
    let place = setup.definition().controllers().count() - 1;
    let place = Page::Device(DeviceRef::new("controller", place));
    setup.show(place.clone());
    let has = |title: &str| texts(&setup.editor).iter().any(|text| text == title);
    let can_remove = || {
        let remove: adw::ButtonRow = setup.row("_Remove Device…");
        remove.is_sensitive()
    };
    assert!(can_remove());
    assert!(!has("Advanced"));
    choose(&setup.row("Model"), "VirtIO");
    assert!(has("Advanced"));
    setup.editor.change(|edit| {
        let xml = "<disk type='file' device='disk'><target dev='sdz' bus='scsi'/></disk>";
        let disk = virtual_commando_xml::Element::parse(xml).unwrap();
        edit.definition.add_device(disk);
    });
    setup.show(Page::Overview);
    setup.show(place);
    assert!(!can_remove());
    assert!(texts(&setup.editor).iter().any(|text| text.contains("sdz")));
}

#[gtk::test]
fn a_disk_only_offers_what_libvirt_takes() {
    let setup = Setup::new(Some("disk 0"));
    let row = |title: &str| setup.find_row::<adw::ActionRow>(title).unwrap();
    let shareable: adw::SwitchRow = row("Shareable").downcast().unwrap();
    assert!(!shareable.is_sensitive());
    assert!(shareable.subtitle().unwrap().contains("raw"));
    let change = |change: &dyn Fn(&mut Disk<&mut Element>)| {
        setup.editor.change(|edit| {
            let place = DeviceRef::new("disk", 0);
            change(&mut Disk(edit.definition.device_mut(&place).unwrap()));
        });
        settle();
    };
    change(&|disk| disk.set_read_only(true));
    assert!(shareable.is_sensitive());
    change(&|disk| {
        disk.set_read_only(false);
        disk.set_format(Some(virtual_commando_xml::DiskFormat::Raw));
    });
    assert!(shareable.is_sensitive());
    shareable.set_active(true);
    change(&|disk| disk.set_format(Some(virtual_commando_xml::DiskFormat::Qcow2)));
    // It can still be turned off.
    assert!(shareable.is_sensitive());
    assert!(shareable.subtitle().unwrap().contains("raw"));
}

#[gtk::test]
fn a_disk_gets_back_what_only_its_bus_has() {
    let setup = Setup::new(Some("disk 2"));
    let removable = || {
        let definition = setup.definition();
        let disk = definition.device(&DeviceRef::new("disk", 2)).unwrap();
        disk.get("target@removable").map(str::to_owned)
    };
    for bus in ["SATA", "IDE"] {
        choose(&setup.row("Bus"), bus);
        assert_eq!(removable(), None, "{bus}");
    }
    choose(&setup.row("Bus"), "USB");
    assert_eq!(removable().as_deref(), Some("on"));
    assert!(!setup.editor.has_changes());
}

#[gtk::test]
fn only_the_same_image_grows() {
    let setup = Setup::new(Some("disk 0"));
    let place = DeviceRef::new("disk", 0);
    let grow = |name: &str| {
        let row: adw::SpinRow = setup.row("Grow by (GiB)");
        assert_eq!(row.value(), 0.0);
        row.set_value(100.0);
        settle();
        let size = setup.editor.read(|edit| edit.new_disk_size(name)).unwrap();
        assert!(size.is_some());
    };
    let set_image = |path: &str| {
        setup.editor.change(|edit| {
            let disk = edit.definition.device_mut(&place).unwrap();
            Disk(disk).set_source(Some(&DiskSource::File(path.into())));
        });
        settle();
    };
    grow("vda");
    set_image("/images/other.qcow2");
    assert!(setup.find_row::<adw::SpinRow>("Grow by (GiB)").is_none());
    set_image("/images/web.qcow2");
    assert!(!setup.editor.has_changes());

    // Another bus gives the disk another name, but not another image.
    grow("vda");
    choose(&setup.row("Bus"), "SATA");
    let row: adw::SpinRow = setup.row("Grow by (GiB)");
    assert_eq!(row.value(), 100.0);

    setup.editor.remove(&place);
    let is_growing = |edit: &DomainEdit| {
        ["vda", "sda", "sdb", "sdc"]
            .iter()
            .any(|name| edit.new_disk_size(name).is_some())
    };
    assert_eq!(setup.editor.read(is_growing), Some(false));
}

#[gtk::test]
fn a_controller_has_ports_for_every_agent() {
    let setup = Setup::new(None);
    let place = setup.definition().controllers().count();
    setup.editor.change(|edit| {
        for xml in [
            "<controller type='virtio-serial' index='0'/>",
            "<channel type='unix'><target type='virtio' name='a'/>\
             <address type='virtio-serial' controller='0' bus='0' port='4'/></channel>",
            "<channel type='unix'><target type='virtio' name='b'/>\
             <address type='virtio-serial' controller='1' bus='0' port='9'/></channel>",
        ] {
            edit.definition.add_device(Element::parse(xml).unwrap());
        }
    });
    setup.show(Page::Device(DeviceRef::new("controller", place)));
    let ports: adw::SpinRow = setup.row("Ports");
    assert_eq!(ports.value(), 31.0);
    assert_eq!(ports.adjustment().lower(), 5.0);
}

#[gtk::test]
fn the_add_menu_has_categories_and_no_plus_for_grey_devices() {
    fn all<T: IsA<gtk::Widget>>(widget: &gtk::Widget, found: &mut Vec<T>) {
        if let Some(widget) = widget.downcast_ref::<T>() {
            found.push(widget.clone());
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            all(&widget, found);
            child = widget.next_sibling();
        }
    }
    let setup = Setup::new(None);
    add::open(&setup.editor);
    settle();
    let mut dialogs: Vec<adw::Dialog> = Vec::new();
    for window in gtk::Window::list_toplevels() {
        all(&window, &mut dialogs);
    }
    let dialog = dialogs
        .into_iter()
        .find(|dialog| dialog.title() == "Add Device")
        .unwrap();
    let mut categories: Vec<adw::ExpanderRow> = Vec::new();
    all(dialog.upcast_ref(), &mut categories);
    assert!(categories.len() > 6);
    assert!(categories.iter().all(|category| category.is_expanded()));
    let mut rows: Vec<adw::ActionRow> = Vec::new();
    all(dialog.upcast_ref(), &mut rows);
    // Without the ones inside of the categories' own headers.
    rows.retain(|row| row.is_activatable() && !row.subtitle().unwrap_or_default().is_empty());
    let is_grey = |row: &adw::ActionRow| !row.get_sensitive();
    assert!(rows.iter().any(is_grey) && !rows.iter().all(is_grey));
    for row in &rows {
        let mut images: Vec<gtk::Image> = Vec::new();
        all(row.upcast_ref(), &mut images);
        let has_plus = images
            .iter()
            .any(|image| image.icon_name().as_deref() == Some("list-add-symbolic"));
        assert_eq!(has_plus, !is_grey(row), "{}", row.title());
    }
    dialog.force_close();
}

#[gtk::test]
fn an_emulated_tpm_has_more_settings() {
    let setup = Setup::new(Some("tpm 0"));
    let has = |title: &str| setup.find_row::<adw::PreferencesRow>(title).is_some();
    assert!(!has("Advanced"));
    choose(&setup.row("Type"), "Emulated");
    assert!(has("Advanced") && has("Profile") && !has("Path on the host"));
    let help = choose(&setup.row("Store the data in"), "Another folder");
    assert!(help.contains("deletes"), "{help}");
    let path: adw::EntryRow = setup.row("Path on the host");
    assert!(path.text().ends_with("-tpm"));
    let stored = || {
        let tpm = setup.device("tpm");
        tpm.get("backend/source@path").map(str::to_owned)
    };
    let before = stored();
    // libvirt would delete it.
    path.set_text("/srv/documents");
    settle();
    assert_eq!(stored(), before);
    path.set_text("/srv/my-TPM/");
    settle();
    assert_eq!(stored().as_deref(), Some("/srv/my-TPM/"));
    setup
        .row::<adw::SwitchRow>("PCR bank SHA-256")
        .set_active(true);
    assert!(!has("Algorithms that the host has turned off"));
    choose(&setup.row("Profile"), "Custom");
    assert!(has("Algorithms that the host has turned off"));
    let tpm = setup.device("tpm");
    assert!(tpm.find("backend/active_pcr_banks/sha256").is_some());
    choose(&setup.row("Version"), "1.2");
    assert!(!has("Profile") && !has("PCR bank SHA-256"));
    let tpm = setup.device("tpm");
    assert!(tpm.find("backend/active_pcr_banks").is_none());
    assert!(tpm.find("backend/profile").is_none());
}

/// Whatever is changed, a report only says what kind of thing it was.
#[gtk::test]
fn a_report_has_no_names_from_changed_settings() {
    let setup = Setup::new(None);
    let uuid = "<uuid>6695eb01-f6a4-8304-79aa-97f2502e193f</uuid>";
    let title = format!("{uuid}<title>zebra title</title>");
    let more = r#"
        <disk type='file' device='floppy'><source file="/data/zebra files/it's zebra.img"/><target dev='fda' bus='fdc'/></disk>
        <disk type='file' device='disk'><source file='/zebra'/><target dev='vdc' bus='virtio'/><boot order='1'/></disk>
        <disk type='volume' device='disk'><source pool='zebras' volume='zebra-vol'/><target dev='vdd' bus='virtio'/><boot order='2'/></disk>
        <filesystem type='mount'><source dir='/data/zebra files'/><target dir='zebra-tag2'/></filesystem>
        <serial type='unix'><source path='/data/zebra files/sock et'/></serial>
        <channel type='unix'><target type='virtio' name='zebra.channel'/></channel>
        <input type='evdev'><source dev='/dev/input/by-id/zebra-kbd'/></input>
      </devices>"#;
    let changes = [
        (uuid, title.as_str()),
        (
            "/images/debian.iso",
            "/images/zebra &quot;ünï&quot;, it&apos;s.iso",
        ),
        ("/images/web.qcow2", "/dev/zebra/volume"),
        ("<serial>abc</serial>", "<serial>zebra 12</serial>"),
        ("/srv/share", "/srv/zebra share"),
        ("<target dir='share'/>", "<target dir='zebra-tag'/>"),
        ("network='default'", "network='zebra-net'"),
        ("bridge='br7'", "bridge='zebra0'"),
        ("listen='127.0.0.1'", "listen='zebra.lan'"),
        ("address='127.0.0.1'", "address='zebra.lan'"),
        ("host='10.0.0.1'", "host='zebra.rng'"),
        ("name='example.org'", "name='zebra.example.org'"),
        (
            "<on_poweroff>destroy</on_poweroff>",
            "<on_poweroff>destroy</on_poweroff><resource><partition>/zebra/part</partition></resource>",
        ),
        ("</devices>", more),
    ];
    let mut xml = VM.to_owned();
    for (old, new) in changes {
        assert!(xml.contains(old), "{old}");
        xml = xml.replace(old, new);
    }
    let changed = DomainDef::parse(&xml).unwrap();
    setup.editor.change(|edit| edit.definition = changed);

    let start = logging::log()
        .since(0)
        .last()
        .map_or(0, |(last, _)| last + 1);
    let subscriber = tracing_subscriber::registry().with(logging::collector());
    tracing::subscriber::with_default(subscriber, || {
        let edit = setup.editor.read(Clone::clone).unwrap();
        log_changes(&edit, "web");
    });
    let records = logging::log().since(start).into_iter();
    let records: Vec<_> = records.map(|(_, record)| record).collect();
    let report = |hides| {
        let end = logging::End::StillRunning;
        logging::report::text(&records, &[], hides, Time(0), end, None)
    };
    let (open, hidden) = (report(false), report(true));
    // All of them were there.
    for name in [
        "zebra title",
        "ünï",
        "it's zebra.img",
        "zebra 12",
        "zebra share",
        "zebra-net",
        "zebra0",
        "zebra.lan",
        "zebra.rng",
        "/zebra/part",
        "zebras/zebra-vol",
        "zebra-kbd",
        "zebra.channel",
        "/dev/zebra/volume",
    ] {
        assert!(open.contains(name), "{name} not in {open}");
    }
    for name in [
        "zebra", "ünï", "it's", "debian", "web", "abc", "share\"", "br7", "names=",
    ] {
        assert!(!hidden.contains(name), "{name} in {hidden}");
    }
    assert!(hidden.contains("iso-1.iso"), "{hidden}");
}

/// The place of the device that was added last.
fn add_device(setup: &Setup, xml: &str) -> DeviceRef {
    let device = Element::parse(xml).unwrap();
    let mut place = None;
    let is_applied = {
        setup
            .editor
            .change(|edit| place = Some(edit.definition.add_device(device)));
        glib::MainContext::default().block_on(setup.editor.apply())
    };
    assert!(is_applied);
    settle();
    place.unwrap()
}

#[gtk::test]
fn an_old_choice_brings_everything_back() {
    let setup = Setup::new(None);
    let serial =
        "<serial type='file'><source path='/data/log.txt' append='on'/><target port='0'/></serial>";
    let serial = add_device(&setup, serial);
    let page = |tag: &str| Page::Device(DeviceRef::new(tag, 0));
    let before = setup.definition().xml();
    for (page, title, others, first) in [
        (page("disk"), "Bus", &["SCSI", "NVMe", "SATA"][..], "VirtIO"),
        (page("filesystem"), "Method", &["virtiofs"], "9p"),
        (page("tpm"), "Type", &["Emulated"], "The host's TPM"),
        (page("video"), "Model", &["VirtIO", "VGA"], "QXL"),
        (page("memballoon"), "Model", &["None"], "VirtIO"),
        (
            page("watchdog"),
            "When the guest hangs",
            &["Do nothing"],
            "Reset",
        ),
        (
            Page::Device(serial),
            "Connected to",
            &["A terminal", "The network (TCP)"],
            "A file",
        ),
    ] {
        setup.show(page);
        let row = || setup.row::<adw::ComboRow>(title);
        let selected = |row: &adw::ComboRow| {
            let item = row.selected_item().and_downcast::<gtk::StringObject>();
            item.unwrap().string().to_string()
        };
        assert_eq!(selected(&row()), first, "{title}");
        for other in others {
            choose(&row(), other);
            assert!(setup.editor.has_changes(), "{title}: {other}");
        }
        // Also after a look at another page.
        let page = setup.editor.page();
        setup.show(Page::Overview);
        setup.show(page);
        choose(&row(), first);
        assert_eq!(setup.definition().xml(), before, "{title}");
        assert!(!setup.editor.imp().apply_button.is_sensitive(), "{title}");
    }
}

#[gtk::test]
fn an_old_choice_keeps_other_changes() {
    let setup = Setup::new(Some("disk 0"));
    let place = DeviceRef::new("disk", 0);
    let bus = |name: &str| {
        choose(&setup.row("Bus"), name);
    };
    bus("NVMe");
    assert_eq!(Disk(&setup.device("disk")).serial(), None);
    choose(&setup.row("Cache"), "none");
    setup.editor.change(|edit| {
        edit.definition.set_title(Some("Mine"));
        // This one needs the controller, too.
        let other = DeviceRef::new("disk", 2);
        edit.definition.set_disk_bus(&other, DiskBus::Nvme);
        edit.definition.remove_device(&DeviceRef::new("rng", 0));
    });
    bus("SATA");
    let sound = Element::parse("<sound model='ac97'/>").unwrap();
    setup.editor.change(|edit| {
        edit.definition.add_device(sound);
    });
    bus("VirtIO");

    let now = setup.definition();
    let disk = Disk(now.device(&place).unwrap());
    assert_eq!((disk.target(), disk.serial()), (Some("vda"), Some("abc")));
    assert_eq!(disk.cache().unwrap().as_str(), "none");
    assert_eq!(now.title(), Some("Mine"));
    assert_eq!(now.disks().nth(2).unwrap().bus(), Some(DiskBus::Nvme));
    let mut controllers = now.controllers();
    assert!(controllers.any(|it| it.kind() == Some(virtual_commando_xml::ControllerType::Nvme)));
    assert_eq!(now.rngs().count(), 0);
    let sounds = now.devices().filter(|device| device.name() == "sound");
    assert_eq!(sounds.count(), 2);
}

#[gtk::test]
fn the_old_console_type_brings_everything_back() {
    let setup = Setup::new(None);
    let graphics = DeviceRef::new("graphics", 0);
    setup.editor.change(|edit| {
        let vm = &mut edit.definition;
        vm.remove_device(&DeviceRef::new("audio", 0));
        let spice = "<graphics type='spice' autoport='yes' listen='0.0.0.0' passwd='secret'>\
                     <listen type='address' address='0.0.0.0'/></graphics>";
        vm.replace_device(&graphics, Element::parse(spice).unwrap());
        vm.add_device(Element::parse("<redirdev bus='usb' type='spicevmc'/>").unwrap());
        vm.add_device(Element::parse("<audio id='1' type='none'/>").unwrap());
    });
    assert!(glib::MainContext::default().block_on(setup.editor.apply()));
    setup.show(Page::Device(graphics));
    let before = setup.definition().xml();
    choose(&setup.row("Display type"), "libmks (Beta)");
    assert_ne!(setup.definition().xml(), before);
    assert_eq!(setup.device("audio").get("@type"), Some("none"));
    choose(&setup.row("Display type"), "SPICE");
    assert_eq!(setup.definition().xml(), before);
    assert!(!setup.editor.has_changes());
}

#[gtk::test]
fn the_size_of_an_image_that_waits_is_not_shown() {
    let setup = Setup::new(Some("disk 0"));
    assert!(setup.find_row::<adw::SpinRow>("Grow by (GiB)").is_some());
    // The VM still runs with another one.
    let old = DiskSource::File("/images/old.qcow2".into());
    setup.editor.imp().disk_sizes.borrow_mut()[0].source = Some(old);
    setup.show(setup.editor.page());
    assert!(setup.find_row::<adw::SpinRow>("Grow by (GiB)").is_none());
    assert!(setup.find_row::<adw::ActionRow>("Size").is_none());
}

/// `change` happens only in the running VM, as another program does it.
fn change_outside(setup: &Setup, change: impl FnOnce(&mut DomainDef)) {
    let imp = setup.editor.imp();
    let mut state = imp.state.borrow().clone().unwrap();
    let running = state.running.as_mut().unwrap();
    change(running);
    state.live = Some(running.clone());
    state.outside =
        virtual_commando_xml::pending_changes(running, state.inactive.as_ref().unwrap());
    show_state(setup, state);
}

fn show_state(setup: &Setup, state: DomainState) {
    setup.editor.imp().state.replace(Some(state));
    let editor = setup.editor.clone();
    let done = Rc::new(Cell::new(false));
    let is_done = Rc::clone(&done);
    glib::spawn_future_local(async move {
        editor.read_edit().await.unwrap();
        done.set(true);
    });
    wait_until(|| is_done.get());
    settle();
}

/// Whether the page of the VM has a dot next to "Edit…".
fn has_news(setup: &Setup) -> bool {
    let mut vm = setup.editor.vm().with(Clone::clone);
    let state = setup.editor.imp().state.borrow().clone().unwrap();
    vm.data = virtual_commando_core::ProviderData::new(Arc::new(state));
    has_outside_changes(&vm)
}

#[gtk::test]
fn a_change_from_outside_has_its_own_dot_until_someone_looks() {
    let setup = Setup::new(None);
    let nic = DeviceRef::new("interface", 0);
    let page = Page::Device(nic.clone());
    let key = Key::Device(nic, &["link"]);
    let editor = &setup.editor;
    assert_eq!(editor.page_mark(&page), Mark::None);

    change_outside(&setup, |vm| {
        vm.interfaces_mut().next().unwrap().set_link_up(true);
    });
    assert_eq!(editor.page_mark(&page), Mark::OutsideLive);
    assert_eq!((setup.banner(), editor.has_changes()), (None, false));
    assert!(has_news(&setup));
    let looked = Rc::new(Cell::new(false));
    let has_looked = Rc::clone(&looked);
    editor.vm().connect_closure(
        "outside-seen",
        false,
        glib::closure_local!(move |_: VcVm| has_looked.set(true)),
    );

    // The page shows what the VM has, and which row that is.
    setup.show(page.clone());
    assert!(looked.get() && !has_news(&setup));
    let row: adw::SwitchRow = setup.row("Cable connected");
    assert!(row.is_active());
    assert_eq!(editor.mark(&key), Mark::OutsideLive);
    assert_eq!(editor.page_mark(&page), Mark::None);
    editor.forget_outside(&key);
    assert_eq!(editor.mark(&key), Mark::None);

    // Taking it back is a change like any other.
    row.set_active(false);
    settle();
    assert_eq!(editor.mark(&key), Mark::Changed);
    assert_eq!((setup.banner(), editor.has_changes()), (None, true));
    row.set_active(true);
    settle();
    assert!(!editor.has_changes());

    // It stays away, also for another window with the settings.
    setup.show(Page::Overview);
    let state = editor.imp().state.borrow().clone().unwrap();
    show_state(&setup, state.clone());
    assert_eq!(editor.page_mark(&page), Mark::None);

    // Everything is back to normal after the VM was off.
    let mut off = state;
    off.live = None;
    off.running = None;
    off.outside.clear();
    show_state(&setup, off);
    setup.show(page);
    assert!(!setup.row::<adw::SwitchRow>("Cable connected").is_active());
}

#[gtk::test]
fn devices_that_come_and_go_outside_say_so() {
    let setup = Setup::new(None);
    let count = setup.pages().len();
    change_outside(&setup, |vm| {
        vm.remove_device(&DeviceRef::new("interface", 1));
        vm.add_device(
            HostDevice::new_usb(&UsbDevice::Id {
                vendor: 1,
                product: 2,
            })
            .0,
        );
    });
    assert_eq!((setup.banner(), setup.editor.has_changes()), (None, false));
    assert_eq!(setup.pages().len(), count + 1);
    for (tag, text) in [
        ("interface", "took this device out"),
        ("hostdev", "added this device"),
    ] {
        let page = Page::Device(DeviceRef::new(tag, 1));
        assert_eq!(setup.editor.page_mark(&page), Mark::OutsideLive, "{tag}");
        setup.show(page.clone());
        assert_eq!(setup.editor.page_mark(&page), Mark::None, "{tag}");
        let form = setup.editor.imp().form.child().unwrap();
        assert!(texts(&form).iter().any(|it| it.contains(text)), "{tag}");
    }
    setup.show(Page::Device(DeviceRef::new("interface", 0)));
    assert_eq!(setup.editor.outside_device(&setup.editor.page()), None);
}

#[gtk::test]
fn a_change_to_the_saved_settings_from_outside_has_a_dot_too() {
    let setup = Setup::new(None);
    let editor = &setup.editor;
    let mut state = editor.imp().state.borrow().clone().unwrap();
    // It was different before, and had another network card.
    let mut known = state.inactive.clone().unwrap();
    known.interfaces_mut().next().unwrap().set_link_up(true);
    known.set_memory(1 << 30, 1 << 30);
    known.remove_device(&DeviceRef::new("sound", 0));
    let card = Interface::new(&NicSource::User(UserBackend::Slirp), NicModel::Virtio);
    known.add_device(card.0);
    state.known = Some(known);
    // The VM is off.
    (state.live, state.running) = (None, None);
    let off = state.clone();
    show_state(&setup, state);

    let nic = DeviceRef::new("interface", 0);
    let (network, sound) = (
        Page::Device(nic.clone()),
        Page::Device(DeviceRef::new("sound", 0)),
    );
    for page in [&network, &sound, &Page::Memory] {
        assert_eq!(editor.page_mark(page), Mark::Outside, "{page:?}");
    }
    assert_eq!((setup.banner(), editor.has_changes()), (None, false));
    let shows = |text: &str| {
        let form = editor.imp().form.child().unwrap();
        texts(&form).iter().any(|it| it.contains(text))
    };
    // The first page is open, and says which device is gone.
    assert!(shows("Another program removed: Network"));

    setup.show(network.clone());
    assert_eq!(editor.mark(&Key::Device(nic, &["link"])), Mark::Outside);
    assert_eq!(editor.page_mark(&network), Mark::None);
    setup.show(sound.clone());
    assert!(shows("Another program added this device."));
    setup.show(Page::Overview);
    assert!(!shows("Another program removed"));
    assert_eq!(editor.page_mark(&Page::Memory), Mark::Outside);
    assert!(has_news(&setup));

    // While it runs, the new memory still has to wait.
    let mut running = off;
    let mut live = running.inactive.clone().unwrap();
    live.set_memory(1 << 30, 1 << 30);
    running.pending =
        virtual_commando_xml::pending_changes(&live, running.inactive.as_ref().unwrap());
    (running.live, running.running) = (Some(live.clone()), Some(live));
    show_state(&setup, running);
    assert!(setup.banner().is_some());
    assert_eq!(editor.page_mark(&Page::Memory), Mark::OutsideWaits);
    setup.show(Page::Memory);
    assert_eq!(editor.page_mark(&Page::Memory), Mark::Waits);
}

#[gtk::test]
fn the_console_type_brings_the_display_that_it_needs() {
    let setup = Setup::new(None);
    setup.show(Page::Device(DeviceRef::new("graphics", 0)));
    let kinds = || -> Vec<String> {
        let vm = setup.definition();
        vm.graphics_types().into_iter().map(Into::into).collect()
    };
    let chosen = || setup.definition().app_data().console;
    let apply = || assert!(glib::MainContext::default().block_on(setup.editor.apply()));
    let before = setup.definition().xml();

    let row: adw::ComboRow = setup.row("Console type");
    assert!(choose(&row, "Fast · libmks (Beta)").contains("second display"));
    assert_eq!(chosen().as_deref(), Some("libmks"));
    assert_eq!(kinds(), ["vnc", "dbus"]);
    let labels: Vec<_> = lines_of(&setup)
        .into_iter()
        .map(|line| line.label)
        .collect();
    assert_eq!(labels, ["Console type", "Added"]);
    choose(&row, "App default");
    assert_eq!(setup.definition().xml(), before);
    assert!(!setup.editor.has_changes());

    choose(&row, "Fast · libmks (Beta)");
    apply();
    choose(&setup.row("Console type"), "Compatible (SPICE)");
    assert_eq!(chosen().as_deref(), Some("spice"));
    assert_eq!(kinds(), ["vnc", "dbus", "spice"]);
    apply();
    // Now that it has both, going back only changes what the app remembers.
    choose(&setup.row("Console type"), "Fast · libmks (Beta)");
    assert_eq!(kinds(), ["vnc", "dbus", "spice"]);
    assert_eq!(setup.editor.imp().unsaved.borrow().len(), 1);
}

fn lines_of(setup: &Setup) -> Vec<changes::Line> {
    let unsaved = setup.editor.imp().unsaved.borrow().clone();
    let read = |edit: &DomainEdit| {
        let groups = changes::groups(edit.original(), &edit.definition, &unsaved);
        groups.into_iter().flat_map(|group| group.lines).collect()
    };
    setup.editor.read(read).unwrap()
}
