// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages of serial ports, parallel ports, text consoles and USB
//! redirection. All of them have the same choice of what is at the other end.

use std::rc::Rc;

use gettextrs::gettext;
use virtual_commando_libvirt::DomainEdit;
use virtual_commando_xml::{
    CharDevice, CharKind, DEFAULT_DEBUG_IOBASE, DeviceRef, Element, FIRMWARE_IOBASE, SerialModel,
};

use super::super::devices;
use super::form::{self, Form, Key, get, non_empty};
use super::{Page, VcHardwareEditor, help};

/// The port that new connections use.
const PORT: &str = "4555";

/// Like `form::set_to`, but the console that stands for a serial port follows.
fn set_to<T: ?Sized, W: Fn(&mut CharDevice<&mut Element>, &T) + 'static>(
    place: &DeviceRef,
    write: W,
) -> impl Fn(&mut DomainEdit, &T) + use<T, W> {
    let place = place.clone();
    move |edit, value| {
        if let Some(device) = edit.definition.device_mut(&place) {
            write(&mut CharDevice(device), value);
        }
        if place.tag == "serial" {
            edit.definition.fit_serial_console();
        }
    }
}

pub fn is_serial_console(edit: &DomainEdit, place: &DeviceRef) -> bool {
    let device = edit.definition.device(place).map(CharDevice);
    device.is_some_and(|device| device.is_serial_console()) && {
        let mut serials = edit.definition.serials();
        serials.next().is_some()
    }
}

pub fn port(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    if editor.read(|edit| is_serial_console(edit, place)) == Some(true) {
        form.group(
            "",
            &gettext("This is another name for the first serial port. libvirt adds it by itself."),
        );
        let kind = get(place, |device| CharDevice(device).kind());
        let row = form.info(&gettext("Connected to"), Key::None, move |editor| {
            let kind = editor.read(&kind).flatten();
            kind.map_or_else(String::new, |kind| devices::char_name(&kind))
        });
        form.button(&row, &gettext("Go to _Serial Port"), |editor| {
            editor.show_page(Page::Device(DeviceRef::new("serial", 0)));
        });
        return;
    }
    form.group("", "");
    if place.tag == "serial" {
        let row = form.choice(
            &gettext("Model"),
            help::serial_model,
            Key::Device(place.clone(), &["target@type"]),
            SerialModel::KNOWN.iter().cloned().map(Some).collect(),
            |model| {
                model
                    .as_ref()
                    .map_or_else(String::new, devices::serial_name)
            },
            // What a PC gets when nothing is set.
            get(place, |device| {
                let model = CharDevice(device).serial_model();
                Some(model.unwrap_or(SerialModel::Isa))
            }),
            set_to(place, |device, model: &Option<SerialModel>| {
                if let Some(model) = model {
                    device.set_serial_model(model);
                }
            }),
        );
        let (is_x86, has_usb) = editor
            .read(|edit| (edit.definition.is_x86(), edit.definition.has_usb()))
            .unwrap_or((true, true));
        let mut problems = std::collections::HashMap::new();
        if !is_x86 {
            let reason = gettext("only for PCs");
            problems.extend([(0, reason.clone()), (3, reason)]);
        }
        if !has_usb {
            problems.insert(2, gettext("needs a USB controller"));
        }
        form::grey_out(&row, problems);
        let iobase = form.choice(
            &gettext("Address in the guest"),
            |iobase: &String| help::debug_iobase(iobase),
            Key::Device(place.clone(), &["address@iobase"]),
            vec![FIRMWARE_IOBASE.to_owned(), DEFAULT_DEBUG_IOBASE.to_owned()],
            String::clone,
            get(place, |device| {
                let device = CharDevice(device);
                device.iobase().unwrap_or(DEFAULT_DEBUG_IOBASE).to_owned()
            }),
            set_to(place, |device, iobase: &String| device.set_iobase(iobase)),
        );
        let model = get(place, |device| CharDevice(device).serial_model());
        form.show_if(&iobase, move |edit| model(edit) == Some(SerialModel::Debug));
    }
    let kinds = vec![
        CharKind::Pty,
        CharKind::File,
        CharKind::Unix,
        CharKind::Tcp,
        CharKind::Dev,
        CharKind::Null,
    ];
    other_end(form, editor, place, kinds);
    if place.tag != "console" {
        form.info(&gettext("Number in the guest"), Key::None, {
            let port = get(place, |device| CharDevice(device).port());
            move |editor| {
                let port = editor.read(&port).flatten();
                port.map_or_else(|| gettext("Set when you apply"), |port| port.to_string())
            }
        });
    }
    log(form, place);
}

pub fn redirection(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    form.group(
        "",
        &gettext("Brings one USB device from another computer to the guest, for example from the one that shows the display. For more devices at the same time, add more of these."),
    );
    other_end(form, editor, place, vec![CharKind::Spice, CharKind::Tcp]);
}

