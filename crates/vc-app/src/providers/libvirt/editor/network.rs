// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The page of a network card.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::GuestAddresses;
use virtual_commando_libvirt::HostOptions;
use virtual_commando_xml::{
    DeviceRef, Element, ForwardMode, Interface, NicModel, NicSource, UserBackend, is_valid_mac,
    random_mac,
};

use super::super::devices;
use super::VcHardwareEditor;
use super::form::{self, Form, Key, get, or_default, set, set_to};
use super::help;
use crate::logging::steps;
use crate::widgets::{ADDRESS_INTERVAL, address_title, while_mapped};

/// The connections that most people want, as in other apps for VMs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Nat,
    Bridged,
    HostOnly,
    User,
    Custom,
}

impl Preset {
    pub const ALL: [Self; 5] = [
        Self::Nat,
        Self::Bridged,
        Self::HostOnly,
        Self::User,
        Self::Custom,
    ];

    pub fn name(self) -> String {
        match self {
            Self::Nat => gettext("NAT"),
            Self::Bridged => gettext("Bridged"),
            Self::HostOnly => gettext("Host-only"),
            Self::User => gettext("User mode"),
            Self::Custom => gettext("Custom"),
        }
    }

    pub fn help(self) -> String {
        match self {
            Self::Nat => gettext("Reaches other computers through the host's address"),
            Self::Bridged => gettext("Is a computer of its own in the host's network"),
            Self::HostOnly => gettext("Only reaches the host and other virtual machines"),
            Self::User => gettext("Isolated NAT network that runs in userspace"),
            Self::Custom => gettext("Any network or bridge of the host"),
        }
    }

    pub fn of(source: &NicSource, host: &HostOptions) -> Self {
        match source {
            NicSource::User(_) => Self::User,
            NicSource::Bridge(name) if host.bridges.contains(name) => Self::Bridged,
            NicSource::Network(name) => {
                let network = host.networks.iter().find(|network| network.name == *name);
                match network.map(|network| &network.mode) {
                    Some(None) => Self::HostOnly,
                    Some(Some(ForwardMode::Nat)) => Self::Nat,
                    Some(Some(ForwardMode::Bridge)) => Self::Bridged,
                    _ => Self::Custom,
                }
            }
            NicSource::Bridge(_) | NicSource::Other(_) => Self::Custom,
        }
    }

    pub fn sources(self, host: &HostOptions) -> Vec<NicSource> {
        if self == Self::User {
            let mut backends = host
                .capabilities
                .as_ref()
                .map(|host| host.user_backends())
                .unwrap_or_default();
            // It is part of QEMU, so libvirt before 9.2 does not tell.
            if backends.is_empty() {
                backends.push(UserBackend::Slirp);
            }
            return backends.into_iter().map(NicSource::User).collect();
        }
        let networks = host.networks.iter();
        let networks = networks.map(|network| NicSource::Network(network.name.clone()));
        let bridges = host.bridges.iter().cloned().map(NicSource::Bridge);
        networks
            .chain(bridges)
            .filter(|source| self == Self::Custom || Self::of(source, host) == self)
            .collect()
    }

    /// The best of its sources: one that runs, and the one that every host has
    /// before others.
    pub fn first(self, host: &HostOptions) -> Option<NicSource> {
        let rank = |source: &NicSource| {
            let NicSource::Network(name) = source else {
                return 0;
            };
            let runs = host.networks.iter().any(|it| it.name == *name && it.active);
            match (runs, name.as_str()) {
                (true, "default") => 0,
                (true, _) => 1,
                (false, _) => 2,
            }
        };
        self.sources(host).into_iter().min_by_key(rank)
    }
}

/// Such as "NAT: default".
pub fn network_label(source: &NicSource, host: &HostOptions) -> String {
    let (kind, name) = match source {
        NicSource::Network(name) => {
            let network = host.networks.iter().find(|network| network.name == *name);
            let Some(network) = network else {
                return name.clone();
            };
            let kind = match &network.mode {
                None => gettext("Host-only"),
                Some(ForwardMode::Nat) => gettext("NAT"),
                Some(ForwardMode::Bridge) => gettext("Bridged"),
                Some(ForwardMode::Route) => gettext("Routed"),
                Some(ForwardMode::Open) => gettext("Open"),
                Some(other) => other.to_string(),
            };
            (kind, name)
        }
        NicSource::Bridge(name) => (gettext("Bridge"), name),
        source => return devices::network_name(source),
    };
    // Translators: a kind of network and its name, such as "NAT: default"
    gettext("{type}: {name}")
        .replace("{type}", &kind)
        .replace("{name}", name)
}

