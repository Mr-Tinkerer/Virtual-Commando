// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages of all devices but disks and network cards.

use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::ConsoleKind;
use virtual_commando_libvirt::DomainEdit;
use virtual_commando_xml::{
    AccessMode, AppData, Channel, Controller, DeviceRef, DomainDef, Filesystem, FilesystemDriver,
    Graphics, GraphicsType, HostDevice, HostGraphicsCard, HostUsbDevice, PCR_BANKS, Rng,
    RngBackend, Tpm, TpmBackend, TpmModel, TpmStorage, TpmVersion, USB3_PORTS, UsbDevice,
    VNC_PASSWORD,
};

use super::super::devices;
use super::form::{self, Form, Key, get, or_default, set, set_to};
use super::help;
use super::{VcHardwareEditor, controller};
use crate::console::backend;
use crate::logging::steps;

pub fn device(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    if place.tag == "graphics" {
        console_type(form, editor);
        form.group(&gettext("This Display"), "");
        return graphics(form, editor, place);
    }
    form.group("", "");
    match place.tag.as_str() {
        "tpm" => tpm(form, editor, place),
        "rng" => rng(form, editor, place),
        "channel" => channel(form, place),
        "filesystem" => filesystem(form, editor, place),
        "controller" if is_usb_controller(editor, place) => usb_controller(form, place),
        "controller" => controller::page(form, editor, place),
        "hostdev" if is_usb(editor, place) => usb(form, editor, place),
        _ => generic(form, editor, place),
    }
}

fn is_usb_controller(editor: &VcHardwareEditor, place: &DeviceRef) -> bool {
    let is_usb = |edit: &DomainEdit| {
        edit.definition
            .device(place)
            .map(|c| Controller(c).is_usb())
    };
    editor.read(is_usb).flatten().unwrap_or(false)
}

fn usb_controller(form: &Rc<Form>, place: &DeviceRef) {
    let key = |paths| Key::Device(place.clone(), paths);
    form.choice(
        &gettext("Model"),
        help::usb_model,
        key(&["@model"]),
        vec![Some("qemu-xhci".into()), Some("ich9-ehci1".into()), None],
        |model: &Option<String>| devices::usb_model_name(model.as_deref()),
        get(place, |controller| {
            Controller(controller).model().map(str::to_owned)
        }),
        {
            let place = place.clone();
            move |edit, model| {
                edit.definition.set_usb_model(&place, model.as_deref());
            }
        },
    );
    let ports = form.number(
        &gettext("Ports"),
        &gettext("How many devices it has room for"),
        key(&["@ports"]),
        (1, USB3_PORTS.into(), 1),
        // QEMU has 4 when nothing is set.
        get(place, |controller| {
            Controller(controller).ports().unwrap_or(4).into()
        }),
        {
            let place = place.clone();
            move |edit, ports| edit.definition.set_usb_ports(&place, ports as u32)
        },
    );
    form.show_if(
        &ports,
        get(place, |controller| Controller(controller).is_usb3()),
    );
    form.info(&gettext("Index"), Key::None, {
        let index = get(place, |controller| Controller(controller).index());
        move |editor| {
            let index = editor.read(&index).flatten();
            index.map_or_else(String::new, |index| index.to_string())
        }
    });
}

fn is_usb(editor: &VcHardwareEditor, place: &DeviceRef) -> bool {
    editor
        .read(|edit| {
            let device = edit.definition.device(place).map(HostDevice);
            device.is_some_and(|device| device.usb().is_some())
        })
        .unwrap_or(false)
}

/// The console that the user chose for the VM, if it is not the app's default.
pub fn console(domain: &DomainDef) -> Option<ConsoleKind> {
    match domain.app_data().console.as_deref() {
        Some(AppData::SPICE) => Some(ConsoleKind::Spice),
        Some(AppData::LIBMKS) => Some(ConsoleKind::DBus),
        _ => None,
    }
}

pub fn console_name(kind: &Option<ConsoleKind>) -> String {
    match kind {
        None => gettext("App default"),
        Some(ConsoleKind::DBus) => gettext("Fast · libmks (Beta)"),
        Some(_) => gettext("Compatible (SPICE)"),
    }
}

/// Which console shows the VM. The display that it needs comes with it, and
/// the other one stays, so that the user can go back at once.
fn console_type(form: &Rc<Form>, editor: &VcHardwareEditor) {
    form.group(&gettext("Console"), "");
    let connection = editor.vm().connection();
    let is_local = connection.is_some_and(|connection| connection.is_local());
    let has_gl = editor
        .read(|edit| edit.definition.has_gl())
        .unwrap_or_default();
    let help = move |kind: &Option<ConsoleKind>| match kind {
        _ if !is_local => {
            gettext("Virtual machines on other computers always use Compatible (SPICE)")
        }
        None => gettext("{console}, as set in Preferences › Console")
            .replace("{console}", &console_name(&Some(backend::app_default()))),
        Some(ConsoleKind::DBus) if has_gl => gettext(
            "The best performance, but still in beta. With OpenGL, a virtual machine can only have one display, so this one changes its type.",
        ),
        Some(ConsoleKind::DBus) => gettext(
            "The best performance, but still in beta. The virtual machine gets a second display for it.",
        ),
        Some(_) => gettext("Stable, and works everywhere"),
    };
    let row = form.choice(
        &gettext("Console type"),
        help,
        Key::Console,
        vec![None, Some(ConsoleKind::Spice), Some(ConsoleKind::DBus)],
        console_name,
        |edit| console(&edit.definition),
        |edit, kind| {
            let mut data = edit.definition.app_data();
            let (name, graphics) = match kind {
                Some(ConsoleKind::DBus) => (Some(AppData::LIBMKS), Some(GraphicsType::DBus)),
                Some(_) => (Some(AppData::SPICE), Some(GraphicsType::Spice)),
                None => (None, None),
            };
            data.console = name.map(str::to_owned);
            edit.definition.set_app_data(&data);
            if let Some(graphics) = graphics {
                edit.definition.add_graphics_kind(&graphics);
            }
        },
    );
    let options = editor.options();
    let lacks_it = options.capabilities.as_ref().is_some_and(|host| {
        let types = host.graphics_types();
        !types.is_empty() && !types.contains(&"dbus")
    });
    let reason = if !backend::is_built_in() {
        Some(gettext("not in this build of the app"))
    } else if lacks_it {
        Some(gettext("QEMU on the host does not support it"))
    } else {
        None
    };
    if !is_local {
        row.set_sensitive(false);
    } else if let Some(reason) = reason {
        form::grey_out(&row, [(2, reason)].into());
    }
}