fn other_end(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef, kinds: Vec<CharKind>) {
    let key = |paths| Key::Device(place.clone(), paths);
    let name = editor
        .read(|edit| edit.definition.name().unwrap_or_default().to_owned())
        .unwrap_or_default();
    // Port devices do not exist on every host.
    let port = if place.tag == "parallel" {
        "/dev/parport0"
    } else {
        "/dev/ttyS0"
    };
    let is_redirection = place.tag == "redirdev";
    let tag = place.tag.clone();
    let spice = kinds.iter().position(|kind| *kind == CharKind::Spice);
    let row = form.choice(
        &gettext("Connected to"),
        help::char_kind,
        key(&["@type"]),
        kinds.into_iter().map(Some).collect(),
        |kind| kind.as_ref().map_or_else(String::new, devices::char_name),
        get(place, |device| CharDevice(device).kind()),
        set_to(place, move |device, kind: &Option<CharKind>| {
            let Some(kind) = kind
                .as_ref()
                .filter(|kind| device.kind().as_ref() != Some(*kind))
            else {
                return;
            };
            device.set_kind(kind);
            match kind {
                CharKind::File => device.set_path(Some(&format!("/tmp/{name}-{tag}.log"))),
                CharKind::Unix => {
                    device.set_mode(Some("bind"));
                    device.set_path(Some(&format!("/tmp/{name}-{tag}.sock")));
                }
                CharKind::Tcp => {
                    device.set_mode(Some(if is_redirection { "connect" } else { "bind" }));
                    device.set_host(Some("127.0.0.1"));
                    device.set_service(Some(PORT));
                    device.set_protocol(Some("raw"));
                }
                CharKind::Dev => device.set_path(Some(port)),
                _ => {}
            }
        }),
    );
    let has_spice = editor.read(|edit| edit.definition.graphics_types().contains(&"spice"));
    if let Some(spice) = spice.filter(|_| has_spice == Some(false)) {
        let reason = gettext("needs a SPICE display");
        form::grey_out(&row, [(spice as u32, reason)].into());
    }

    let is = |wanted: &'static [CharKind]| {
        let kind = get(place, |device| CharDevice(device).kind());
        move |edit: &DomainEdit| kind(edit).is_some_and(|kind| wanted.contains(&kind))
    };
    let mode = form.choice(
        &gettext("Connection"),
        |mode: &String| help::char_mode(mode),
        key(&["source@mode"]),
        vec!["bind".to_owned(), "connect".to_owned()],
        |mode| mode_name(mode),
        get(place, |device| {
            // What libvirt does when nothing is set.
            CharDevice(device).mode().unwrap_or("connect").to_owned()
        }),
        set_to(place, |device, mode: &String| device.set_mode(Some(mode))),
    );
    form.show_if(&mode, is(&[CharKind::Unix, CharKind::Tcp]));
    let path = form.text(
        &gettext("Path on the host"),
        key(&["source@path"]),
        form::absolute_path,
        get(place, |device| {
            CharDevice(device).path().unwrap_or_default().to_owned()
        }),
        set_to(place, |device, path: &str| device.set_path(Some(path))),
    );
    form.show_if(
        &path,
        is(&[
            CharKind::File,
            CharKind::Unix,
            CharKind::Dev,
            CharKind::Pipe,
        ]),
    );
    let set_append = set_to(place, |device, on: &bool| {
        device.set_append(on.then_some(true));
    });
    let append = form.switch(
        &gettext("Keep the old contents"),
        &gettext("Otherwise, the file starts empty with every start"),
        key(&["source@append"]),
        get(place, |device| CharDevice(device).append() == Some(true)),
        move |edit, on| set_append(edit, &on),
    );
    form.show_if(&append, is(&[CharKind::File]));
    let host = form.text(
        &gettext("Computer or address"),
        key(&["source@host"]),
        form::not_empty,
        get(place, |device| {
            CharDevice(device).host().unwrap_or_default().to_owned()
        }),
        set_to(place, |device, host: &str| {
            device.set_host(Some(host.trim()))
        }),
    );
    form.show_if(&host, is(&[CharKind::Tcp]));
    let service = form.text(
        &gettext("Port"),
        key(&["source@service"]),
        form::port,
        get(place, |device| {
            CharDevice(device).service().unwrap_or_default().to_owned()
        }),
        set_to(place, |device, port: &str| device.set_service(Some(port))),
    );
    form.show_if(&service, is(&[CharKind::Tcp]));
    if !is_redirection {
        let set_telnet = set_to(place, |device, on: &bool| {
            device.set_protocol(Some(if *on { "telnet" } else { "raw" }));
        });
        let telnet = form.switch(
            "Telnet",
            &gettext("For programs that use the Telnet protocol. Nothing is encrypted."),
            key(&["protocol"]),
            get(place, |device| {
                CharDevice(device).protocol() == Some("telnet")
            }),
            move |edit, on| set_telnet(edit, &on),
        );
        form.show_if(&telnet, is(&[CharKind::Tcp]));
    }
}

/// Who makes the connection.
pub fn mode_name(mode: &str) -> String {
    match mode {
        "bind" => gettext("Wait for one"),
        "connect" => gettext("Make one"),
        other => other.to_owned(),
    }
}

fn log(form: &Rc<Form>, place: &DeviceRef) {
    let key = |paths| Key::Device(place.clone(), paths);
    form.advanced();
    form.text(
        &gettext("Also write to this file (empty for none)"),
        key(&["log@file"]),
        form::empty_or_path,
        get(place, |device| {
            CharDevice(device).log().unwrap_or_default().to_owned()
        }),
        set_to(place, |device, path: &str| {
            device.set_log(non_empty(path));
            if path.is_empty() {
                device.set_log_append(None);
            }
        }),
    );
    let set_append = set_to(place, |device, on: &bool| {
        device.set_log_append(Some(*on));
    });
    let append = form.switch(
        &gettext("Keep the old contents"),
        &gettext("Otherwise, the file starts empty with every start"),
        key(&["log@append"]),
        // The default of virtlogd.
        get(place, |device| {
            CharDevice(device).log_append() != Some(false)
        }),
        move |edit, on| set_append(edit, &on),
    );
    form.show_if(
        &append,
        get(place, |device| CharDevice(device).log().is_some()),
    );
}
