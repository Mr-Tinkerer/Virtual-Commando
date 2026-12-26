// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds out in plain words why a VM did not start. What libvirt and QEMU say
//! about it is only for the closed Details section (doc 03, section 5).

use std::io::ErrorKind as IoErrorKind;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::Path;

use gettextrs::gettext;
use virt::connect::Connect;
use virt::domain::Domain;
use virt::error::{Error, ErrorNumber};
use virt::sys;
use virtual_commando_core::{ErrorKind, FixIt, VcError};
use virtual_commando_xml::{
    Audio, AudioKind, CharDevice, CharKind, DeviceRef, Disk, DiskSource, DomainDef, Element,
    Graphics, HostDevice, Input, Interface, NicSource, UsbDevice,
};

use crate::domain::definition;
use crate::error::{FIX_SETTINGS, detail};
use crate::options::{pulse_socket, usb_devices};
use crate::raw;
use crate::setup::{KvmDevice, kvm_device};

/// `None` when the reason is not one of the usual ones.
pub fn explain(connect: &Connect, domain: &Domain, error: &Error) -> Option<VcError> {
    let definition = definition(domain, sys::VIR_DOMAIN_XML_INACTIVE).ok()?;
    let is_local = connect.uri().is_ok_and(|uri| uri.contains(":///"));
    let is_system = connect.uri().is_ok_and(|uri| uri.contains("/system"));
    let reason = definition
        .device_refs()
        .find_map(|(place, device)| match place.tag.as_str() {
            "graphics" if is_local => display(&Graphics(device), &place),
            "interface" => network(connect, &Interface(device), &place),
            "disk" if is_local => disk(&Disk(device), &place),
            "input" if is_local => {
                let input = Input(device);
                input.device().and_then(|path| missing(path, &place))
            }
            "serial" | "parallel" | "console" | "redirdev" if is_local => {
                other_end(&CharDevice(device), &place)
            }
            "audio" => {
                let socket = pulse_socket(&connect.uri().unwrap_or_default());
                pulse_audio(&Audio(device), error.message(), socket, &place)
            }
            "hostdev" => usb(connect, &HostDevice(device), &place),
            _ => None,
        })
        .or_else(|| kvm(&definition).filter(|_| is_local))
        .or_else(|| no_access(&definition, error.message(), is_system))
        .or_else(|| no_access_to_other_file(error.message()))
        .or_else(|| from_qemu(&without_own_names(&definition, error.message())));
    reason.map(|reason| reason.with_detail(detail(error)))
}

fn failed(summary: String) -> VcError {
    VcError::new(ErrorKind::Failed, summary)
}

/// With a button to the settings of `place`.
fn settings(summary: String, text: String, place: &DeviceRef) -> VcError {
    failed(summary).with_fix(FixIt {
        id: FIX_SETTINGS,
        text,
        page: Some(format!("{} {}", place.tag, place.index)),
    })
}

fn display(graphics: &Graphics<&Element>, place: &DeviceRef) -> Option<VcError> {
    if graphics.listen_kind() != "address" {
        return None;
    }
    let address = match graphics.address() {
        // The host's configuration has another default at most.
        None => IpAddr::V4(Ipv4Addr::LOCALHOST),
        // Names of computers are left to libvirt.
        Some(address) => address.parse().ok()?,
    };
    let is_here = address.is_unspecified()
        || address.is_loopback()
        || raw::host_addresses().iter().any(|(_, own)| *own == address);
    if !is_here {
        let text = gettext(
            "The display listens on {address}, but this computer no longer has that address.",
        );
        return Some(settings(
            text.replace("{address}", &address.to_string()),
            gettext("Choose the interface again, or another address."),
            place,
        ));
    }
    let port = graphics.fixed_port()?;
    let error = TcpListener::bind((address, port)).err()?;
    (error.kind() == IoErrorKind::AddrInUse).then(|| {
        let text = gettext("Something else already uses port {port}, which the display needs.");
        settings(
            text.replace("{port}", &port.to_string()),
            gettext("Choose another port, or turn on “Automatic port”."),
            place,
        )
    })
}

