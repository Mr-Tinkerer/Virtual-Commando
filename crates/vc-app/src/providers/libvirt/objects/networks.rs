// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Networks page (doc 03, section 3.8): a table of all virtual networks.
//! Their settings are in a dialog.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use virtual_commando_core::VcError;
use virtual_commando_libvirt::{NetworkState, Subnet};
use virtual_commando_xml::{ForwardMode, NetworkDef};

use super::network_editor::VcNetworkEditor;
use super::table::{Table, code, dot, icon_button, pill, short_text, text};
use super::{Frame, call, confirm, heading, names, network_dialogs, toast, vms_on};
use crate::errors;
use crate::library::{VcConnection, VcVm, watch};
use crate::logging::steps::{self, N_, Step};
use crate::widgets::{VcOsTile, while_mapped};

/// Everything but autostart has events.
const INTERVAL: Duration = Duration::from_secs(10);
/// The list of VMs at the bottom scrolls if it is higher.
const USERS_HEIGHT: i32 = 200;

/// A line of the table.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub network: NetworkState,
    is_busy: bool,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcNetworksPage {
        pub connection: OnceCell<VcConnection>,
        pub(in super::super) frame: OnceCell<Frame>,
        pub table: OnceCell<Table<Row>>,
        pub summary: gtk::Label,
        pub networks: RefCell<Vec<NetworkState>>,
        /// The UUIDs of the networks that something is being done with.
        pub busy: RefCell<HashSet<String>>,
        pub is_reading: Cell<bool>,
        /// Something changed while it was reading.
        pub read_again: Cell<bool>,
        /// The settings that are open.
        pub editor: glib::WeakRef<VcNetworkEditor>,
        /// The UUID of a new network that gets selected when it is in the table.
        pub wanted: RefCell<Option<String>>,
        /// Who uses the selected network.
        pub users_title: gtk::Label,
        pub users: gtk::ListBox,
        pub users_shown: RefCell<Option<Vec<(VcVm, bool)>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcNetworksPage {
        const NAME: &'static str = "VcNetworksPage";
        type Type = super::VcNetworksPage;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for VcNetworksPage {}
    impl WidgetImpl for VcNetworksPage {}
    impl BinImpl for VcNetworksPage {}
}

glib::wrapper! {
    pub struct VcNetworksPage(ObjectSubclass<imp::VcNetworksPage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

pub fn mode_name(mode: Option<&ForwardMode>) -> String {
    match mode {
        None => gettext("Isolated"),
        Some(ForwardMode::Nat) => gettext("NAT"),
        Some(ForwardMode::Route) => gettext("Routed"),
        Some(ForwardMode::Open) => gettext("Open"),
        Some(ForwardMode::Bridge) => gettext("Bridged"),
        Some(ForwardMode::Private | ForwardMode::Vepa | ForwardMode::Passthrough) => {
            "macvtap".into()
        }
        Some(ForwardMode::HostDevice) => gettext("Host devices"),
        Some(mode) => mode.to_string(),
    }
}

pub fn mode_text(network: &NetworkDef) -> String {
    let device = network.forward_device();
    let to = |text: String, device: &str| text.replace("{device}", device);
    match (network.forward_mode(), device) {
        (None, _) => gettext("Guests only reach each other and the host"),
        (Some(ForwardMode::Nat | ForwardMode::Route), Some(device)) => {
            to(gettext("Forwarding to {device}"), device)
        }
        (Some(ForwardMode::Nat | ForwardMode::Route), None) => {
            gettext("Forwarding to any physical device")
        }
        (Some(ForwardMode::Open), _) => gettext("Forwarding without any firewall rules of libvirt"),
        (Some(_), _) => gettext("Guests are on the network of the host"),
    }
}

/// Such as `192.168.122.0/24`, for each address of the host.
pub fn subnets(network: &NetworkDef) -> Vec<Subnet> {
    let addresses = network.addresses();
    addresses
        .filter_map(|address| Subnet::of(&address))
        .collect()
}

fn has_dhcp(network: &NetworkDef) -> bool {
    let mut addresses = network.addresses();
    addresses.any(|address| !address.dhcp_ranges().is_empty())
}

fn device(network: &NetworkDef) -> String {
    let bridge = network.bridge();
    let device = bridge.or_else(|| network.element().get("forward/interface@dev"));
    device.or(network.forward_device()).unwrap_or("—").into()
}

impl VcNetworksPage {
    pub fn new(connection: &VcConnection) -> Self {
        let page: Self = glib::Object::new();
        let _ = page.imp().connection.set(connection.clone());
        page.set_up_actions();
        page.set_up_content();
        watch(connection, "networks-changed", &page, Self::read);
        watch(connection, "changed", &page, Self::read);
        // Who uses a network can change.
        watch(connection, "vms-changed", &page, |page| {
            page.show_users();
        });
        while_mapped(&page, INTERVAL, Self::read);
        page
    }

    pub fn connection(&self) -> &VcConnection {
        self.imp().connection.get().expect("set by new()")
    }

    pub(super) fn table(&self) -> &Table<Row> {
        self.imp().table.get().expect("set by new()")
    }

    pub fn networks(&self) -> Vec<NetworkState> {
        self.imp().networks.borrow().clone()
    }

    pub fn editor(&self) -> Option<VcNetworkEditor> {
        self.imp().editor.upgrade()
    }

    /// What the page is about, and the button for more of it.
    fn new_header(&self) -> gtk::Box {
        let summary = &self.imp().summary;
        summary.set_xalign(0.0);
        summary.set_css_classes(&["dimmed", "caption"]);
        let texts = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        texts.append(&heading(&gettext("Virtual Networks")));
        texts.append(summary);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        header.append(&texts);
        header.append(&self.new_add_button());
        header
    }

    fn new_add_button(&self) -> gtk::Button {
        let add = gtk::Button::with_mnemonic(&gettext("_Add Network"));
        add.set_valign(gtk::Align::Center);
        add.connect_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| {
                let step = Step::new("network.add", N_("Open Add Network"));
                step.run(|| page.add());
            }
        ));
        add
    }

    pub fn add(&self) {
        network_dialogs::add(self);
    }

    fn set_up_actions(&self) {
        let actions = gio::SimpleActionGroup::new();
        let add = |name: &str, react: fn(&Self, &NetworkState)| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            action.connect_activate(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, uuid| {
                    let uuid = uuid.and_then(glib::Variant::str).unwrap_or_default();
                    let mut networks = page.networks().into_iter();
                    if let Some(network) = networks.find(|network| network.uuid == uuid) {
                        react(&page, &network);
                    }
                }
            ));
            actions.add_action(&action);
        };
        add("settings", Self::open_settings);
        add("clone", |page, network| {
            let step = Step::new("network.open-clone", N_("Open Clone Network"));
            step.target(&network.name)
                .run(|| network_dialogs::clone(page, network));
        });
        add("start", Self::start);
        add("stop", Self::stop);
        add("restart", Self::restart);
        add("delete", Self::delete);
        self.insert_action_group("network", Some(&actions));
    }

    fn set_up_content(&self) {
        let imp = self.imp();
        let table = self.new_table();
        let scrolled = table.scrolled();
        let _ = imp.table.set(table);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        content.append(&self.new_header());
        content.append(&scrolled);
        let content = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&content)
            .build();
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.append(&content);
        page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        page.append(&self.new_users_part());
        let add = self.new_add_button();
        add.set_halign(gtk::Align::Center);
        add.set_css_classes(&["pill", "suggested-action"]);
        let empty = adw::StatusPage::builder()
            .icon_name("network-wired-symbolic")
            .title(gettext("No Virtual Networks"))
            .description(gettext(
                "A virtual network connects virtual machines with each other and the host.",
            ))
            .child(&add)
            .build();
        let frame = Frame::new(self.connection(), page.upcast_ref(), &empty);
        self.set_child(Some(&frame.root));
        let _ = imp.frame.set(frame);
    }

    /// The VMs of the selected network, at the bottom of the page.
    fn new_users_part(&self) -> gtk::Box {
        let imp = self.imp();
        let (title, list) = (&imp.users_title, &imp.users);
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.add_css_class("heading");
        list.set_selection_mode(gtk::SelectionMode::None);
        list.set_css_classes(&["boxed-list"]);
        list.set_valign(gtk::Align::Start);
        let label = gettext("Virtual machines that use the selected network");
        list.update_property(&[gtk::accessible::Property::Label(&label)]);
        // The shadow of the list needs some space.
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(2)
            .margin_bottom(4)
            .margin_start(24)
            .margin_end(24)
            .build();
        inner.append(list);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(USERS_HEIGHT)
            // Also there while the list scrolls.
            .margin_bottom(24)
            .child(&inner)
            .build();
        title.set_margin_top(12);
        title.set_margin_start(24);
        title.set_margin_end(24);
        let part = gtk::Box::new(gtk::Orientation::Vertical, 8);
        part.append(title);
        part.append(&scrolled);
        part
    }

    fn show_users(&self) {
        let imp = self.imp();
        let Some(network) = self.table().selected().map(|row| row.network) else {
            return;
        };
        let title = gettext("Virtual Machines on “{name}”").replace("{name}", &network.name);
        imp.users_title.set_label(&title);
        let users = vms_on(self.connection(), &network.name);
        if imp.users_shown.borrow().as_ref() == Some(&users) {
            return;
        }
        imp.users.remove_all();
        for (vm, runs) in &users {
            let tile = VcOsTile::default();
            tile.set_vm(vm);
            let name = text(&vm.display_name());
            name.set_hexpand(true);
            let state = short_text(&if *runs {
                gettext("Connected now")
            } else {
                gettext("Not running")
            });
            state.add_css_class("dimmed");
            let line = gtk::Box::builder()
                .spacing(12)
                .margin_top(8)
                .margin_bottom(8)
                .margin_start(12)
                .margin_end(12)
                .build();
            line.append(&tile);
            line.append(&name);
            line.append(&state);
            let row = gtk::ListBoxRow::builder()
                .child(&line)
                .activatable(false)
                .build();
            imp.users.append(&row);
        }
        if users.is_empty() {
            let empty = gtk::Label::builder()
                .label(gettext("No virtual machine uses this network"))
                .xalign(0.0)
                .margin_top(12)
                .margin_bottom(12)
                .margin_start(12)
                .margin_end(12)
                .css_classes(["dimmed"])
                .build();
            let row = gtk::ListBoxRow::builder()
                .child(&empty)
                .activatable(false)
                .build();
            imp.users.append(&row);
        }
        imp.users_shown.replace(Some(users));
    }

    /// Selects a new network as soon as the page knows it.
    pub fn show_next(&self, uuid: String) {
        self.imp().wanted.replace(Some(uuid));
        self.read();
    }

    fn new_table(&self) -> Table<Row> {
        let table: Table<Row> = Table::new(&gettext("Virtual networks"), |row| &row.network.uuid);
        let name = table.column(
            "name",
            &gettext("Name"),
            |cell, row| {
                cell.append(&dot(row.network.active));
                let name = text(&row.network.name);
                name.set_width_chars(if row.network.needs_restart { -1 } else { 12 });
                name.add_css_class("heading");
                cell.append(&name);
                if row.network.needs_restart {
                    let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
                    icon.add_css_class("warning");
                    let text = gettext("Some changes wait for a restart");
                    icon.set_tooltip_text(Some(&text));
                    icon.update_property(&[gtk::accessible::Property::Label(&text)]);
                    cell.append(&icon);
                }
            },
            |a, b| {
                let name = |row: &Row| row.network.name.to_lowercase();
                name(a).cmp(&name(b))
            },
        );
        name.set_expand(true);
        table.column(
            "mode",
            &gettext("Mode"),
            |cell, row| {
                let mode = row.network.definition.forward_mode();
                cell.append(&pill(&mode_name(mode.as_ref())));
            },
            |a, b| {
                let mode = |row: &Row| mode_name(row.network.definition.forward_mode().as_ref());
                mode(a).cmp(&mode(b))
            },
        );
        table.column(
            "device",
            &gettext("Device"),
            |cell, row| cell.append(&code(&device(&row.network.definition))),
            |a, b| device(&a.network.definition).cmp(&device(&b.network.definition)),
        );
        table.column(
            "subnet",
            &gettext("Subnet"),
            |cell, row| {
                let subnets = subnets(&row.network.definition);
                let first = subnets.first().map(ToString::to_string);
                let label = code(first.as_deref().unwrap_or("—"));
                if subnets.len() > 1 {
                    let all: Vec<_> = subnets.iter().map(ToString::to_string).collect();
                    label.set_tooltip_text(Some(&all.join("\n")));
                }
                cell.append(&label);
            },
            |a, b| {
                let all = |row: &Row| subnets(&row.network.definition);
                all(a).cmp(&all(b))
            },
        );
        table.column(
            "dhcp",
            &gettext("DHCP"),
            |cell, row| {
                let label = if has_dhcp(&row.network.definition) {
                    gettext("On")
                } else {
                    gettext("Off")
                };
                cell.append(&short_text(&label));
            },
            |a, b| {
                let is_off = |row: &Row| !has_dhcp(&row.network.definition);
                is_off(a).cmp(&is_off(b))
            },
        );
        table.column(
            "autostart",
            &gettext("Autostart"),
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |cell, row| page.fill_autostart(cell, row)
            ),
            |a, b| b.network.autostart.cmp(&a.network.autostart),
        );
        table.menu_column(
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |cell, row| page.fill_buttons(cell, row)
            ),
            menu,
        );
        table.connect_activated(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |row| page.open_settings(&row.network)
        ));
        table.connect_selected(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move || page.show_users()
        ));
        table.keep_columns("network-columns");
        table
    }

    fn fill_autostart(&self, cell: &gtk::Box, row: &Row) {
        let network = row.network.clone();
        let switch = gtk::Switch::builder()
            .active(network.autostart)
            .sensitive(network.persistent && !row.is_busy)
            .valign(gtk::Align::Center)
            .build();
        let name = gettext("Start “{name}” with the host").replace("{name}", &network.name);
        switch.set_tooltip_text(Some(&name));
        switch.update_property(&[gtk::accessible::Property::Label(&name)]);
        switch.connect_state_set(glib::clone!(
            #[weak(rename_to = page)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |switch, is_on| {
                let step = Step::new("network.autostart", N_("Change a network's autostart"));
                let step = step
                    .target(&network.name)
                    .answer(if is_on { "on" } else { "off" });
                let work = step.run(|| {
                    let uuid = &network.uuid;
                    let work = call(page.connection(), |it| {
                        it.set_network_autostart(uuid, is_on)
                    });
                    let heading = gettext("Could Not Change the Automatic Start");
                    page.run(&network, heading, work)
                });
                // The switch keeps its color until libvirt has answered.
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    switch,
                    async move {
                        let is_done = work.await.unwrap_or(false);
                        switch.set_state(is_on == is_done);
                        if !is_done {
                            switch.set_active(!is_on);
                        }
                    }
                ));
                glib::Propagation::Stop
            }
        ));
        cell.append(&switch);
    }

    fn fill_buttons(&self, cell: &gtk::Box, row: &Row) {
        let network = row.network.clone();
        if row.is_busy {
            cell.append(&adw::Spinner::new());
        } else {
            let (icon, name, action) = if network.active {
                let name = gettext("Stop “{name}”");
                (
                    "media-playback-stop-symbolic",
                    name,
                    Self::stop as fn(&_, &_),
                )
            } else {
                let name = gettext("Start “{name}”");
                (
                    "media-playback-start-symbolic",
                    name,
                    Self::start as fn(&_, &_),
                )
            };
            let button = icon_button(icon, &name.replace("{name}", &network.name));
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                #[strong]
                network,
                move |_| action(&page, &network)
            ));
            cell.append(&button);
        }
        let name = gettext("Settings of “{name}”").replace("{name}", &network.name);
        let settings = icon_button("emblem-system-symbolic", &name);
        settings.connect_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.open_settings(&network)
        ));
        cell.append(&settings);
    }

    pub fn open_settings(&self, network: &NetworkState) {
        let step = Step::new("network.settings", N_("Open the settings of a network"));
        step.target(&network.name).run(|| {
            let editor = VcNetworkEditor::open(self, network);
            self.imp().editor.set(Some(&editor));
        });
    }

    /// For a network that does not exist yet.
    pub fn open_new(&self, network: NetworkState) {
        let editor = VcNetworkEditor::open_new(self, network);
        self.imp().editor.set(Some(&editor));
    }

    /// Reads all networks again.
    pub fn read(&self) {
        let imp = self.imp();
        if !self.is_mapped() || self.connection().provider().is_none() {
            return;
        }
        if imp.is_reading.replace(true) {
            imp.read_again.set(true);
            return;
        }
        let networks = call(self.connection(), |libvirt| libvirt.networks());
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                let networks = networks.await;
                let imp = page.imp();
                imp.is_reading.set(false);
                page.show(networks);
                if imp.read_again.take() {
                    page.read();
                }
            }
        ));
    }

    fn show(&self, networks: Result<Vec<NetworkState>, VcError>) {
        let imp = self.imp();
        let count = networks.as_ref().map(Vec::len).map_err(Clone::clone);
        if let Ok(networks) = networks {
            imp.networks.replace(networks);
            self.show_rows();
        }
        let frame = imp.frame.get().expect("set by new()");
        frame.show(&gettext("Could Not Read the Networks"), &count);
    }

    fn show_rows(&self) {
        let imp = self.imp();
        let busy = imp.busy.borrow().clone();
        let rows: Vec<_> = self
            .networks()
            .into_iter()
            .map(|network| Row {
                is_busy: busy.contains(&network.uuid),
                network,
            })
            .collect();
        let count = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
        let text = ngettext("{n} network", "{n} networks", count(rows.len()));
        let all = text.replace("{n}", &rows.len().to_string());
        let running = rows.iter().filter(|row| row.network.active).count();
        let running = gettext("{n} running").replace("{n}", &running.to_string());
        imp.summary.set_label(&format!("{all} · {running}"));
        self.table().update(&rows);
        imp.wanted
            .borrow_mut()
            .take_if(|uuid| self.table().select(uuid));
        self.show_users();
        if let Some(editor) = self.editor() {
            let networks = imp.networks.borrow();
            let uuid = editor.state().uuid;
            editor.network_changed(networks.iter().find(|network| network.uuid == uuid));
        }
    }

    fn set_busy(&self, uuid: &str, is_busy: bool) {
        {
            let mut busy = self.imp().busy.borrow_mut();
            if is_busy {
                busy.insert(uuid.to_owned());
            } else {
                busy.remove(uuid);
            }
        }
        self.show_rows();
    }

    /// Waits for `work` on a network, and shows its error under `heading`. The
    /// result says whether it worked.
    pub fn run(
        &self,
        network: &NetworkState,
        heading: String,
        work: impl Future<Output = Result<(), VcError>> + 'static,
    ) -> glib::JoinHandle<bool> {
        let uuid = network.uuid.clone();
        self.set_busy(&uuid, true);
        steps::spawn(glib::clone!(
            #[strong(rename_to = page)]
            self,
            async move {
                let result = work.await;
                page.set_busy(&uuid, false);
                page.read();
                if let Err(error) = &result {
                    errors::show_with_heading(&page, &heading, error);
                }
                result.is_ok()
            }
        ))
    }

    fn start(&self, network: &NetworkState) {
        let step = Step::new("network.start", N_("Start a network"));
        step.target(&network.name).run(|| {
            let work = call(self.connection(), |it| it.start_network(&network.uuid));
            let heading = gettext("Could Not Start “{name}”");
            self.run(network, heading.replace("{name}", &network.name), work);
        });
    }

    fn stop(&self, network: &NetworkState) {
        let step = Step::new("network.stop", N_("Stop a network"));
        let stop = |page: &Self, network: &NetworkState| {
            let work = call(page.connection(), |it| it.stop_network(&network.uuid));
            let heading = gettext("Could Not Stop “{name}”");
            page.run(network, heading.replace("{name}", &network.name), work);
        };
        let text = if network.persistent {
            String::new()
        } else {
            gettext("It is a temporary network, so it will be gone after that.")
        };
        self.ask_if_used(
            network,
            step,
            &gettext("Stop “{name}”?"),
            &text,
            &gettext("_Stop"),
            stop,
        );
    }

    /// Also for a change that needs it.
    pub fn restart(&self, network: &NetworkState) {
        let step = Step::new("network.restart", N_("Restart a network"));
        let restart = |page: &Self, network: &NetworkState| {
            let work = call(page.connection(), |it| it.restart_network(&network.uuid));
            let heading = gettext("Could Not Restart “{name}”");
            page.run(network, heading.replace("{name}", &network.name), work);
        };
        self.ask_if_used(
            network,
            step,
            &gettext("Restart “{name}”?"),
            "",
            &gettext("_Restart"),
            restart,
        );
    }

    /// Asks before a network goes away that running VMs are connected to.
    fn ask_if_used(
        &self,
        network: &NetworkState,
        step: Step,
        heading: &str,
        more: &str,
        action: &str,
        react: fn(&Self, &NetworkState),
    ) {
        let step = step.target(&network.name);
        let running: Vec<VcVm> = vms_on(self.connection(), &network.name)
            .into_iter()
            .filter(|(_, runs)| *runs)
            .map(|(vm, _)| vm)
            .collect();
        let mut body = more.to_owned();
        if !running.is_empty() {
            let text = gettext(
                "{vms} will lose the connection to this network, and only get it back after being turned off and on again.",
            );
            body = format!("{} {body}", text.replace("{vms}", &names(&running)));
        }
        if body.is_empty() {
            step.run(|| react(self, network));
            return;
        }
        confirm(
            self,
            step,
            &heading.replace("{name}", &network.name),
            body.trim(),
            action,
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                #[strong]
                network,
                move || react(&page, &network)
            ),
        );
    }

    fn delete(&self, network: &NetworkState) {
        let users: Vec<VcVm> = vms_on(self.connection(), &network.name)
            .into_iter()
            .map(|(vm, _)| vm)
            .collect();
        let mut body = gettext("Its settings can't be brought back.");
        if !users.is_empty() {
            let text = gettextrs::ngettext(
                "{vms} uses it, and will not start until you choose another network for it.",
                "{vms} use it, and will not start until you choose another network for them.",
                u32::try_from(users.len()).unwrap_or(u32::MAX),
            );
            body = format!("{} {body}", text.replace("{vms}", &names(&users)));
        }
        let heading = gettext("Delete the Network “{name}”?").replace("{name}", &network.name);
        let step = Step::new("network.delete", N_("Delete a network"));
        confirm(
            self,
            step.target(&network.name),
            &heading,
            &body,
            &gettext("_Delete"),
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                #[strong]
                network,
                move || {
                    let work = call(page.connection(), |it| it.delete_network(&network.uuid));
                    let heading = gettext("Could Not Delete “{name}”");
                    let is_done =
                        page.run(&network, heading.replace("{name}", &network.name), work);
                    let name = network.name.clone();
                    glib::spawn_future_local(async move {
                        if is_done.await.unwrap_or(false) {
                            let text = gettext("The network “{name}” was deleted");
                            toast(&page, &text.replace("{name}", &name));
                        }
                    });
                }
            ),
        );
    }
}

fn menu(row: &Row) -> gio::Menu {
    let menu = gio::Menu::new();
    let (is_free, active) = (!row.is_busy, row.network.active);
    let sections = [
        vec![
            (gettext("S_ettings…"), "network.settings", true),
            (gettext("_Clone…"), "network.clone", true),
        ],
        vec![
            (gettext("_Start"), "network.start", is_free && !active),
            (gettext("S_top"), "network.stop", is_free && active),
            (gettext("_Restart"), "network.restart", is_free && active),
        ],
        vec![(gettext("_Delete…"), "network.delete", is_free)],
    ];
    for items in sections {
        let section = gio::Menu::new();
        for (label, action, fits) in items {
            let item = gio::MenuItem::new(Some(&label), None);
            // An action that does not exist is gray.
            let action = if fits { action } else { "network.none" };
            let target = row.network.uuid.to_variant();
            item.set_action_and_target_value(Some(action), Some(&target));
            section.append_item(&item);
        }
        menu.append_section(None, &section);
    }
    menu
}