fn graphics(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    let key = |paths| Key::Device(place.clone(), paths);
    let options = editor.options();
    let host = options.capabilities.as_ref();
    let has = |kind: &GraphicsType| {
        host.is_none_or(|host| {
            let types = host.graphics_types();
            types.is_empty() || types.contains(&kind.as_str())
        })
    };
    let kind = || get(place, |graphics| Graphics(graphics).kind());
    let kinds = [GraphicsType::Spice, GraphicsType::DBus];
    let kinds: Vec<_> = kinds.into_iter().filter(has).map(Some).collect();
    let is_local = editor
        .vm()
        .connection()
        .is_some_and(|connection| connection.is_local());
    let dbus = kinds.iter().position(|kind| {
        // Nothing sends it over a network.
        *kind == Some(GraphicsType::DBus) && !is_local
    });
    let row = form.choice(
        &gettext("Display type"),
        help::graphics,
        key(&["@type"]),
        kinds,
        |kind| {
            kind.as_ref()
                .map_or_else(|| gettext("Default"), devices::graphics_name)
        },
        kind(),
        {
            let place = place.clone();
            move |edit, kind| {
                if let Some(kind) = kind {
                    edit.definition.set_graphics_kind(&place, kind);
                }
            }
        },
    );
    if let Some(dbus) = dbus {
        let reason = gettext("only on this computer");
        form::grey_out(&row, [(dbus as u32, reason)].into());
    }

    let is_server =
        |kind: &Option<GraphicsType>| matches!(kind, Some(GraphicsType::Spice | GraphicsType::Vnc));
    let listen = || {
        get(place, |graphics| {
            Graphics(graphics).listen_kind().to_owned()
        })
    };
    let listen_type = form.choice(
        &gettext("Listen type"),
        |kind: &String| help::listen(kind),
        key(&["listen@type"]),
        vec!["address".to_owned(), "none".to_owned()],
        |kind| match kind.as_str() {
            "address" => gettext("Address"),
            "none" => gettext("None"),
            other => other.to_owned(),
        },
        listen(),
        {
            let place = place.clone();
            move |edit, kind: &String| {
                if let Some(graphics) = edit.definition.device_mut(&place) {
                    Graphics(graphics).set_listen_kind(kind);
                }
                edit.definition.fit_acceleration();
            }
        },
    );
    let current = kind();
    form.show_if(&listen_type, move |edit| is_server(&current(edit)));

    let has_address = || {
        let (kind, listen) = (kind(), listen());
        move |edit: &DomainEdit| is_server(&kind(edit)) && listen(edit) == "address"
    };
    let hosts = Rc::new(editor.options().addresses.clone());
    let mut reaches = vec![Reach::Default, Reach::Localhost, Reach::All];
    // Without any, there is nothing to choose from.
    if !hosts.is_empty() {
        reaches.push(Reach::Interface);
    }
    let first = hosts.first().map(|host| host.address.to_string());
    let shown = first.clone().unwrap_or_default();
    let reach = || {
        get(place, |graphics| {
            Reach::of(Graphics(graphics).address().unwrap_or_default())
        })
    };
    let address = form.choice(
        &gettext("Address"),
        help::listen_address,
        key(&["@listen", "listen@address"]),
        reaches,
        |reach: &Reach| reach.name(),
        reach(),
        set_to(place, move |graphics, reach: &Reach| {
            let mut graphics = Graphics(graphics);
            match reach {
                Reach::Default => graphics.set_address(None),
                Reach::Localhost => graphics.set_address(Some("127.0.0.1")),
                Reach::All => graphics.set_address(Some("0.0.0.0")),
                Reach::Interface => {
                    let old = Reach::of(graphics.address().unwrap_or_default());
                    if old != Reach::Interface {
                        graphics.set_address(first.as_deref());
                    }
                }
            }
        }),
    );
    form.show_if(&address, has_address());
    let interface = form.choice(
        &gettext("Interface"),
        |_| {
            gettext("libvirt only remembers the address. When the interface gets another one, choose it again, or the virtual machine cannot start.")
        },
        key(&["@listen", "listen@address"]),
        hosts.iter().map(|host| host.address.to_string()).collect(),
        {
            let hosts = Rc::clone(&hosts);
            move |address: &String| {
                let known = hosts.iter().find(|host| host.address.to_string() == *address);
                known.map_or_else(
                    || address.clone(),
                    |host| format!("{}: {address}", host.interface),
                )
            }
        },
        // Another address would become one of the options.
        get(place, move |graphics| {
            let graphics = Graphics(graphics);
            let address = graphics.address().unwrap_or_default();
            match Reach::of(address) {
                Reach::Interface => address.to_owned(),
                _ => shown.clone(),
            }
        }),
        set_to(place, |graphics, address: &String| {
            Graphics(graphics).set_address(Some(address));
        }),
    );
    let (is_address, reach) = (has_address(), reach());
    form.show_if(&interface, move |edit| {
        is_address(edit) && reach(edit) == Reach::Interface
    });
    let auto = form.switch(
        &gettext("Automatic port"),
        &gettext("The first free one from 5900 on"),
        key(&["@autoport"]),
        get(place, |graphics| Graphics(graphics).fixed_port().is_none()),
        set(place, |graphics, is_auto: bool| {
            Graphics(graphics).set_fixed_port((!is_auto).then_some(5900));
        }),
    );
    form.show_if(&auto, has_address());
    let port = form.number(
        &gettext("Port"),
        &gettext("Every virtual machine needs its own"),
        key(&["@port"]),
        (5900, u16::MAX.into(), 1),
        get(place, |graphics| {
            Graphics(graphics).fixed_port().unwrap_or(5900).into()
        }),
        set(place, |graphics, port: u64| {
            Graphics(graphics).set_fixed_port(Some(port as u16));
        }),
    );
    let has_fixed = get(place, |graphics| Graphics(graphics).fixed_port().is_some());
    let address = has_address();
    form.show_if(&port, move |edit| address(edit) && has_fixed(edit));

    let password = form.password(
        &gettext("Password (empty for none)"),
        key(&["@passwd"]),
        {
            let kind = kind();
            move |edit, text| {
                // SPICE has a limit too.
                let max = match kind(edit) {
                    Some(GraphicsType::Vnc) => VNC_PASSWORD,
                    _ => 60,
                };
                (text.len() > max).then(|| {
                    gettext("It can have at most {n} characters").replace("{n}", &max.to_string())
                })
            }
        },
        get(place, |graphics| {
            Graphics(graphics).password().unwrap_or_default().to_owned()
        }),
        set_to(place, |graphics, password: &str| {
            let password = (!password.is_empty()).then_some(password);
            Graphics(graphics).set_password(password);
        }),
    );
    let current = kind();
    form.show_if(&password, move |edit| is_server(&current(edit)));

    let cards = Rc::new(editor.options().graphics_cards.clone());
    let preferred = preferred_card(&cards);
    let gl = form.switch(
        "OpenGL",
        "",
        key(&["gl"]),
        get(place, |graphics| Graphics(graphics).gl() == Some(true)),
        {
            let place = place.clone();
            move |edit, on| {
                if let Some(graphics) = edit.definition.device_mut(&place) {
                    if on {
                        let mut graphics = Graphics(graphics);
                        graphics.set_gl(Some(true));
                        graphics.set_gl_device(preferred.as_deref());
                    } else {
                        graphics.remove("gl");
                    }
                }
                edit.definition.fit_acceleration();
            }
        },
    );
    let mut nodes = vec![None];
    nodes.extend(cards.iter().map(|card| Some(card.node.clone())));
    let card = form.choice(
        &gettext("Host's graphics card"),
        {
            let cards = Rc::clone(&cards);
            move |node: &Option<String>| match node {
                None => gettext("libvirt takes the first one that it finds"),
                Some(node) if cards.iter().any(|it| it.node == *node && it.is_doubtful()) => {
                    gettext("With NVIDIA's own driver, the virtual machine may not start")
                }
                Some(_) => String::new(),
            }
        },
        key(&["gl@rendernode"]),
        nodes,
        move |node| match node {
            None => gettext("Automatic"),
            Some(node) => card_name(&cards, node),
        },
        get(place, |graphics| {
            Graphics(graphics).gl_device().map(str::to_owned)
        }),
        set_to(place, |graphics, node: &Option<String>| {
            Graphics(graphics).set_gl_device(node.as_deref());
        }),
    );
    form.show_if(
        &card,
        get(place, |graphics| Graphics(graphics).gl() == Some(true)),
    );
    let (weak, current, listen) = (gl.downgrade(), kind(), listen());
    form.on_update(move |editor| {
        let (Some(gl), Some(kind)) = (weak.upgrade(), editor.read(&current).flatten()) else {
            return;
        };
        let is_spice = kind == GraphicsType::Spice;
        gl.set_visible(is_spice || kind == GraphicsType::DBus);
        gl.set_subtitle(&if is_spice {
            gettext("Draws with the host's graphics card. Needs the listen type “None”.")
        } else {
            gettext("Draws with the host's graphics card")
        });
        // Turning it off always works.
        let is_private = !is_spice || editor.read(&listen).as_deref() == Some("none");
        gl.set_sensitive(is_private || gl.is_active());
    });
}