fn network(connect: &Connect, nic: &Interface<&Element>, place: &DeviceRef) -> Option<VcError> {
    let NicSource::Network(name) = nic.source() else {
        return None;
    };
    let (summary, text) = match connect.lookup_network_by_name(&name) {
        Ok(network) if network.is_active().unwrap_or(true) => return None,
        Ok(_) => (
            gettext("The virtual network “{name}” is not running."),
            gettext(
                "Choose another network, or start this one with “virsh -c {uri} net-start {name}”.",
            ),
        ),
        Err(error) if error.code().is(ErrorNumber::NoNetwork) => {
            // Without this, a report could not hide the name in the text.
            tracing::debug!(name, "network missing");
            (
                gettext("The virtual network “{name}” does not exist."),
                gettext("Choose another network."),
            )
        }
        Err(_) => return None,
    };
    // Without it, virsh may look at the networks of the user's own VMs.
    let uri = connect.uri().unwrap_or_default();
    let with_name = |text: String| text.replace("{name}", &name).replace("{uri}", &uri);
    Some(settings(with_name(summary), with_name(text), place))
}

fn disk(disk: &Disk<&Element>, place: &DeviceRef) -> Option<VcError> {
    let (DiskSource::File(path) | DiskSource::Block(path)) = disk.source()? else {
        return None;
    };
    // Without the right to look, nobody knows.
    if Path::new(&path).try_exists().unwrap_or(true) {
        return None;
    }
    let text = gettext("“{path}” does not exist, but the virtual machine needs it.");
    Some(settings(
        text.replace("{path}", &path),
        gettext("Choose another image, or put the file back."),
        place,
    ))
}

/// For a file that the VM needs.
fn missing(path: &str, place: &DeviceRef) -> Option<VcError> {
    // Without the right to look, nobody knows.
    if Path::new(path).try_exists().unwrap_or(true) {
        return None;
    }
    let text = gettext("“{path}” does not exist, but the virtual machine needs it.");
    Some(settings(
        text.replace("{path}", path),
        gettext("Choose another path, or remove the device."),
        place,
    ))
}

/// What a serial port or something similar is connected to.
fn other_end(device: &CharDevice<&Element>, place: &DeviceRef) -> Option<VcError> {
    let folder_of = |path: &str| {
        let folder = Path::new(path).parent()?.to_str()?.to_owned();
        missing(&folder, place)
    };
    if let Some(error) = device.log().and_then(folder_of) {
        return Some(error);
    }
    let waits = device.mode() == Some("bind");
    match device.kind()? {
        CharKind::File => folder_of(device.path()?),
        CharKind::Unix if waits => folder_of(device.path()?),
        CharKind::Unix | CharKind::Dev | CharKind::Pipe => missing(device.path()?, place),
        CharKind::Tcp if waits => {
            let address: IpAddr = device.host()?.parse().ok()?;
            let port: u16 = device.service()?.parse().ok()?;
            let error = TcpListener::bind((address, port)).err()?;
            (error.kind() == IoErrorKind::AddrInUse).then(|| {
                let text = gettext("Something else already uses port {port}.");
                settings(
                    text.replace("{port}", &port.to_string()),
                    gettext("Choose another port."),
                    place,
                )
            })
        }
        _ => None,
    }
}

fn usb(connect: &Connect, device: &HostDevice<&Element>, place: &DeviceRef) -> Option<VcError> {
    let wanted = device.usb()?;
    let present = usb_devices(connect).ok()?;
    let is_present = present.iter().any(|host| match wanted {
        UsbDevice::Id { vendor, product } => (host.vendor, host.product) == (vendor, product),
        UsbDevice::Address { bus, device } => (host.bus, host.device) == (bus, device),
    });
    (!is_present).then(|| {
        settings(
            gettext("A USB device of the virtual machine is not plugged in."),
            gettext("Plug it in, or remove it from the virtual machine."),
            place,
        )
    })
}