/// Its text is grey, because only the guest can change it.
fn address(form: &Rc<Form>, place: &DeviceRef) {
    let known: Rc<RefCell<Option<GuestAddresses>>> = Rc::default();
    let row = form.info(&gettext("IP address"), Key::None, {
        let known = Rc::clone(&known);
        move |editor| match &*known.borrow() {
            Some(known) => {
                let all: Vec<_> = known.addresses.iter().map(ToString::to_string).collect();
                all.join(", ")
            }
            None if editor.is_running() => {
                gettext("Not known. The guest agent or a virtual network can tell it.")
            }
            None => gettext("Only known while the virtual machine runs"),
        }
    });
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text(gettext("Copy IP Address"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .visible(false)
        .build();
    copy.connect_clicked({
        let known = Rc::clone(&known);
        move |button| {
            if let Some(known) = &*known.borrow() {
                button.clipboard().set_text(&known.addresses[0].to_string());
            }
        }
    });
    row.add_suffix(&copy);
    let mac = get(place, |nic| Interface(nic).mac().map(str::to_owned));
    let mac = Rc::new(mac);
    let is_reading = Rc::new(Cell::new(false));
    let form = Rc::downgrade(form);
    while_mapped(&row, ADDRESS_INTERVAL, move |row| {
        let Some(editor) = form.upgrade().and_then(|form| form.editor().upgrade()) else {
            return;
        };
        // A guest agent that hangs takes a while to give up on.
        if is_reading.replace(true) {
            return;
        }
        let mac = editor.read(&*mac).flatten();
        steps::spawn(glib::clone!(
            #[weak]
            row,
            #[weak]
            copy,
            #[strong]
            form,
            #[strong]
            known,
            #[strong]
            is_reading,
            async move {
                let found = match mac {
                    Some(mac) if editor.is_running() => editor.card_addresses(&mac).await,
                    _ => None,
                };
                is_reading.set(false);
                row.set_title(&found.as_ref().map_or_else(
                    || gettext("IP address"),
                    |found| address_title(found.source),
                ));
                copy.set_visible(found.is_some());
                known.replace(found);
                if let Some(form) = form.upgrade() {
                    form.sync(&editor);
                }
            }
        ));
    });
}

/// What a new network card is connected to.
fn default_source(editor: &VcHardwareEditor) -> NicSource {
    let host = editor.options();
    [Preset::Nat, Preset::Bridged, Preset::User]
        .into_iter()
        .flat_map(|preset| preset.sources(&host))
        .next()
        .unwrap_or(NicSource::User(UserBackend::Slirp))
}

pub fn new_device(editor: &VcHardwareEditor) -> Element {
    let used = editor.read(|edit| edit.definition.interfaces().find_map(|nic| nic.model()));
    let model = used.flatten().unwrap_or(NicModel::Virtio);
    Interface::new(&default_source(editor), model).0
}

pub fn interface(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    const SOURCE: &[&str] = &["@type", "source", "backend"];
    let host = Rc::new(editor.options().clone());
    let key = |paths| Key::Device(place.clone(), paths);
    let source = get(place, |nic| Some(Interface(nic).source()));

    // Custom can point at the same network as another preset.
    let wants_custom = Rc::new(Cell::new(false));
    let preset = {
        let (host, wants_custom) = (Rc::clone(&host), Rc::clone(&wants_custom));
        move |edit: &_| match source(edit) {
            Some(source) if !wants_custom.get() => Preset::of(&source, &host),
            _ => Preset::Custom,
        }
    };
    let presets = Preset::ALL;
    // Custom can also name a bridge that is not there yet.
    let is_missing = |preset: Preset| preset != Preset::Custom && preset.sources(&host).is_empty();
    let no_bridge = is_missing(Preset::Bridged);
    form.group(
        "",
        &if no_bridge {
            gettext("To be a computer of its own in the host's network, a virtual machine needs a network bridge on the host. This host has none.")
        } else {
            String::new()
        },
    );
    let connection = form.choice(
        &gettext("Connection"),
        |preset| preset.help(),
        key(&["@type"]),
        presets.to_vec(),
        |preset| preset.name(),
        preset.clone(),
        {
            let (host, place) = (Rc::clone(&host), place.clone());
            let wants_custom = Rc::clone(&wants_custom);
            move |edit, preset| {
                wants_custom.set(*preset == Preset::Custom);
                let first = preset.sources(&host).into_iter().next();
                if let (false, Some(first), Some(nic)) = (
                    *preset == Preset::Custom,
                    first,
                    edit.definition.device_mut(&place),
                ) {
                    let mut nic = Interface(nic);
                    if Preset::of(&nic.source(), &host) != *preset {
                        nic.set_source(&first);
                    }
                }
            }
        },
    );
    let missing = (0..).zip(presets).filter(|(_, preset)| is_missing(*preset));
    let reason = gettext("none on this host");
    form::grey_out(
        &connection,
        missing
            .map(|(position, _)| (position, reason.clone()))
            .collect(),
    );

    for which in presets {
        let sources = which.sources(&host);
        let least = if which == Preset::User { 2 } else { 1 };
        if which != Preset::Custom && sources.len() < least {
            continue;
        }
        let labels = Rc::clone(&host);
        let row = form.choice(
            &match which {
                Preset::User => gettext("Program"),
                _ => gettext("Network"),
            },
            help::network,
            key(SOURCE),
            sources.into_iter().map(Some).collect(),
            move |source: &Option<NicSource>| {
                let Some(source) = source else {
                    return String::new();
                };
                let is_off = matches!(source, NicSource::Network(name)
                    if labels.networks.iter().any(|network| network.name == *name && !network.active));
                devices::join(vec![
                    Some(match source {
                        NicSource::User(UserBackend::Slirp) => "slirp".into(),
                        NicSource::User(backend) => backend.to_string(),
                        source => network_label(source, &labels),
                    }),
                    is_off.then(|| gettext("not running")),
                ])
            },
            {
                let (host, first) = (Rc::clone(&host), which.sources(&host).into_iter().next());
                get(place, move |nic| {
                    let source = Interface(nic).source();
                    let fits = which == Preset::Custom || Preset::of(&source, &host) == which;
                    if fits { Some(source) } else { first.clone() }
                })
            },
            set_to(place, |nic, source: &Option<NicSource>| {
                if let Some(source) = source {
                    Interface(nic).set_source(source);
                }
            }),
        );
        let preset = preset.clone();
        form.show_if(&row, move |edit| preset(edit) == which);
    }
    let bridge = form.text(
        &gettext("Bridge name"),
        key(&["source@bridge"]),
        |_, text| {
            (text.is_empty() || text.contains([' ', '/']))
                .then(|| gettext("This is not a name of a bridge"))
        },
        get(place, |nic| match Interface(nic).source() {
            NicSource::Bridge(name) => name,
            _ => String::new(),
        }),
        set_to(place, |nic, name: &str| {
            Interface(nic).set_source(&NicSource::Bridge(name.into()));
        }),
    );
    form.show_if(&bridge, move |edit| preset(edit) == Preset::Custom);

    form.switch(
        &gettext("Cable connected"),
        &gettext("Works like the plug of a real network card"),
        key(&["link"]),
        get(place, |nic| Interface(nic).link_up()),
        set(place, |nic, up| Interface(nic).set_link_up(up)),
    );

    address(form, place);

    form.group("", "");
    form.choice(
        &gettext("Model"),
        help::nic,
        key(&["model"]),
        [
            NicModel::Virtio,
            NicModel::E1000e,
            NicModel::E1000,
            NicModel::Rtl8139,
            NicModel::Igb,
            NicModel::Vmxnet3,
        ]
        .into_iter()
        .map(Some)
        .collect(),
        |model| match model {
            Some(NicModel::Virtio) => "VirtIO".into(),
            other => or_default(other),
        },
        get(place, |nic| Interface(nic).model()),
        set_to(place, |nic, model: &Option<NicModel>| {
            Interface(nic).set_model(model.clone());
        }),
    );
    let mac = form.text(
        &gettext("MAC address"),
        key(&["mac"]),
        |_, text| (!is_valid_mac(text)).then(|| gettext("It has to look like 52:54:00:12:34:56")),
        get(place, |nic| {
            Interface(nic).mac().unwrap_or_default().to_owned()
        }),
        set_to(place, |nic, mac: &str| Interface(nic).set_mac(Some(mac))),
    );
    let weak = mac.downgrade();
    let generate = form.button(&mac, &gettext("_Generate"), move |_| {
        // Through the row, so that it also forgets a wrong address.
        if let Some(mac) = weak.upgrade() {
            mac.set_text(&random_mac());
        }
    });
    generate.add_css_class("flat");
}

#[cfg(test)]
mod tests {
    use virtual_commando_libvirt::NetworkOption;

    use super::*;

    #[test]
    fn presets_come_from_the_networks_of_the_host() {
        let network = |name: &str, mode| NetworkOption {
            name: name.into(),
            mode,
            active: true,
        };
        let host = HostOptions {
            networks: vec![
                network("default", Some(ForwardMode::Nat)),
                network("lab", None),
                network("routed", Some(ForwardMode::Route)),
            ],
            bridges: vec!["br0".into()],
            ..Default::default()
        };
        let of = |source| Preset::of(&source, &host);
        assert_eq!(of(NicSource::Network("default".into())), Preset::Nat);
        assert_eq!(of(NicSource::Network("lab".into())), Preset::HostOnly);
        assert_eq!(of(NicSource::Network("routed".into())), Preset::Custom);
        assert_eq!(of(NicSource::Network("gone".into())), Preset::Custom);
        assert_eq!(of(NicSource::Bridge("br0".into())), Preset::Bridged);
        assert_eq!(of(NicSource::User(UserBackend::Passt)), Preset::User);
        assert_eq!(Preset::Custom.sources(&host).len(), 4);
        let label = |source| network_label(&source, &host);
        assert_eq!(label(NicSource::Network("default".into())), "NAT: default");
        assert_eq!(label(NicSource::Network("lab".into())), "Host-only: lab");
        assert_eq!(label(NicSource::Network("routed".into())), "Routed: routed");
        assert_eq!(label(NicSource::Network("gone".into())), "gone");
        assert_eq!(label(NicSource::Bridge("br0".into())), "Bridge: br0");
        assert_eq!(
            Preset::User.sources(&host),
            [NicSource::User(UserBackend::Slirp)]
        );
    }
}