/// The card to draw with, if it is better not to let libvirt choose: it takes
/// any of them, also one that QEMU cannot use.
fn preferred_card(cards: &[HostGraphicsCard]) -> Option<String> {
    let has_doubtful = cards.iter().any(HostGraphicsCard::is_doubtful);
    let good = cards.iter().find(|card| !card.is_doubtful());
    good.filter(|_| has_doubtful).map(|card| card.node.clone())
}

fn card_name(cards: &[HostGraphicsCard], node: &str) -> String {
    let card = cards.iter().find(|card| card.node == node);
    let name = card.map_or("", |card| match card.product_name.as_str() {
        "" => &card.vendor_name,
        name => name,
    });
    match name {
        "" => node.to_owned(),
        _ => format!("{name} · {}", node.trim_start_matches("/dev/dri/")),
    }
}

/// Who can connect to a display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reach {
    #[default]
    Default,
    Localhost,
    All,
    Interface,
}

impl Reach {
    fn of(address: &str) -> Self {
        match address {
            "" => Self::Default,
            "127.0.0.1" => Self::Localhost,
            "0.0.0.0" => Self::All,
            _ => Self::Interface,
        }
    }

    fn name(self) -> String {
        match self {
            Self::Default => gettext("Hypervisor default"),
            Self::Localhost => gettext("Localhost only"),
            Self::All => gettext("All interfaces"),
            Self::Interface => gettext("Specific interface"),
        }
    }
}