/// Without a server, QEMU looks for `XDG_RUNTIME_DIR`, which libvirt does not
/// pass on. `socket` is what to enter, if that is known.
fn pulse_audio(
    audio: &Audio<&Element>,
    message: &str,
    socket: Option<String>,
    place: &DeviceRef,
) -> Option<VcError> {
    let has_server = audio.element().get("@serverName").is_some();
    let is_this = audio.kind() == Some(AudioKind::PulseAudio) && !has_server;
    if !is_this || !message.contains("XDG_RUNTIME_DIR") {
        return None;
    }
    let text = match socket {
        Some(socket) => {
            gettext("Enter “{path}” as the server, or choose PipeWire in “Plays through”.")
                .replace("{path}", &socket)
        }
        None => gettext(
            "Enter the server, such as “/run/user/1000/pulse/native” for the user with the ID 1000 on the host. Or choose another way in “Plays through”.",
        ),
    };
    Some(settings(
        gettext(
            "The virtual machine plays its sound through PulseAudio, but QEMU does not know where to find it.",
        ),
        text,
        place,
    ))
}

fn kvm(definition: &DomainDef) -> Option<VcError> {
    let needs_it = definition.element().attribute("type") == Some("kvm");
    (needs_it && kvm_device(Path::new("/")) == KvmDevice::Missing).then(|| {
        failed(gettext(
            "This computer has no hardware acceleration for virtual machines. Turn on virtualization in its firmware settings.",
        ))
    })
}

fn not_allowed(path: &str) -> String {
    gettext("QEMU may not use “{path}”, which the virtual machine needs.").replace("{path}", path)
}

fn give_access() -> String {
    gettext(
        "Give the user that QEMU runs as access to it and to all folders above it. For “User VMs” that is you, otherwise often “qemu” or “libvirt-qemu”.",
    )
}

/// QEMU may not use an image, a socket, a device or a folder of the host. The
/// definition says what it is for, because the messages are the same for all
/// of them. libvirt looks at images itself before it starts QEMU.
fn no_access(definition: &DomainDef, message: &str, is_system: bool) -> Option<VcError> {
    let mut denied = message
        .lines()
        .filter(|line| line.contains("Permission denied"));
    denied.find_map(|line| {
        let is_socket = line.contains("Failed to connect to");
        let mut devices = definition.device_refs();
        let (place, path) = devices.find_map(|(place, device)| {
            let path = path_in(device, line)?;
            Some((place, path))
        })?;
        // libvirt names the disk's own image too, but that one is fine.
        let base = line
            .split_once("backing file '")
            .and_then(|(_, rest)| rest.split_once("' of storage file '"))
            .map(|(base, _)| base);
        let summary = if is_socket {
            gettext(
                "The virtual machine connects to another program through the socket “{path}”, but QEMU may not use it.",
            )
            .replace("{path}", &path)
        } else {
            not_allowed(base.unwrap_or(&path))
        };
        // A base image has to stay where the other image expects it.
        let can_move = place.tag == "disk"
            && is_system
            && !is_socket
            && base.is_none()
            && !path.starts_with("/dev/");
        let text = if can_move {
            gettext(
                "Images in your home folder often have this problem. Move it to a storage pool, such as /var/lib/libvirt/images, and choose it again.",
            )
        } else {
            give_access()
        };
        Some(settings(summary, text, &place))
    })
}

/// For a file that is not in the definition, such as the base of an image. For
/// user VMs, the message does not say which disk needs it.
fn no_access_to_other_file(message: &str) -> Option<VcError> {
    let path = message.lines().find_map(|line| {
        let (_, rest) = line
            .split_once("Failed to open file '")
            .or_else(|| line.split_once("Could not open '"))?;
        Some(rest.split_once("': Permission denied")?.0)
    })?;
    Some(failed(format!("{} {}", not_allowed(path), give_access())))
}

/// The path in the settings of a device that `line` is about.
fn path_in(element: &Element, line: &str) -> Option<String> {
    let text = element.text();
    let mut values = element
        .attributes()
        .map(|(_, value)| value)
        .chain([text.trim()]);
    let is_meant = |path: &&str| {
        path.starts_with('/')
            && (line.contains(&format!("'{path}'")) || line.contains(&format!(" {path}: ")))
    };
    values.find(is_meant).map(str::to_owned).or_else(|| {
        let mut children = element.elements();
        children.find_map(|child| path_in(child, line))
    })
}

