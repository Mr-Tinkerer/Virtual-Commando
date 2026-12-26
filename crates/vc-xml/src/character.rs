// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Devices that send single characters, such as serial ports. libvirt describes
//! their end on the host in the same way for all of them, and also for USB
//! redirection.

use std::borrow::{Borrow, BorrowMut};

use crate::fields::element;
use crate::tree::Element;
use crate::value::values;

values! {
    /// What is at the end on the host.
    CharKind {
        /// A terminal, for example for `virsh console`.
        Pty = "pty",
        File = "file",
        Unix = "unix",
        Tcp = "tcp",
        Udp = "udp",
        /// A port of the host.
        Dev = "dev",
        Pipe = "pipe",
        /// The log file of the VM.
        Stdio = "stdio",
        Null = "null",
        /// The app that shows the SPICE display.
        Spice = "spicevmc",
        SpicePort = "spiceport",
    }

    /// The hardware that the guest sees.
    SerialModel {
        Isa = "isa-serial",
        Pci = "pci-serial",
        Usb = "usb-serial",
        /// Where the firmware writes its messages.
        Debug = "isa-debug",
    }
}

/// Where SeaBIOS and OVMF write their messages, if they are built with them.
pub const FIRMWARE_IOBASE: &str = "0x402";
/// Where QEMU puts a port for messages without an address. Firmware does not
/// write there, but some programs in the guest do.
pub const DEFAULT_DEBUG_IOBASE: &str = "0xe9";

element! {
    CharDevice at "domain/devices/serial" also "@type";
    path / set_path: str "source@path";
    append / set_append: on_off "source@append";
    /// `bind` waits for a connection, `connect` makes one.
    mode / set_mode: str "source@mode";
    host / set_host: str "source@host";
    service / set_service: str "source@service";
    /// `raw` or `telnet`.
    protocol / set_protocol: str "protocol@type";
    log / set_log: str "log@file";
    log_append / set_log_append: on_off "log@append";
    port / set_port: [u32] "target@port";
    serial_model / set_target_type: [SerialModel] "target@type";
    /// The I/O port of an ISA device.
    iobase / set_iobase_text: str "address@iobase";
}

impl<E: Borrow<Element>> CharDevice<E> {
    pub fn kind(&self) -> Option<CharKind> {
        self.element().get("@type").map(CharKind::from)
    }

    /// Whether it is only another name for the first serial port. libvirt adds
    /// one to every VM with a serial port.
    pub fn is_serial_console(&self) -> bool {
        self.element().name() == "console"
            && matches!(self.element().get("target@type"), None | Some("serial"))
    }
}

impl CharDevice<Element> {
    /// `tag` is the name of the element, such as `serial`.
    pub fn new(tag: &str, kind: &CharKind) -> Self {
        Self(Element::new(tag).with("@type", kind.as_str()))
    }
}

impl<E: BorrowMut<Element>> CharDevice<E> {
    /// Also forgets where the old one went, because every kind has something
    /// else there.
    pub fn set_kind(&mut self, kind: &CharKind) {
        if self.kind().as_ref() == Some(kind) {
            return;
        }
        let element = self.element_mut();
        element.set("@tty", None);
        element.remove_all(|child| matches!(child.name(), "source" | "protocol"));
        element.set("@type", Some(kind.as_str()));
    }

    pub fn set_serial_model(&mut self, model: &SerialModel) {
        if self.serial_model().as_ref() == Some(model) {
            return;
        }
        let element = self.element_mut();
        element.remove("address");
        if let Some(target) = element.find_mut("target") {
            target.remove("model");
        }
        self.set_target_type(Some(model.clone()));
        if *model == SerialModel::Debug {
            self.set_iobase(FIRMWARE_IOBASE);
        }
    }

    pub fn set_iobase(&mut self, iobase: &str) {
        self.element_mut().set("address@type", Some("isa"));
        self.set_iobase_text(Some(iobase));
    }
}

/// What a console that stands for `serial` looks like.
pub(crate) fn console_of(serial: &Element, console: &Element) -> Element {
    let mut new = Element::new("console");
    if let Some(kind) = serial.attribute("type") {
        new.set("@type", Some(kind));
    }
    let port = console.get("target@port").unwrap_or("0");
    for child in serial.elements() {
        if matches!(child.name(), "source" | "protocol" | "log") {
            new.push(child.clone());
        }
    }
    new.set("target@type", Some("serial"));
    new.set("target@port", Some(port));
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_kind_forgets_where_the_old_one_went() {
        let xml = "<serial type='tcp'><source mode='bind' host='a' service='1'/>\
                   <protocol type='raw'/><target port='0'/></serial>";
        let mut serial = CharDevice(Element::parse(xml).unwrap());
        serial.set_kind(&CharKind::Null);
        assert_eq!(
            serial.element().to_string(),
            "<serial type='null'><target port='0'/></serial>"
        );
    }

    #[test]
    fn another_model_gets_its_own_address() {
        let xml = "<serial type='pty'><target type='isa-serial' port='0'><model name='isa-serial'/></target>\
                   <address type='isa' iobase='0x3f8'/></serial>";
        let mut serial = CharDevice(Element::parse(xml).unwrap());
        serial.set_serial_model(&SerialModel::Usb);
        assert_eq!(
            serial.element().to_string(),
            "<serial type='pty'><target type='usb-serial' port='0'/></serial>"
        );
    }

    #[test]
    fn firmware_messages_come_from_the_port_of_the_firmware() {
        let mut serial = CharDevice::new("serial", &CharKind::Pty);
        serial.set_serial_model(&SerialModel::Debug);
        assert_eq!(serial.element().get("address@type"), Some("isa"));
        assert_eq!(serial.iobase(), Some("0x402"));
        serial.set_serial_model(&SerialModel::Isa);
        assert_eq!(serial.iobase(), None);
    }
}