/// What is behind a TPM, without its details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TpmKind {
    Emulated,
    Passthrough,
    External,
    Other,
}

impl TpmKind {
    fn of(backend: &TpmBackend) -> Self {
        match backend {
            TpmBackend::Emulator(_) => Self::Emulated,
            TpmBackend::Passthrough(_) => Self::Passthrough,
            TpmBackend::External(_) => Self::External,
            TpmBackend::Other(_) => Self::Other,
        }
    }

    fn name(self) -> String {
        match self {
            Self::Emulated => gettext("Emulated"),
            Self::Passthrough => gettext("The host's TPM"),
            Self::External => gettext("Another program"),
            Self::Other => gettext("Set by hand"),
        }
    }

    fn help(self) -> String {
        match self {
            Self::Emulated => gettext("Every virtual machine has its own, which QEMU emulates"),
            Self::Passthrough => {
                gettext("The real chip. Only one virtual machine can use it at a time.")
            }
            Self::External => gettext("A program on the host that you start yourself"),
            Self::Other => gettext("Set in the XML"),
        }
    }
}

/// The type of a TPM as its page calls it.
pub fn tpm_kind(backend: &TpmBackend) -> String {
    TpmKind::of(backend).name()
}

fn tpm(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    let key = |paths| Key::Device(place.clone(), paths);
    let options = editor.options();
    let host = options.capabilities.as_ref();
    let has = |name| {
        host.is_none_or(|host| {
            let backends = host.tpm_backends();
            backends.is_empty() || backends.contains(&name)
        })
    };
    let kinds = [
        ("emulator", TpmKind::Emulated),
        ("passthrough", TpmKind::Passthrough),
        ("external", TpmKind::External),
    ];
    let kind = |place| get(place, |tpm| Some(TpmKind::of(&Tpm(tpm).backend())));
    form.choice(
        &gettext("Type"),
        |kind| kind.map_or_else(String::new, TpmKind::help),
        key(&["backend@type"]),
        kinds
            .into_iter()
            .filter(|(name, _)| has(name))
            .map(|(_, kind)| Some(kind))
            .collect(),
        |kind| kind.map_or_else(String::new, TpmKind::name),
        kind(place),
        set_to(place, |tpm, kind: &Option<TpmKind>| {
            let mut tpm = Tpm(tpm);
            if *kind == Some(TpmKind::of(&tpm.backend())) {
                return;
            }
            let backend = match kind {
                Some(TpmKind::Emulated) => TpmBackend::Emulator(Some(TpmVersion::V2)),
                Some(TpmKind::Passthrough) => TpmBackend::Passthrough("/dev/tpm0".into()),
                Some(TpmKind::External) => TpmBackend::External("/run/swtpm.sock".into()),
                _ => return,
            };
            tpm.set_backend(&backend);
        }),
    );
    let mut versions = host.map(|host| host.tpm_versions()).unwrap_or_default();
    if versions.is_empty() {
        versions = TpmVersion::KNOWN.to_vec();
    }
    let version = form.choice(
        &gettext("Version"),
        help::tpm_version,
        key(&["backend@version"]),
        versions.into_iter().map(Some).collect(),
        or_default,
        get(place, |tpm| match Tpm(tpm).backend() {
            TpmBackend::Emulator(version) => version,
            _ => None,
        }),
        set_to(place, |tpm, version: &Option<TpmVersion>| {
            let mut tpm = Tpm(tpm);
            if TpmKind::of(&tpm.backend()) != TpmKind::Emulated {
                return;
            }
            tpm.set_backend(&TpmBackend::Emulator(version.clone()));
            // CRB came with 2.0.
            if *version == Some(TpmVersion::V1) && tpm.model() == Some(TpmModel::Crb) {
                tpm.set_model(Some(TpmModel::Tis));
            }
        }),
    );
    let is = |wanted| {
        let kind = kind(place);
        move |edit: &_| kind(edit) == Some(wanted)
    };
    form.show_if(&version, is(TpmKind::Emulated));
    let device = form.text(
        &gettext("Device"),
        key(&["backend/device"]),
        form::absolute_path,
        get(place, |tpm| match Tpm(tpm).backend() {
            TpmBackend::Passthrough(path) => path,
            _ => String::new(),
        }),
        set_to(place, |tpm, path: &str| {
            Tpm(tpm).set_backend(&TpmBackend::Passthrough(path.into()));
        }),
    );
    form.show_if(&device, is(TpmKind::Passthrough));
    let socket = form.text(
        &gettext("Socket"),
        key(&["backend/source"]),
        form::absolute_path,
        get(place, |tpm| match Tpm(tpm).backend() {
            TpmBackend::External(path) => path,
            _ => String::new(),
        }),
        set_to(place, |tpm, path: &str| {
            Tpm(tpm).set_backend(&TpmBackend::External(path.into()));
        }),
    );
    form.show_if(&socket, is(TpmKind::External));
    let mut models = host.map(|host| host.tpm_models()).unwrap_or_default();
    if models.is_empty() {
        models = vec![TpmModel::Crb, TpmModel::Tis];
    }
    form.choice(
        &gettext("Model"),
        help::tpm_model,
        key(&["@model"]),
        models.into_iter().map(Some).collect(),
        |model| match model {
            Some(TpmModel::Crb) => "CRB".into(),
            Some(TpmModel::Tis) => "TIS".into(),
            other => or_default(other),
        },
        get(place, |tpm| Tpm(tpm).model()),
        set_to(place, |tpm, model: &Option<TpmModel>| {
            Tpm(tpm).set_model(model.clone());
        }),
    );
    let advanced = form.advanced();
    form.show_if(&advanced, is(TpmKind::Emulated));
    emulated_tpm(form, editor, place);
}