/// The message without the names and paths that the user chose, because they
/// can be the same as a word that `from_qemu` looks for.
fn without_own_names(definition: &DomainDef, message: &str) -> String {
    fn collect(element: &Element, found: &mut Vec<String>) {
        let text = element.text();
        let values = element.attributes().map(|(_, value)| value);
        for value in values.chain([text.trim()]) {
            // Devices of the host and programs have names that say something.
            if value.starts_with('/') {
                if value != "/" && !value.starts_with("/dev") && element.name() != "binary" {
                    found.push(value.to_owned());
                }
            } else if !value.is_empty() && matches!(element.name(), "name" | "source") {
                found.push(format!("'{value}'"));
            }
        }
        element.elements().for_each(|child| collect(child, found));
    }
    let mut own = Vec::new();
    collect(definition.element(), &mut own);
    // A folder can be the start of another path.
    own.sort_by_key(|value| std::cmp::Reverse(value.len()));
    own.iter()
        .fold(message.to_owned(), |text, value| text.replace(value, "…"))
}

/// Whether the message is about this program. Other words can contain its
/// name, such as “passthrough”, and so can names of files and folders.
fn is_about(message: &str, program: &str) -> bool {
    let is_name = |c: char| c.is_alphanumeric() || "_-.".contains(c);
    let is_word = message.match_indices(program).any(|(start, _)| {
        let before = message[..start].chars().next_back();
        let mut after = message[start + program.len()..].chars();
        let ends = match after.next() {
            Some('.') => !after.next().is_some_and(is_name),
            next => !next.is_some_and(|c| is_name(c) || c == '/'),
        };
        ends && !before.is_some_and(|c| is_name(c) || c == '=')
    });
    // The folders for the sockets, data and logs of the programs that libvirt
    // starts.
    let folders = ["libvirt", "libvirt/qemu", "libvirt/qemu/run", "var/log"];
    is_word
        || folders
            .iter()
            .any(|folder| message.contains(&format!("/{folder}/{program}/")))
}

