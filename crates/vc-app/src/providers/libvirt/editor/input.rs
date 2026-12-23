// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The page of a mouse, keyboard or tablet, and of what the host has of them.

use std::rc::Rc;

use gettextrs::gettext;
use virtual_commando_libvirt::DomainEdit;
use virtual_commando_xml::{DeviceRef, Input, InputBus, InputKind};

use super::super::devices;
use super::form::{self, Form, Key, get, non_empty, set, set_to};
use super::{VcHardwareEditor, help};

/// Whether the PC always has it. libvirt would add it again.
pub fn is_built_in(edit: &DomainEdit, place: &DeviceRef) -> bool {
    let input = edit.definition.device(place).map(Input);
    edit.definition.is_x86() && input.is_some_and(|input| input.bus() == Some(InputBus::Ps2))
}

pub fn page(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    form.group("", "");
    let key = |paths| Key::Device(place.clone(), paths);
    let is_fixed = editor.read(|edit| is_built_in(edit, place)) == Some(true);
    let kinds: Vec<_> = if is_fixed {
        Vec::new()
    } else {
        InputKind::KNOWN.iter().cloned().map(Some).collect()
    };
    form.choice(
        &gettext("Type"),
        help::input,
        key(&["@type"]),
        kinds,
        |kind| kind.as_ref().map_or_else(String::new, devices::input_name),
        get(place, |input| Input(input).kind()),
        set_to(place, |input, kind: &Option<InputKind>| {
            if let Some(kind) = kind {
                Input(input).set_kind(kind);
            }
        }),
    );

    let buses = if is_fixed {
        Vec::new()
    } else {
        vec![Some(InputBus::Usb), Some(InputBus::Virtio)]
    };
    let bus = form.choice(
        &gettext("Connection"),
        help::input_bus,
        key(&["@bus"]),
        buses,
        |bus| bus.as_ref().map_or_else(String::new, devices::input_bus),
        get(place, |input| Input(input).bus()),
        set_to(place, |input, bus: &Option<InputBus>| {
            if let Some(bus) = bus {
                Input(input).set_bus(bus);
            }
        }),
    );
    if !is_fixed && editor.read(|edit| edit.definition.has_usb()) == Some(false) {
        form::grey_out(&bus, [(0, gettext("needs a USB controller"))].into());
    }
    let is = |wanted: &'static [InputKind]| {
        let kind = get(place, |input| Input(input).kind());
        move |edit: &DomainEdit| kind(edit).is_some_and(|kind| wanted.contains(&kind))
    };
    form.show_if(
        &bus,
        is(&[InputKind::Tablet, InputKind::Mouse, InputKind::Keyboard]),
    );

    let device = form.text(
        &gettext("Device of the host"),
        key(&["source@dev", "source@evdev"]),
        form::absolute_path,
        get(place, |input| {
            Input(input).device().unwrap_or_default().to_owned()
        }),
        set_to(place, |input, path: &str| Input(input).set_device(path)),
    );
    form.show_if(&device, is(&[InputKind::Evdev, InputKind::Passthrough]));
    let toggle = form.choice(
        &gettext("Keys to switch"),
        |_| gettext("Press them to use the device on the host or in the guest"),
        key(&["source@grabToggle"]),
        [
            "",
            "ctrl-ctrl",
            "alt-alt",
            "shift-shift",
            "meta-meta",
            "scrolllock",
            "ctrl-scrolllock",
        ]
        .map(str::to_owned)
        .to_vec(),
        |keys| match keys.as_str() {
            "" => gettext("Default (both Ctrl keys)"),
            "ctrl-ctrl" => gettext("Both Ctrl keys"),
            "alt-alt" => gettext("Both Alt keys"),
            "shift-shift" => gettext("Both Shift keys"),
            "meta-meta" => gettext("Both Super keys"),
            "scrolllock" => gettext("Scroll Lock"),
            "ctrl-scrolllock" => gettext("Ctrl + Scroll Lock"),
            other => other.to_owned(),
        },
        get(place, |input| {
            Input(input).toggle().unwrap_or_default().to_owned()
        }),
        set_to(place, |input, keys: &String| {
            Input(input).set_toggle(non_empty(keys));
        }),
    );
    form.show_if(&toggle, is(&[InputKind::Evdev]));
    let grab = form.switch(
        &gettext("Switch all together"),
        &gettext("The other devices of the host that the guest has follow this one. Turn it on for a keyboard."),
        key(&["source@grab"]),
        get(place, |input| Input(input).grab() == Some("all")),
        set(place, |input, on: bool| {
            Input(input).set_grab(on.then_some("all"));
        }),
    );
    form.show_if(&grab, is(&[InputKind::Evdev]));
    let repeat = form.switch(
        &gettext("Repeat keys"),
        &gettext("A key that is held down is typed again and again"),
        key(&["source@repeat"]),
        get(place, |input| Input(input).repeat() == Some(true)),
        set(place, |input, on: bool| {
            Input(input).set_repeat(on.then_some(true));
        }),
    );
    form.show_if(&repeat, is(&[InputKind::Evdev]));
}