/// What only swtpm can do.
fn emulated_tpm(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    let key = |paths| Key::Device(place.clone(), paths);
    form.switch(
        &gettext("Keep the data"),
        &gettext("Also when the virtual machine is removed from libvirt, for example with “virsh undefine”"),
        key(&["backend@persistent_state"]),
        get(place, |tpm| Tpm(tpm).persistent() == Some(true)),
        set(place, |tpm, on: bool| {
            Tpm(tpm).set_persistent(on.then_some(true));
        }),
    );
    let name = editor
        .read(|edit| edit.definition.name().unwrap_or_default().to_owned())
        .unwrap_or_default();
    form.choice(
        &gettext("Store the data in"),
        |kind: &String| help::tpm_storage(kind),
        key(&["backend/source@type"]),
        ["", "dir", "file"].map(str::to_owned).to_vec(),
        |kind| match kind.as_str() {
            "dir" => gettext("Another folder"),
            "file" => gettext("A file"),
            _ => gettext("libvirt's folder"),
        },
        get(place, |tpm| {
            let kind = match Tpm(tpm).storage() {
                Some(TpmStorage::Folder(_)) => "dir",
                Some(TpmStorage::File(_)) => "file",
                None => "",
            };
            kind.to_owned()
        }),
        set_to(place, move |tpm, kind: &String| {
            let storage = match kind.as_str() {
                "dir" => TpmStorage::Folder(format!("/var/lib/libvirt/{name}-tpm")),
                "file" => TpmStorage::File(format!("/var/lib/libvirt/{name}.tpm")),
                _ => return Tpm(tpm).set_storage(None),
            };
            Tpm(tpm).set_storage(Some(&storage));
        }),
    );
    let is_folder = get(place, |tpm| {
        matches!(Tpm(tpm).storage(), Some(TpmStorage::Folder(_)))
    });
    let path = form.text(
        &gettext("Path on the host"),
        key(&["backend/source@path"]),
        move |edit, text| {
            let is_own = text.rsplit('/').find(|part| !part.is_empty());
            let is_own = is_own.is_some_and(|name| name.to_lowercase().contains("tpm"));
            form::absolute_path(edit, text).or_else(|| {
                (is_folder(edit) && !is_own).then(|| {
                    gettext("The folder needs “tpm” in its name, because libvirt deletes it and everything in it together with the virtual machine")
                })
            })
        },
        get(place, |tpm| match Tpm(tpm).storage() {
            Some(TpmStorage::File(path) | TpmStorage::Folder(path)) => path,
            None => String::new(),
        }),
        set_to(place, |tpm, path: &str| {
            let mut tpm = Tpm(tpm);
            let storage = match tpm.storage() {
                Some(TpmStorage::File(_)) => TpmStorage::File(path.into()),
                Some(TpmStorage::Folder(_)) => TpmStorage::Folder(path.into()),
                None => return,
            };
            tpm.set_storage(Some(&storage));
        }),
    );
    form.show_if(&path, get(place, |tpm| Tpm(tpm).storage().is_some()));

    // The rest came with version 2.0, which is also the default.
    let is_new = Rc::new(get(place, |tpm| {
        let old = TpmBackend::Emulator(Some(TpmVersion::V1));
        Tpm(tpm).backend() != old
    }));
    for bank in PCR_BANKS {
        let row = form.switch(
            &gettext("PCR bank {name}").replace("{name}", &bank.replace("sha", "SHA-")),
            &help::pcr_bank(bank),
            key(match bank {
                "sha1" => &["backend/active_pcr_banks/sha1"],
                "sha256" => &["backend/active_pcr_banks/sha256"],
                "sha384" => &["backend/active_pcr_banks/sha384"],
                _ => &["backend/active_pcr_banks/sha512"],
            }),
            get(place, move |tpm| Tpm(tpm).has_pcr_bank(bank)),
            set(place, move |tpm, on: bool| Tpm(tpm).set_pcr_bank(bank, on)),
        );
        let is_new = Rc::clone(&is_new);
        form.show_if(&row, move |edit| is_new(edit));
    }
    let profile = form.choice(
        &gettext("Profile"),
        help::tpm_profile,
        key(&["backend/profile@source"]),
        vec![
            None,
            Some("default-v1".to_owned()),
            Some("null".to_owned()),
            Some("custom".to_owned()),
        ],
        |profile| match profile.as_deref() {
            None => gettext("Default"),
            Some("default-v1") => gettext("Everything"),
            Some("null") => gettext("Compatible with old hosts"),
            Some("custom") => gettext("Custom"),
            Some(other) => other.to_owned(),
        },
        get(place, |tpm| Tpm(tpm).profile().map(str::to_owned)),
        set_to(place, |tpm, profile: &Option<String>| {
            Tpm(tpm).set_profile(profile.as_deref());
        }),
    );
    form.show_if(&profile, move |edit| is_new(edit));
    let disabled = form.choice(
        &gettext("Algorithms that the host has turned off"),
        help::tpm_disabled,
        key(&["backend/profile@removeDisabled"]),
        vec![None, Some("check".to_owned()), Some("fips-host".to_owned())],
        |value| match value.as_deref() {
            None => gettext("Keep them"),
            Some("check") => gettext("Leave them out"),
            Some("fips-host") => gettext("Leave out all that could be"),
            Some(other) => other.to_owned(),
        },
        get(place, |tpm| Tpm(tpm).remove_disabled().map(str::to_owned)),
        set_to(place, |tpm, value: &Option<String>| {
            Tpm(tpm).set_remove_disabled(value.as_deref());
        }),
    );
    form.show_if(
        &disabled,
        get(place, |tpm| {
            let tpm = Tpm(tpm);
            let profile = tpm.profile();
            profile.is_some_and(|profile| profile.starts_with("custom"))
        }),
    );
    form.number(
        &gettext("Details in the log"),
        &gettext("For finding problems. 0 turns them off, and 20 is a lot."),
        key(&["backend@debug"]),
        (0, 20, 1),
        get(place, |tpm| Tpm(tpm).debug().unwrap_or(0).into()),
        set(place, |tpm, level: u64| {
            Tpm(tpm).set_debug((level > 0).then_some(level as u32));
        }),
    );
}

