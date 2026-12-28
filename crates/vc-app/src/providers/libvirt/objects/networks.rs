// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Networks page (doc 03, section 3.8): a table of all virtual networks,
//! and the settings of the selected one below it.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use virtual_commando_core::VcError;
use virtual_commando_libvirt::{NetworkState, Subnet};
use virtual_commando_xml::{ForwardMode, NetworkDef};

use super::table::{Table, code, dot, icon_button, pill, short_text, text};
use super::{
    Frame, add_button, call, confirm, names, network_dialogs, stack_when_narrow, toast, vms_on,
};
use crate::errors;
use crate::library::{VcConnection, VcVm, watch};
use crate::logging::steps::{self, N_, Step};
use crate::widgets::while_mapped;

/// Everything but autostart has events.
const INTERVAL: Duration = Duration::from_secs(10);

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
        pub start: OnceCell<gtk::Button>,
        pub end: gtk::Box,
        pub actions: gio::SimpleActionGroup,
        pub networks: RefCell<Vec<NetworkState>>,
        /// The UUIDs of the networks that something is being done with.
        pub busy: RefCell<HashSet<String>>,
        /// A new network that gets selected when it is in the table.
        pub wanted: RefCell<Option<String>>,
        pub is_reading: Cell<bool>,
        /// Something changed while it was reading.
        pub read_again: Cell<bool>,
        pub(in super::super) details: OnceCell<super::super::network_details::Details>,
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
        page.set_up_header();
        page.set_up_content();
        watch(connection, "networks-changed", &page, Self::read);
        watch(connection, "changed", &page, Self::read);
        // Who uses a network can change.
        watch(connection, "vms-changed", &page, |page| {
            if page.is_mapped() {
                page.show_details();
            }
        });
        while_mapped(&page, INTERVAL, Self::read);
        page
    }

    pub fn connection(&self) -> &VcConnection {
        self.imp().connection.get().expect("set by new()")
    }

    pub fn start_widget(&self) -> gtk::Widget {
        let start = self.imp().start.get().expect("set by new()");
        start.clone().upcast()
    }

    pub fn end_widget(&self) -> gtk::Widget {
        self.imp().end.clone().upcast()
    }

    pub(super) fn table(&self) -> &Table<Row> {
        self.imp().table.get().expect("set by new()")
    }

    pub fn networks(&self) -> Vec<NetworkState> {
        self.imp().networks.borrow().clone()
    }

    pub fn network(&self) -> Option<NetworkState> {
        let selected = self.table().selected()?;
        let networks = self.imp().networks.borrow();
        networks.iter().find(|it| it.uuid == selected).cloned()
    }

    fn set_up_header(&self) {
        let imp = self.imp();
        let add = add_button(
            &gettext("_Add Network"),
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move || {
                    let step = Step::new("network.add", N_("Open Add Network"));
                    step.run(|| network_dialogs::add(&page));
                }
            ),
        );
        let _ = imp.start.set(add);
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(gettext("The selected network"))
            .menu_model(&menu())
            .build();
        imp.end.append(&more);
        // The button is in the header bar, which is not inside this page.
        imp.end.insert_action_group("network", Some(&imp.actions));
        self.insert_action_group("network", Some(&imp.actions));
    }

    fn set_up_actions(&self) {
        let add = |name: &str, react: fn(&Self, &NetworkState)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, _| {
                    if let Some(network) = page.network() {
                        react(&page, &network);
                    }
                }
            ));
            self.imp().actions.add_action(&action);
        };
        add("start", Self::start);
        add("stop", Self::stop);
        add("restart", Self::restart);
        add("delete", Self::delete);
    }

    fn update_actions(&self) {
        let network = self.network();
        let is_free = network
            .as_ref()
            .is_some_and(|network| !self.imp().busy.borrow().contains(&network.uuid));
        let active = network.is_some_and(|network| network.active);
        for (name, fits) in [
            ("start", !active),
            ("stop", active),
            ("restart", active),
            ("delete", true),
        ] {
            let action = self.imp().actions.lookup_action(name);
            if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
                action.set_enabled(is_free && fits);
            }
        }
    }

    fn set_up_content(&self) {
        let imp = self.imp();
        let table = self.new_table();
        let scrolled = table.scrolled();
        let _ = imp.table.set(table);
        let details = super::network_details::Details::new(self);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        content.append(&scrolled);
        content.append(&details.root);
        let content = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&content)
            .build();
        let content = stack_when_narrow(&content, &details.columns, 760);
        let _ = imp.details.set(details);
        let empty = adw::StatusPage::builder()
            .icon_name("network-wired-symbolic")
            .title(gettext("No Virtual Networks"))
            .description(gettext(
                "A virtual network connects virtual machines with each other and the host.",
            ))
            .build();
        let frame = Frame::new(self.connection(), content.upcast_ref(), &empty);
        self.set_child(Some(&frame.root));
        let _ = imp.frame.set(frame);
        self.update_actions();
    }

    fn new_table(&self) -> Table<Row> {
        let table: Table<Row> =
            Table::new(&gettext("Virtual networks"), true, |row| &row.network.uuid);
        let name = table.column(
            &gettext("Name"),
            |cell, row| {
                cell.append(&dot(row.network.active));
                let name = text(&row.network.name);
                name.set_width_chars(12);
                name.add_css_class("heading");
                cell.append(&name);
            },
            Some(|a, b| {
                let name = |row: &Row| row.network.name.to_lowercase();
                name(a).cmp(&name(b))
            }),
        );
        name.set_expand(true);
        table.column(
            &gettext("Mode"),
            |cell, row| {
                let mode = row.network.definition.forward_mode();
                cell.append(&pill(&mode_name(mode.as_ref())));
            },
            None,
        );
        table.column(
            &gettext("Device"),
            |cell, row| cell.append(&code(&device(&row.network.definition))),
            None,
        );
        table.column(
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
            None,
        );
        table.column(
            &gettext("DHCP"),
            |cell, row| {
                let mut addresses = row.network.definition.addresses();
                let has_dhcp = addresses.any(|address| !address.dhcp_ranges().is_empty());
                let label = if has_dhcp {
                    gettext("On")
                } else {
                    gettext("Off")
                };
                cell.append(&short_text(&label));
            },
            None,
        );
        table.column(
            &gettext("Autostart"),
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |cell, row| page.fill_autostart(cell, row)
            ),
            None,
        );
        let menus = table.menus();
        table.column(
            "",
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |cell, row| page.fill_buttons(cell, row, &menus)
            ),
            None,
        );
        table.connect_selected(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move || {
                page.update_actions();
                page.show_details();
            }
        ));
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

    fn fill_buttons(&self, cell: &gtk::Box, row: &Row, menus: &std::rc::Rc<Cell<u32>>) {
        let network = row.network.clone();
        cell.set_halign(gtk::Align::End);
        cell.set_spacing(0);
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
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(gettext("More"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .menu_model(&menu())
            .build();
        // The actions are about the selected network.
        more.connect_active_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |more| {
                if more.is_active() {
                    page.table().select(&network.uuid);
                }
            }
        ));
        Table::<Row>::guard_menu(menus, &more);
        cell.append(&more);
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
        self.table().update(&rows);
        let wanted = imp
            .wanted
            .borrow_mut()
            .take_if(|uuid| rows.iter().any(|row| row.network.uuid == *uuid));
        if let Some(uuid) = wanted {
            self.table().select(&uuid);
        }
        self.update_actions();
        self.show_details();
    }

    fn show_details(&self) {
        if let Some(details) = self.imp().details.get() {
            details.show(self, self.network().as_ref());
        }
    }

    /// Selects a new network as soon as the page knows it.
    pub fn show_next(&self, uuid: String) {
        self.imp().wanted.replace(Some(uuid));
        self.read();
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

    /// Stores another definition of `network`.
    pub fn change(
        &self,
        network: &NetworkState,
        step: Step,
        new: NetworkDef,
    ) -> glib::JoinHandle<bool> {
        step.target(&network.name).run(|| {
            let old = network.definition.clone();
            let work = call(self.connection(), |it| {
                it.change_network(&network.uuid, old, new)
            });
            let heading = gettext("Could Not Change “{name}”");
            self.run(network, heading.replace("{name}", &network.name), work)
        })
    }
}

fn menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let state = gio::Menu::new();
    for (label, action) in [
        (gettext("_Start"), "network.start"),
        (gettext("S_top"), "network.stop"),
        (gettext("_Restart"), "network.restart"),
    ] {
        state.append(Some(&label), Some(action));
    }
    menu.append_section(None, &state);
    let other = gio::Menu::new();
    other.append(Some(&gettext("_Delete…")), Some("network.delete"));
    menu.append_section(None, &other);
    menu
}