/// libvirt runs QEMU in English, so its messages are always the same.
fn from_qemu(message: &str) -> Option<VcError> {
    let has = |text| message.contains(text);
    let is_about = |program| is_about(message, program);
    let text = if has("spice graphics are not supported") {
        gettext(
            "QEMU on this computer has no support for SPICE, which shows the screen of this virtual machine. Install the package for it. On Ubuntu and Debian, that is qemu-system-modules-spice.",
        )
    } else if has("cannot set up guest memory") || has("Cannot allocate memory") {
        gettext("The computer does not have enough free memory for this virtual machine.")
    } else if has("Failed to get \"write\" lock") || has("Failed to get shared \"write\" lock") {
        gettext("Another virtual machine or program already uses one of the disk images.")
    } else if has("CPU mode '") && has("is not supported by hypervisor") {
        let error = failed(gettext(
            "This computer cannot provide the kind of processor that the virtual machine uses.",
        ));
        return Some(error.with_fix(FixIt {
            id: FIX_SETTINGS,
            text: gettext(
                "Choose another one under “Processor”, such as “Default”. “Same as the host” only works with hardware acceleration (KVM).",
            ),
            page: Some("cpu".into()),
        }));
    } else if is_about("virtiofsd") || has("id=chr-vu-fs") {
        return Some(settings(
            gettext("The program for shared folders (virtiofsd) stopped with a problem."),
            gettext("Check that the folder exists, or choose the method “9p”."),
            &DeviceRef::new("filesystem", 0),
        ));
    } else if is_about("passt") {
        return Some(settings(
            gettext("The program for user mode networking (passt) stopped with a problem."),
            gettext("Choose “slirp” as the program, or another connection."),
            &DeviceRef::new("interface", 0),
        ));
    } else if has("Image is not in") || has("invalid VMDK") || has("Unsupported VDI") {
        return Some(settings(
            gettext("One of the disk images has another format than the settings say."),
            gettext("Choose the right “Image format” under Advanced."),
            &DeviceRef::new("disk", 0),
        ));
    } else if has("/dev/dsp") {
        return Some(settings(
            gettext("This computer has no sound device for OSS, which the virtual machine needs."),
            gettext("Choose another way in “Plays through”."),
            &DeviceRef::new("audio", 0),
        ));
    } else if has("TPM device") {
        return Some(settings(
            gettext("The virtual machine needs the TPM of this computer, which cannot be opened."),
            gettext("Turn the TPM on in the firmware settings, or choose the type “Emulated”."),
            &DeviceRef::new("tpm", 0),
        ));
    } else if has("-chardev") && has("Failed to connect to") && !has("Permission denied") {
        gettext(
            "The virtual machine connects to another program, but nothing answers there. Start that program first.",
        )
    } else if has("number of ISA serial ports") {
        return Some(settings(
            gettext("A virtual machine can only have four ISA serial ports."),
            gettext("Choose the model “PCI” for the others."),
            &DeviceRef::new("serial", 4),
        ));
    } else if is_about("swtpm") || is_about("swtpm_setup") {
        return Some(settings(
            gettext("The program for the emulated TPM (swtpm) reported a problem."),
            gettext("Check where the TPM stores its data and its profile under Advanced."),
            &DeviceRef::new("tpm", 0),
        ));
    } else if has("audio driver") {
        return Some(settings(
            gettext("QEMU on this computer cannot play the sound this way."),
            gettext("Choose another way in “Plays through”, or install QEMU's package for it."),
            &DeviceRef::new("audio", 0),
        ));
    } else if has("udmabuf") {
        return Some(settings(
            gettext(
                "The virtual machine cannot share its picture with the host, because QEMU cannot use /dev/udmabuf.",
            ),
            gettext("Turn off “Share the picture with the host” under Advanced."),
            &DeviceRef::new("video", 0),
        ));
    } else if has("/dev/dri") || has("OpenGL") || has("egl:") {
        return Some(settings(
            gettext("QEMU cannot use the graphics card of this computer."),
            gettext(
                "If the computer has more than one, choose another under “Host's graphics card”. Or turn off OpenGL, which also turns off 3D acceleration.",
            ),
            &DeviceRef::new("graphics", 0),
        ));
    } else {
        return None;
    };
    Some(failed(text))
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use super::*;

    /// A program that another test starts has our sockets too, until it runs.
    fn soon(is_done: impl Fn() -> bool) -> bool {
        (0..200).any(|_| {
            thread::sleep(Duration::from_millis(10));
            is_done()
        })
    }

    fn place(tag: &str) -> DeviceRef {
        DeviceRef::new(tag, 1)
    }

    fn page(error: &VcError) -> Option<&str> {
        error.fix()?.page.as_deref()
    }

    #[test]
    fn an_address_that_is_gone_is_explained() {
        let check = |address: &str, port: &str| {
            let xml = format!(
                "<graphics type='spice' {port}><listen type='address' address='{address}'/></graphics>"
            );
            let element = Element::parse(&xml).unwrap();
            display(&Graphics(&element), &place("graphics"))
        };
        let error = check("192.0.2.77", "autoport='yes'").unwrap();
        assert!(error.summary().contains("192.0.2.77"));
        assert_eq!(page(&error), Some("graphics 1"));
        for address in ["127.0.0.1", "0.0.0.0", "::", "a.name.example"] {
            assert_eq!(check(address, "autoport='yes'"), None, "{address}");
        }
        for (_, address) in raw::host_addresses() {
            assert_eq!(check(&address.to_string(), "autoport='yes'"), None);
        }

        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let port = format!("port='{port}' autoport='no'");
        assert!(
            check("127.0.0.1", &port)
                .unwrap()
                .summary()
                .contains("port")
        );
        drop(taken);
        assert!(soon(|| check("127.0.0.1", &port).is_none()));
    }

    #[test]
    fn a_missing_image_is_explained() {
        let check = |path: &str| {
            let xml = format!("<disk type='file' device='disk'><source file='{path}'/></disk>");
            disk(&Disk(&Element::parse(&xml).unwrap()), &place("disk"))
        };
        let error = check("/does/not/exist.qcow2").unwrap();
        assert!(error.summary().contains("/does/not/exist.qcow2"));
        assert_eq!(page(&error), Some("disk 1"));
        assert_eq!(check("/proc/self/exe"), None);
    }

    #[test]
    fn a_missing_other_end_is_explained() {
        let check = |device: &str| {
            let xml = format!("<serial {device}</serial>");
            let element = Element::parse(&xml).unwrap();
            other_end(&CharDevice(&element), &place("serial"))
        };
        for device in [
            "type='file'><source path='/does/not/exist/a.log'/>",
            "type='dev'><source path='/does/not/exist'/>",
            "type='unix'><source path='/does/not/exist' mode='connect'/>",
            "type='pty'><log file='/does/not/exist/a.log'/>",
        ] {
            let error = check(device).unwrap();
            assert!(error.summary().contains("/does/not/exist"), "{device}");
            assert_eq!(page(&error), Some("serial 1"));
        }
        for device in [
            "type='pty'>",
            "type='file'><source path='/tmp/a.log'/>",
            "type='unix'><source path='/tmp/no.sock' mode='bind'/>",
            "type='dev'><source path='/dev/null'/>",
        ] {
            assert_eq!(check(device), None, "{device}");
        }

        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let port = format!("type='tcp'><source mode='bind' host='127.0.0.1' service='{port}'/>");
        assert!(check(&port).unwrap().summary().contains("port"));
        drop(taken);
        assert!(soon(|| check(&port).is_none()));
    }

    #[test]
    fn pulseaudio_without_a_server_is_explained() {
        let check = |audio: &str, message: &str, socket: Option<&str>| {
            let audio = Element::parse(audio).unwrap();
            let socket = socket.map(str::to_owned);
            pulse_audio(&Audio(&audio), message, socket, &place("audio"))
        };
        let message = "qemu-system-x86_64: XDG_RUNTIME_DIR not set";
        let audio = "<audio id='2' type='pulseaudio'/>";
        for (socket, wanted) in [(Some("/a/pulse/native"), "/a/pulse/native"), (None, "1000")] {
            let error = check(audio, message, socket).unwrap();
            assert_eq!(page(&error), Some("audio 1"));
            assert!(error.fix().unwrap().text.contains(wanted));
        }
        assert_eq!(check(audio, "something else", None), None);
        for other in [
            "<audio id='1' type='pulseaudio' serverName='a'/>",
            "<audio id='1' type='sdl'/>",
        ] {
            assert_eq!(check(other, message, None), None);
        }
    }

    /// The messages are from QEMU 10.2 and libvirt 12.0.
    #[test]
    fn a_missing_permission_is_explained() {
        let unix = "<source type='unix' mode='connect' path='/a/b.sock'/>";
        let check = |device: &str, message: &str| {
            let xml = format!(
                "<domain><devices><tpm><backend type='emulator'/></tpm>\
                 <disk type='file'><source file='/a/b'/></disk>{device}</devices></domain>"
            );
            let message = format!("internal error: process exited\nqemu: {message}\n");
            no_access(&DomainDef::parse(&xml).unwrap(), &message, true)
        };
        let socket = |id: &str| {
            format!(
                "-chardev socket,id={id},path=/a/b.sock: Failed to connect to '/a/b.sock': Permission denied"
            )
        };
        for (device, message, wanted) in [
            (
                format!("<tpm><backend type='external'>{unix}</backend></tpm>"),
                socket("chrtpm"),
                "tpm 1",
            ),
            (
                format!("<serial type='unix'>{unix}</serial>"),
                socket("charserial0"),
                "serial 0",
            ),
            (
                format!("<channel type='unix'>{unix}</channel>"),
                socket("charchannel0"),
                "channel 0",
            ),
            (
                format!("<interface type='vhostuser'>{unix}</interface>"),
                socket("charnet0"),
                "interface 0",
            ),
            (
                "<filesystem><source socket='/a/b.sock'/></filesystem>".into(),
                socket("chr-vu-fs0"),
                "filesystem 0",
            ),
            (
                format!("<disk type='vhostuser'>{unix}</disk>"),
                socket("chr-vu-virtio-disk0"),
                "disk 1",
            ),
        ] {
            let error = check(&device, &message).unwrap();
            assert_eq!(page(&error), Some(wanted));
            assert!(error.summary().contains("socket “/a/b.sock”"), "{device}");
            assert!(error.fix().unwrap().text.contains("folders above it"));
            // It is not running, which has another explanation.
            let refused = message.replace("Permission denied", "Connection refused");
            assert_eq!(check(&device, &refused), None);
        }
        for (device, message, wanted) in [
            (
                "<input type='evdev'><source dev='/dev/x'/></input>",
                "Could not open '/dev/x': Permission denied",
                "input 0",
            ),
            (
                "<serial type='dev'><source path='/dev/x'/></serial>",
                "-chardev serial,id=charserial0,path=/dev/x: Could not open '/dev/x': Permission denied",
                "serial 0",
            ),
            (
                "<rng><backend model='random'>/dev/x</backend></rng>",
                "Could not open '/dev/x': Permission denied",
                "rng 0",
            ),
            (
                "<tpm><backend type='passthrough'><device path='/dev/x'/></backend></tpm>",
                "Could not open TPM device /dev/x: Permission denied",
                "tpm 1",
            ),
            (
                "<filesystem><source dir='/dev/x'/><target dir='x'/></filesystem>",
                "cannot initialize fsdev 'fsdev-fs0': failed to open '/dev/x': Permission denied",
                "filesystem 0",
            ),
        ] {
            let error = check(device, message).unwrap();
            assert_eq!(page(&error), Some(wanted));
            assert!(error.summary().contains("“/dev/x”"), "{device}");
        }
        assert_eq!(check("", &socket("other")), None);
        assert_eq!(from_qemu(&socket("other")), None);
    }

    /// The messages are from QEMU 10.2 and libvirt 12.0.
    #[test]
    fn an_image_without_permission_is_explained() {
        let definition = DomainDef::parse(
            "<domain><devices>\
             <disk type='file' device='cdrom'><source file='/a/cd.iso'/></disk>\
             <disk type='file'><source file='/a/b.qcow2'/></disk>\
             <disk type='block'><source dev='/dev/x'/></disk>\
             </devices></domain>",
        )
        .unwrap();
        for (message, path, wanted, can_move) in [
            (
                "Cannot access storage file '/a/b.qcow2' (as uid:64055, gid:992): Permission denied",
                "/a/b.qcow2",
                "disk 1",
                true,
            ),
            (
                "Failed to open file '/a/b.qcow2': Permission denied",
                "/a/b.qcow2",
                "disk 1",
                true,
            ),
            (
                "-blockdev {\"filename\":\"/a/cd.iso\"}: Could not open '/a/cd.iso': Permission denied",
                "/a/cd.iso",
                "disk 0",
                true,
            ),
            (
                "Cannot access backing file '/a/base.qcow2' of storage file '/a/b.qcow2' (as uid:64055, gid:992): Permission denied",
                "/a/base.qcow2",
                "disk 1",
                false,
            ),
            (
                "Could not open '/dev/x': Permission denied",
                "/dev/x",
                "disk 2",
                false,
            ),
        ] {
            for is_system in [true, false] {
                let error = no_access(&definition, message, is_system).unwrap();
                assert!(error.summary().contains(&format!("“{path}”")), "{message}");
                assert_eq!(page(&error), Some(wanted), "{message}");
                let is_moved = error.fix().unwrap().text.contains("storage pool");
                assert_eq!(is_moved, can_move && is_system, "{message}");
            }
            let missing = message.replace("Permission denied", "No such file or directory");
            assert_eq!(no_access(&definition, &missing, true), None);
        }

        // Of a user VM, whose definition does not have the base image.
        let base = "Failed to open file '/a/base.qcow2': Permission denied";
        assert_eq!(no_access(&definition, base, false), None);
        let error = no_access_to_other_file(base).unwrap();
        assert!(error.summary().contains("“/a/base.qcow2”"));
        assert_eq!(error.fix(), None);
        assert_eq!(no_access_to_other_file("Permission denied"), None);
    }

    /// The messages are from QEMU 10.2 and libvirt 12.0.
    #[test]
    fn similar_words_and_own_names_are_no_reason() {
        for message in [
            "host doesn't support passthrough of host PCI devices",
            "Cannot access backing file '/data/passt/base.qcow2' of storage file",
            "unable to open /data/swtpm.img: No such file or directory",
            "-name guest=virtiofsd,debug-threads=on: something new",
        ] {
            assert_eq!(from_qemu(message), None, "{message}");
        }
        for (message, wanted) in [
            ("Could not start 'passt': exitstatus: 1", "interface 0"),
            ("Could not get process ID of passt", "interface 0"),
            (
                "-netdev stream,addr.path=/run/libvirt/qemu/passt/1-a-net0.socket: Failed to connect",
                "interface 0",
            ),
            ("virtiofsd died unexpectedly", "filesystem 0"),
            (
                "cannot create directory '/var/lib/libvirt/swtpm/a/tpm2': No space left on device",
                "tpm 0",
            ),
            ("swtpm died and reported: something", "tpm 0"),
            ("Child process (/usr/bin/swtpm socket) failed", "tpm 0"),
        ] {
            let error = from_qemu(message).unwrap();
            assert_eq!(page(&error), Some(wanted), "{message}");
        }

        let definition = DomainDef::parse(
            "<domain><name>swtpm</name><devices>\
             <disk><source file='/data/OpenGL/passt'/></disk>\
             <filesystem><source dir='/data'/></filesystem>\
             <interface><source network='virtiofsd'/><backend type='passt'/></interface>\
             <graphics><gl rendernode='/dev/dri/renderD128'/></graphics>\
             </devices></domain>",
        )
        .unwrap();
        let check = |message: &str| from_qemu(&without_own_names(&definition, message));
        for message in [
            "domain 'swtpm' has a new problem",
            "Could not read '/data/OpenGL/passt': Input/output error",
            "network 'virtiofsd' has a new problem",
        ] {
            assert_eq!(check(message), None, "{message}");
        }
        for (message, wanted) in [
            ("Could not start 'passt': exitstatus: 1", "interface 0"),
            ("cannot open '/dev/dri/renderD128'", "graphics 0"),
        ] {
            assert_eq!(page(&check(message).unwrap()), Some(wanted), "{message}");
        }
    }

    #[test]
    fn messages_of_qemu_are_explained() {
        let lock = "Failed to get \"write\" lock\nIs another process using the image [a.qcow2]?";
        assert!(from_qemu(lock).is_some());
        let refused = "-chardev socket,id=charredir0: Failed to connect to '127.0.0.1:4557'";
        assert!(from_qemu(refused).is_some());
        for (message, wanted) in [
            (
                "Could not run '/usr/bin/swtpm_setup'. exitstatus: 1",
                "tpm 0",
            ),
            (
                "unsupported configuration: CPU mode 'host-passthrough' for x86_64 qemu domain on x86_64 host is not supported by hypervisor",
                "cpu",
            ),
            ("Unknown audio driver `pipewire'. Perhaps", "audio 0"),
            ("need rutabaga or udmabuf for blob resources", "video 0"),
            ("cannot open directory '/dev/dri'", "graphics 0"),
            (
                "egl: eglInitialize failed: EGL_NOT_INITIALIZED\negl: render node init failed",
                "graphics 0",
            ),
            (
                "-chardev socket,id=chr-vu-fs0,path=/a: Failed to connect to '/a'",
                "filesystem 0",
            ),
            (
                "Child process (passt --one-off) unexpected exit status 1",
                "interface 0",
            ),
            (
                "Could not open '/a': Image is not in qcow2 format",
                "disk 0",
            ),
            (
                "/dev/dsp not accessible: No such file or directory",
                "audio 0",
            ),
            ("Could not open TPM device /dev/tpm0: No such file", "tpm 0"),
        ] {
            assert_eq!(page(&from_qemu(message).unwrap()), Some(wanted));
        }
        let no_spice = "unsupported configuration: spice graphics are not supported with this QEMU";
        let error = from_qemu(no_spice).unwrap();
        assert!(error.summary().contains("qemu-system-modules-spice"));
        assert_eq!(from_qemu("something new"), None);
    }
}