fn rng(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    let key = |paths| Key::Device(place.clone(), paths);
    let options = editor.options();
    let host = options.capabilities.as_ref();
    let has = |name| {
        host.is_none_or(|host| {
            let backends = host.rng_backends();
            backends.is_empty() || backends.contains(&name)
        })
    };
    let egd = RngBackend::Egd {
        host: "127.0.0.1".into(),
        port: "708".into(),
    };
    let choices = [
        ("random", RngBackend::Random("/dev/urandom".into())),
        ("random", RngBackend::Random("/dev/random".into())),
        ("builtin", RngBackend::Builtin),
        ("egd", egd),
    ];
    let is_egd = get(place, |rng| {
        matches!(Rng(rng).backend(), RngBackend::Egd { .. })
    });
    form.choice(
        &gettext("Source"),
        help::rng,
        key(&["backend"]),
        choices
            .into_iter()
            .filter(|(name, _)| has(name))
            .map(|(_, backend)| Some(backend))
            .collect(),
        |backend| match backend {
            Some(RngBackend::Random(path)) => path.clone(),
            Some(RngBackend::Builtin) => gettext("Built into QEMU"),
            Some(RngBackend::Egd { .. }) => gettext("Another program (EGD)"),
            Some(RngBackend::Other(name)) => name.clone(),
            None => String::new(),
        },
        // Which program it is comes in the next rows.
        get(place, |rng| {
            Some(match Rng(rng).backend() {
                RngBackend::Egd { .. } => RngBackend::Egd {
                    host: "127.0.0.1".into(),
                    port: "708".into(),
                },
                other => other,
            })
        }),
        set_to(place, |rng, backend: &Option<RngBackend>| {
            let is_egd = |backend: &RngBackend| matches!(backend, RngBackend::Egd { .. });
            let mut rng = Rng(rng);
            if let Some(backend) = backend
                && !(is_egd(backend) && is_egd(&rng.backend()))
            {
                rng.set_backend(backend);
            }
        }),
    );
    let is_egd = Rc::new(is_egd);
    let host_row = form.text(
        &gettext("Computer"),
        key(&["backend/source@host"]),
        form::not_empty,
        get(place, |rng| match Rng(rng).backend() {
            RngBackend::Egd { host, .. } => host,
            _ => String::new(),
        }),
        set_to(place, |rng, new: &str| {
            let mut rng = Rng(rng);
            if let RngBackend::Egd { port, .. } = rng.backend() {
                let host = new.trim().to_owned();
                rng.set_backend(&RngBackend::Egd { host, port });
            }
        }),
    );
    let port_row = form.text(
        &gettext("Port"),
        key(&["backend/source@service"]),
        form::port,
        get(place, |rng| match Rng(rng).backend() {
            RngBackend::Egd { port, .. } => port,
            _ => String::new(),
        }),
        set_to(place, |rng, new: &str| {
            let mut rng = Rng(rng);
            if let RngBackend::Egd { host, .. } = rng.backend() {
                rng.set_backend(&RngBackend::Egd {
                    host,
                    port: new.into(),
                });
            }
        }),
    );
    for row in [host_row, port_row] {
        let is_egd = Rc::clone(&is_egd);
        form.show_if(&row, move |edit| is_egd(edit));
    }
    form.advanced();
    form.number(
        &gettext("Limit (bytes per period)"),
        &gettext("0 means no limit"),
        key(&["rate@bytes"]),
        (0, u32::MAX.into(), 1024),
        get(place, |rng| Rng(rng).rate_bytes().unwrap_or(0).into()),
        set(place, |rng, bytes: u64| {
            if bytes == 0 {
                rng.remove("rate");
            } else {
                Rng(rng).set_rate_bytes(Some(bytes as u32));
            }
        }),
    );
    let period = form.number(
        &gettext("Period (milliseconds)"),
        "",
        key(&["rate@period"]),
        (1, u32::MAX.into(), 100),
        get(place, |rng| Rng(rng).rate_period().unwrap_or(1000).into()),
        set(place, |rng, period: u64| {
            Rng(rng).set_rate_period(Some(period as u32));
        }),
    );
    let has_limit = get(place, |rng| Rng(rng).rate_bytes().is_some());
    form.show_if(&period, has_limit);
    let models = ["virtio", "virtio-transitional", "virtio-non-transitional"];
    form.choice(
        &gettext("Model"),
        help::virtio_model,
        key(&["@model"]),
        models.map(|model| Some(model.to_owned())).to_vec(),
        |model| {
            model
                .as_deref()
                .map_or_else(String::new, devices::controller_model)
        },
        get(place, |rng| Rng(rng).model().map(str::to_owned)),
        set_to(place, |rng, model: &Option<String>| {
            let mut rng = Rng(rng);
            if rng.model() != model.as_deref() {
                rng.set_model(model.as_deref());
                rng.element_mut().remove("address");
            }
        }),
    );
}

fn channel(form: &Rc<Form>, place: &DeviceRef) {
    let name = {
        let place = place.clone();
        move |editor: &VcHardwareEditor| {
            let name = editor.read(|edit| {
                let channel = edit.definition.device(&place)?;
                Channel(channel).name().map(str::to_owned)
            });
            name.flatten().unwrap_or_default()
        }
    };
    form.info(&gettext("Name"), Key::None, name.clone());
    let row = form.info(&gettext("What it is for"), Key::None, move |editor| {
        match name(editor).as_str() {
            "org.qemu.guest_agent.0" => gettext(
                "Lets the host shut the guest down cleanly, read its IP addresses and freeze its disks. The guest needs the package “qemu-guest-agent”.",
            ),
            "com.redhat.spice.0" => gettext(
                "Shares the clipboard and fits the screen to the window. The guest needs the package “spice-vdagent”.",
            ),
            _ => gettext("A line between the host and a program in the guest"),
        }
    });
    row.set_subtitle_lines(0);
}

fn filesystem(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    let key = |paths| Key::Device(place.clone(), paths);
    let folder = form.text(
        &gettext("Folder on the host"),
        key(&["source"]),
        form::absolute_path,
        get(place, |folder| {
            Filesystem(folder).source().unwrap_or_default().to_owned()
        }),
        set_to(place, |folder, path: &str| {
            Filesystem(folder).set_source(Some(path));
        }),
    );
    let is_local = editor
        .vm()
        .connection()
        .is_some_and(|connection| connection.is_local());
    if is_local {
        let weak = folder.downgrade();
        form.button(&folder, &gettext("_Browse…"), move |editor| {
            let (editor, weak) = (editor.clone(), weak.clone());
            steps::spawn(async move {
                let window = editor.root().and_downcast::<gtk::Window>();
                let dialog = gtk::FileDialog::builder()
                    .title(gettext("Choose a Folder"))
                    .build();
                let picked = dialog.select_folder_future(window.as_ref()).await;
                let path = picked.ok().and_then(|folder| folder.path());
                if let (Some(row), Some(path)) = (weak.upgrade(), path)
                    && let Some(path) = path.to_str()
                {
                    row.set_text(path);
                }
            });
        });
    }
    form.text(
        &gettext("Name in the guest"),
        key(&["target"]),
        form::not_empty,
        get(place, |folder| {
            Filesystem(folder).target().unwrap_or_default().to_owned()
        }),
        set_to(place, |folder, name: &str| {
            Filesystem(folder).set_target(Some(name));
        }),
    );
    let mount = form.info(&gettext("To use it in a Linux guest"), Key::None, {
        let place = place.clone();
        move |editor| {
            let command = editor.read(|edit| {
                let folder = Filesystem(edit.definition.device(&place)?);
                let name = folder.target().unwrap_or_default();
                Some(match folder.driver() {
                    FilesystemDriver::Virtiofs => format!("mount -t virtiofs {name} /mnt"),
                    _ => format!("mount -t 9p -o trans=virtio {name} /mnt"),
                })
            });
            command.flatten().unwrap_or_default()
        }
    });
    mount.add_css_class("monospace");
    form.switch(
        &gettext("Read-only"),
        "",
        key(&["readonly"]),
        get(place, |folder| Filesystem(folder).read_only()),
        set(place, |folder, on| Filesystem(folder).set_read_only(on)),
    );
    let mut drivers = editor
        .options()
        .capabilities
        .as_ref()
        .map(|host| host.filesystem_drivers())
        .unwrap_or_default();
    drivers.retain(|driver| !matches!(driver, FilesystemDriver::Other(_)));
    if drivers.is_empty() {
        drivers = FilesystemDriver::KNOWN.to_vec();
    }
    form.choice(
        &gettext("Method"),
        help::folder_driver,
        key(&["driver"]),
        drivers.into_iter().map(Some).collect(),
        |driver| match driver {
            Some(FilesystemDriver::Path) => "9p".into(),
            other => or_default(other),
        },
        get(place, |folder| Some(Filesystem(folder).driver())),
        {
            let place = place.clone();
            move |edit, driver| {
                let Some(driver) = driver else { return };
                if let Some(folder) = edit.definition.device_mut(&place) {
                    Filesystem(folder).set_driver(driver);
                }
                if *driver == FilesystemDriver::Virtiofs {
                    edit.definition.set_shared_memory(true);
                }
            }
        },
    );
    let access = form.choice(
        &gettext("Permissions"),
        help::access,
        key(&["@accessmode"]),
        vec![
            Some(AccessMode::Mapped),
            Some(AccessMode::Passthrough),
            Some(AccessMode::Squash),
        ],
        or_default,
        get(place, |folder| Filesystem(folder).access_mode()),
        set_to(place, |folder, mode: &Option<AccessMode>| {
            Filesystem(folder).set_access_mode(mode.clone());
        }),
    );
    let driver = get(place, |folder| Some(Filesystem(folder).driver()));
    form.show_if(&access, move |edit| {
        driver(edit) != Some(FilesystemDriver::Virtiofs)
    });
}

pub fn usb_label(host: &HostUsbDevice) -> String {
    let name = format!("{} {}", host.vendor_name, host.product_name);
    let id = devices::usb_name(&UsbDevice::Id {
        vendor: host.vendor,
        product: host.product,
    });
    match name.trim() {
        "" => id,
        name => format!("{name} ({id})"),
    }
}

fn usb(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    let hosts = Rc::new(editor.options().usb_devices.clone());
    let key = Key::Device(place.clone(), &["source"]);
    let replace = |place: &DeviceRef| {
        let place = place.clone();
        move |edit: &mut virtual_commando_libvirt::DomainEdit, usb: &UsbDevice| {
            let old = edit.definition.device(&place).map(HostDevice);
            if old
                .as_ref()
                .is_none_or(|old| old.usb().as_ref() == Some(usb))
            {
                return;
            }
            let order = old.and_then(|old| old.boot_order());
            let mut new = HostDevice::new_usb(usb);
            new.set_boot_order(order);
            edit.definition.replace_device(&place, new.0);
        }
    };
    let id = |host: &HostUsbDevice| UsbDevice::Id {
        vendor: host.vendor,
        product: host.product,
    };
    let address = |host: &HostUsbDevice| UsbDevice::Address {
        bus: host.bus,
        device: host.device,
    };
    let current = |place: &DeviceRef| get(place, |device| HostDevice(device).usb());

    let mut ids: Vec<_> = hosts.iter().map(id).map(Some).collect();
    ids.dedup();
    for (by_address, options) in [
        (false, ids),
        (true, hosts.iter().map(address).map(Some).collect()),
    ] {
        let labels = Rc::clone(&hosts);
        let replace = replace(place);
        let row = form.choice(
            &gettext("Device"),
            help::none,
            key.clone(),
            options,
            move |usb: &Option<UsbDevice>| {
                let Some(usb) = usb else {
                    return gettext("None");
                };
                let host = labels
                    .iter()
                    .find(|host| id(host) == *usb || address(host) == *usb);
                match (host, by_address) {
                    (Some(host), true) => {
                        format!("{} · {}", usb_label(host), devices::usb_name(usb))
                    }
                    (Some(host), false) => usb_label(host),
                    (None, _) => gettext("{device} (not plugged in)")
                        .replace("{device}", &devices::usb_name(usb)),
                }
            },
            current(place),
            move |edit, usb| {
                if let Some(usb) = usb {
                    replace(edit, usb);
                }
            },
        );
        let current = current(place);
        form.show_if(&row, move |edit| {
            matches!(current(edit), Some(UsbDevice::Address { .. })) == by_address
        });
    }
    let current = current(place);
    let get_mode = {
        let current = get(place, |device| HostDevice(device).usb());
        move |edit: &_| matches!(current(edit), Some(UsbDevice::Address { .. }))
    };
    let replace = replace(place);
    let row = form.switch(
        &gettext("Only at this port"),
        &gettext("Tells two equal devices apart, but only until it is plugged in again"),
        key,
        get_mode,
        move |edit, by_address| {
            let Some(usb) = current(edit) else { return };
            let host = hosts
                .iter()
                .find(|host| id(host) == usb || address(host) == usb);
            if let Some(host) = host {
                let new = if by_address { address(host) } else { id(host) };
                replace(edit, &new);
            }
        },
    );
    row.set_subtitle_lines(0);
}

/// Shows what there is to know about a device that has no form.
fn generic(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    let attributes = editor
        .read(|edit| {
            let device = edit.definition.device(place)?;
            let own = device.attributes();
            let own = own.map(|(name, value)| (name.to_owned(), value.to_owned()));
            let children = device
                .elements()
                .filter(|child| !matches!(child.name(), "address" | "alias"))
                .flat_map(|child| {
                    child.attributes().map(move |(name, value)| {
                        (format!("{} {name}", child.name()), value.to_owned())
                    })
                });
            Some(own.chain(children).collect::<Vec<_>>())
        })
        .flatten()
        .unwrap_or_default();
    for (name, value) in attributes {
        form.info(&name, Key::None, move |_| value.clone());
    }
    form.group(
        "",
        &gettext("There is no form for this device, but you can change it in the XML view."),
    );
    let button = adw::ButtonRow::builder()
        .title(gettext("_Open XML"))
        .use_underline(true)
        .build();
    button.connect_activated(glib::clone!(
        #[weak]
        editor,
        move |_| editor.show_xml_mode()
    ));
    form.add(&button);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_that_may_not_work_is_avoided() {
        let card = |node: &str, driver: &str, name: &str| HostGraphicsCard {
            node: format!("/dev/dri/{node}"),
            driver: driver.into(),
            vendor_name: "Vendor".into(),
            product_name: name.into(),
        };
        let nvidia = card("renderD128", "nvidia", "AD102");
        let intel = card("renderD129", "i915", "");
        let both = [nvidia.clone(), intel.clone()];
        assert_eq!(
            preferred_card(&both).as_deref(),
            Some("/dev/dri/renderD129")
        );
        // Nothing to choose between.
        assert_eq!(preferred_card(&[nvidia]), None);
        assert_eq!(preferred_card(&[intel]), None);

        let name = |node| card_name(&both, node);
        assert_eq!(name("/dev/dri/renderD128"), "AD102 · renderD128");
        assert_eq!(name("/dev/dri/renderD129"), "Vendor · renderD129");
        assert_eq!(name("/dev/dri/renderD130"), "/dev/dri/renderD130");
    }
}
