// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::fmt;

use crate::app_data::AppData;
use crate::character::{CharDevice, console_of};
use crate::device::{
    Audio, Channel, Controller, ControllerType, DEVICE_ORDER, Disk, DiskBus, DiskDevice,
    Filesystem, FilesystemDriver, Graphics, GraphicsType, HostDevice, Interface, MemoryBalloon,
    Rng, Tpm, VNC_PASSWORD, Video, Watchdog, WatchdogAction, random_serial,
};
use crate::fields::document;
use crate::tree::{Element, XmlError};
use crate::value::{read_size, values, write_size};

/// The order in which libvirt writes the parts of a VM.
pub(crate) const DOMAIN_ORDER: &[&str] = &[
    "name",
    "uuid",
    "genid",
    "title",
    "description",
    "metadata",
    "maxMemory",
    "memory",
    "currentMemory",
    "blkiotune",
    "memtune",
    "memoryBacking",
    "vcpu",
    "vcpus",
    "iothreads",
    "iothreadids",
    "defaultiothread",
    "cputune",
    "numatune",
    "resource",
    "sysinfo",
    "bootloader",
    "bootloader_args",
    "os",
    "idmap",
    "features",
    "cpu",
    "clock",
    "on_poweroff",
    "on_reboot",
    "on_crash",
    "on_lockfailure",
    "pm",
    "perf",
    "devices",
    "seclabel",
    "keywrap",
    "launchSecurity",
];

const OS_ORDER: &[&str] = &["type", "firmware", "loader", "nvram"];

const LIBOSINFO: &str = "http://libosinfo.org/xmlns/libvirt/domain/1.0";

/// What starts the VM's operating system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Firmware {
    Bios,
    Uefi {
        secure_boot: bool,
    },
    /// It can do Secure Boot, but has no keys. Until the guest or the user
    /// adds them, it starts anything.
    UefiWithoutKeys,
}

/// The processor that the guest sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CpuModel {
    /// Whatever the hypervisor uses when nothing is set.
    Default,
    /// The host's processor as it is.
    HostPassthrough,
    /// The closest model to the host's that libvirt knows.
    HostModel,
    /// Everything that this host can emulate.
    Maximum,
    /// A named model, such as `Skylake-Client`.
    Custom(String),
}

values! {
    /// What `<boot dev='…'/>` can start from.
    BootClass {
        HardDisk = "hd",
        CdRom = "cdrom",
        Network = "network",
        Floppy = "fd",
    }
}

/// Points at a device of one definition: the `index`th with this tag, from 0.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeviceRef {
    pub tag: String,
    pub index: usize,
}

impl DeviceRef {
    pub fn new(tag: &str, index: usize) -> Self {
        Self {
            tag: tag.into(),
            index,
        }
    }
}

document! {
    /// The definition of a VM, as returned by `virDomainGetXMLDesc`.
    DomainDef root "domain"
        also "currentMemory" "vcpu" "vcpu@current" "metadata" "os@firmware"
             "os/firmware/feature@name" "os/firmware/feature@enabled"
             "os/nvram" "os/nvram/source@file" "os/nvram/source@dev"
             "os/loader" "os/loader@type" "os/loader@secure" "os/boot@dev"
             "cpu@mode" "cpu@match" "cpu/model" "memoryBacking/source@type"
             "memoryBacking/access@mode" "devices";

    /// Changing it needs a rename, which `apply_changes` does not do.
    name / set_name: str "name";
    title / set_title: str "title";
    description / set_description: str "description";
    uuid / set_uuid: str "uuid";
    /// Such as `kvm`.
    hypervisor / set_hypervisor: str "@type";

    architecture / set_architecture: str "os/type@arch";
    machine / set_machine: str "os/type@machine";
    /// The firmware image. libvirt picks it when the firmware is UEFI.
    loader / set_loader: str "os/loader";
    loader_read_only / set_loader_read_only: yes_no "os/loader@readonly";
    /// What a new `nvram` file starts as.
    nvram_template / set_nvram_template: str "os/nvram@template";
    boot_menu / set_boot_menu: yes_no "os/bootmenu@enable";

    /// The most memory it can have without a restart.
    max_memory / set_only_max_memory: (size "KiB") "memory";
}

/// Lists the devices of one type.
macro_rules! lists {
    ($($(#[$doc:meta])* $get:ident / $get_mut:ident: $type:ident $tag:literal;)*) => {
        $(
            $(#[$doc])*
            pub fn $get(&self) -> impl DoubleEndedIterator<Item = $type<&Element>> {
                self.devices().filter(|device| device.name() == $tag).map($type)
            }

            pub fn $get_mut(&mut self) -> impl DoubleEndedIterator<Item = $type<&mut Element>> {
                self.element_mut()
                    .elements_mut()
                    .filter(|child| child.name() == "devices")
                    .flat_map(Element::elements_mut)
                    .filter(|device| device.name() == $tag)
                    .map($type)
            }
        )*
    };
}

/// The USB 2 controller, which needs three more for USB 1 devices.
const USB2_MODEL: &str = "ich9-ehci1";

/// The most that a USB 3 controller can have.
pub const USB3_PORTS: u32 = 15;

impl DomainDef {
    lists! {
        disks / disks_mut: Disk "disk";
        controllers / controllers_mut: Controller "controller";
        interfaces / interfaces_mut: Interface "interface";
        videos / videos_mut: Video "video";
        audios / audios_mut: Audio "audio";
        watchdogs / watchdogs_mut: Watchdog "watchdog";
        serials / serials_mut: CharDevice "serial";
        consoles / consoles_mut: CharDevice "console";
        balloons / balloons_mut: MemoryBalloon "memballoon";
        graphics / graphics_mut: Graphics "graphics";
        host_devices / host_devices_mut: HostDevice "hostdev";
        tpms / tpms_mut: Tpm "tpm";
        rngs / rngs_mut: Rng "rng";
        channels / channels_mut: Channel "channel";
        filesystems / filesystems_mut: Filesystem "filesystem";
    }

    /// Every device, in the order of the definition.
    pub fn devices(&self) -> impl DoubleEndedIterator<Item = &Element> {
        self.element()
            .find("devices")
            .into_iter()
            .flat_map(Element::elements)
    }

    pub fn device(&self, device: &DeviceRef) -> Option<&Element> {
        self.element()
            .find("devices")?
            .elements()
            .filter(|child| child.name() == device.tag)
            .nth(device.index)
    }

    pub fn device_mut(&mut self, device: &DeviceRef) -> Option<&mut Element> {
        self.element_mut()
            .find_mut("devices")?
            .elements_mut()
            .filter(|child| child.name() == device.tag)
            .nth(device.index)
    }

    /// Adds any device after the others of its kind.
    pub fn add_device(&mut self, device: Element) -> DeviceRef {
        let tag = device.name().to_owned();
        let devices = self.devices_element();
        devices.insert_in_order(device, DEVICE_ORDER);
        DeviceRef {
            index: devices.all(&tag).count() - 1,
            tag,
        }
    }

    /// Puts `new`, which has to be the same kind of device, in its place.
    pub fn replace_device(&mut self, device: &DeviceRef, new: Element) {
        if let Some(element) = self.device_mut(device) {
            element.put(new);
        }
    }

    pub fn remove_device(&mut self, device: &DeviceRef) -> Option<Element> {
        let copy = self.device(device)?.clone();
        let mut index = 0;
        self.devices_element().remove_all(|other| {
            other.name() == device.tag && {
                index += 1;
                index - 1 == device.index
            }
        });
        Some(copy)
    }

    pub(crate) fn devices_element(&mut self) -> &mut Element {
        self.top_level("devices")
    }

    /// The part of the definition called `name`, which is added when missing.
    fn top_level(&mut self, name: &str) -> &mut Element {
        let root = self.element_mut();
        if root.find(name).is_none() {
            root.insert_in_order(Element::new(name), DOMAIN_ORDER);
        }
        root.find_or_add(name)
    }

    // Disks

    /// Adds a disk or drive with a free name on its bus. NVMe disks lose their
    /// serial number, because the controller has the only one.
    pub fn add_disk(&mut self, mut disk: Disk<Element>) -> DeviceRef {
        let bus = disk.bus().unwrap_or(DiskBus::Virtio);
        disk.set_target(Some(&self.free_target(&bus)));
        if bus == DiskBus::Nvme {
            disk.set_serial(None);
        }
        self.add_controller(&bus);
        let place = self.add_device(disk.0);
        self.fit_scsi_addresses();
        place
    }

    /// Moves a disk to another bus, where it gets a new name and loses the
    /// options that the bus does not have.
    pub fn set_disk_bus(&mut self, disk: &DeviceRef, bus: DiskBus) {
        let target = self.free_target(&bus);
        let Some(element) = self.device_mut(disk) else {
            return;
        };
        let mut disk = Disk(element);
        if disk.bus().as_ref() == Some(&bus) {
            return;
        }
        let old = disk.target().unwrap_or_default();
        if prefix(old) != bus_prefix(&bus) {
            disk.set_target(Some(&target));
        }
        // The address and model are for the old bus.
        disk.element_mut().remove("address");
        disk.element_mut().remove_attribute("model");
        disk.set_bus(Some(bus.clone()));
        disk.fit_to_bus();
        if bus == DiskBus::Nvme {
            disk.set_serial(None);
        }
        self.add_controller(&bus);
        self.fit_scsi_addresses();
    }

    /// Gives a controller for disks another model. For USB, there is
    /// `set_usb_model`.
    pub fn set_controller_model(&mut self, controller: &DeviceRef, model: Option<&str>) {
        if let Some(element) = self.device_mut(controller) {
            Controller(element).change_model(model);
            self.fit_scsi_addresses();
        }
    }

    /// Gives the disks on SCSI controllers a place that the model has. libvirt
    /// only counts the units up, and refuses or passes on what does not work.
    pub fn fit_scsi_addresses(&mut self) {
        let controllers: Vec<_> = self
            .controllers()
            .filter(|controller| controller.kind() == Some(ControllerType::Scsi))
            .filter_map(|controller| {
                let has_targets = match controller.model() {
                    Some("lsisas1068" | "vmpvscsi") => true,
                    // The default can be this one.
                    Some("lsilogic") | None => false,
                    // They work with both.
                    Some(_) => return None,
                };
                Some((controller.index().unwrap_or(0), has_targets))
            })
            .collect();
        for (index, has_targets) in controllers {
            self.fit_addresses_on(index, has_targets);
        }
    }

    /// With `has_targets`, each disk gets a target of its own, and otherwise a
    /// unit. The disks that are right already stay where they are.
    fn fit_addresses_on(&mut self, index: u32, has_targets: bool) {
        let number =
            |device: &Element, path: &str| -> Option<u32> { device.get(path)?.parse().ok() };
        let is_here = |device: &Element| number(device, "address@controller").unwrap_or(0) == index;
        // The number that tells the devices apart, if the other one is 0.
        let own_number = |device: &Element| {
            let target = number(device, "address@target").unwrap_or(0);
            let unit = number(device, "address@unit").unwrap_or(0);
            match (has_targets, device.find("address")) {
                (true, Some(_)) => (unit == 0).then_some(target),
                (false, Some(_)) => (target == 0).then_some(unit),
                (true, None) => None,
                // libvirt takes the unit from the name.
                (false, None) => Disk(device).target().and_then(|name| {
                    (0..16).find(|unit| name == format!("sd{}", letters(*unit as usize)))
                }),
            }
        };
        let is_disk =
            |device: &Element| device.name() == "disk" && Disk(device).bus() == Some(DiskBus::Scsi);
        let mut taken: Vec<u32> = self
            .devices()
            .filter(|device| {
                device.name() == "hostdev" && device.get("address@type") == Some("drive")
            })
            .filter(|device| is_here(device))
            .filter_map(own_number)
            .collect();
        let mut wrong = Vec::new();
        for (place, disk) in self.device_refs() {
            if !is_disk(disk) || !is_here(disk) {
                continue;
            }
            match own_number(disk) {
                Some(number) if !taken.contains(&number) => taken.push(number),
                // libvirt finds a place for it.
                _ if !has_targets && disk.find("address").is_none() => {}
                _ => wrong.push(place),
            }
        }
        for place in wrong {
            // The controller itself has the seventh one.
            let free = (0..).find(|number| *number != 7 && !taken.contains(number));
            let (Some(free), Some(disk)) = (free, self.device_mut(&place)) else {
                continue;
            };
            taken.push(free);
            let (target, unit) = if has_targets { (free, 0) } else { (0, free) };
            disk.remove("address");
            for (path, value) in [
                ("address@type", "drive".to_owned()),
                ("address@controller", index.to_string()),
                ("address@bus", "0".to_owned()),
                ("address@target", target.to_string()),
                ("address@unit", unit.to_string()),
            ] {
                disk.set(path, Some(&value));
            }
        }
    }

    // USB

    /// Turns a USB controller into another model, or into libvirt's default.
    /// Returns where it is now, because the parts of an old USB 2 controller
    /// go away.
    pub fn set_usb_model(&mut self, controller: &DeviceRef, model: Option<&str>) -> DeviceRef {
        let place = self.remove_usb_companions(controller);
        let Some(element) = self.device_mut(&place) else {
            return place;
        };
        let mut main = Controller(element);
        if main.model() == model {
            return place;
        }
        main.set_model(model);
        // The other model may need another kind of slot.
        main.element_mut().remove("address");
        let ports = main.is_usb3().then(|| main.ports().unwrap_or(USB3_PORTS));
        main.set_ports(ports);
        let index = main.index();
        if model == Some(USB2_MODEL) {
            for part in 0..3 {
                let mut companion = Controller(Element::new("controller"));
                companion.set_kind(Some(ControllerType::Usb));
                companion.set_index(index);
                companion.set_model(Some(&format!("ich9-uhci{}", part + 1)));
                companion.set_first_port(Some(part * 2));
                self.add_device(companion.0);
            }
        }
        self.free_usb_ports(&place);
        place
    }

    /// Keeps who can connect and how, and removes what the new kind cannot have.
    pub fn set_graphics_kind(&mut self, place: &DeviceRef, kind: &GraphicsType) {
        let Some(old) = self.device(place).map(Graphics) else {
            return;
        };
        if old.kind().as_ref() == Some(kind) {
            return;
        }
        let mut new = Graphics(Element::new("graphics").with("@type", kind.as_str()));
        let has_server =
            |kind: &GraphicsType| matches!(kind, GraphicsType::Spice | GraphicsType::Vnc);
        let had_server = old.kind().as_ref().is_some_and(has_server);
        if !has_server(kind) {
            new.set_peer_to_peer(Some(true));
        } else if had_server && old.listen_kind() == "address" {
            new.set_address(old.address());
            // VNC counts from there.
            new.set_fixed_port(old.fixed_port().filter(|port| *port >= 5900));
        } else {
            new.set_listen_type(Some("none"));
        }
        let password = old.password().filter(|password| {
            has_server(kind) && (*kind != GraphicsType::Vnc || password.len() <= VNC_PASSWORD)
        });
        new.set_password(password);
        if *kind != GraphicsType::Vnc && new.listen_type() != Some("address") {
            new.set_gl(old.gl());
        }
        // Without sound from a display, nobody chose that there is none.
        let can_have_sound = matches!(old.kind(), Some(GraphicsType::Spice | GraphicsType::DBus));
        let is_silent = self.audios().all(|audio| {
            let kind = audio.element().attribute("type");
            kind.is_none_or(|kind| kind == "none")
        });
        self.replace_device(place, new.0);
        self.fit_to_displays(true, is_silent && !can_have_sound);
    }

    /// Gives the VM a display of this kind if it has none yet. The others stay,
    /// except that QEMU does not start with a second one if the first draws
    /// with OpenGL. Then that one changes its kind.
    pub fn add_graphics_kind(&mut self, kind: &GraphicsType) {
        if self.graphics_types().contains(&kind.as_str()) {
            return;
        }
        let with_gl = self
            .graphics()
            .position(|graphics| graphics.gl() == Some(true));
        if let Some(index) = with_gl {
            self.set_graphics_kind(&DeviceRef::new("graphics", index), kind);
            return;
        }
        self.add_device(match kind {
            GraphicsType::DBus => Graphics::dbus().0,
            _ => Graphics::spice().0,
        });
        self.fit_displays();
    }

    pub fn remove_graphics(&mut self, place: &DeviceRef) {
        self.remove_device(place);
        self.fit_displays();
    }

    /// Corrects what needs a kind of display that is not there.
    pub fn fit_displays(&mut self) {
        self.fit_to_displays(false, false);
    }

    /// A VM does not start if its clipboard, sound or USB redirection needs a
    /// kind of display that it does not have. With `is_new`, a display gets the
    /// clipboard if nothing has it, and with `needs_sound` the outputs without
    /// sound.
    fn fit_to_displays(&mut self, is_new: bool, needs_sound: bool) {
        let has = |kind| self.graphics_types().contains(&kind);
        let (has_spice, has_dbus) = (has("spice"), has("dbus"));
        let (sound, agent) = match (has_spice, has_dbus) {
            (true, _) => ("spice", Some(Channel::spice_agent().0)),
            (_, true) => ("dbus", Some(Channel::qemu_agent().0)),
            _ => ("none", None),
        };
        let is_agent = |device: &Element| {
            device.name() == "channel" && Channel(device).name() == Some(Channel::SPICE_AGENT)
        };
        let devices = self.devices_element();
        for device in devices.elements_mut() {
            let kind = device.attribute("type").unwrap_or_default();
            if device.name() == "audio" {
                let fits = match kind {
                    "spice" => has_spice,
                    "dbus" => has_dbus,
                    "none" => !needs_sound,
                    _ => true,
                };
                if !fits {
                    // Not removed, because sound cards may point at it.
                    device.set("@type", Some(sound));
                }
            } else if is_agent(device)
                && let Some(agent) = &agent
                && agent.attribute("type") != Some(kind)
                && match kind {
                    "spicevmc" => !has_spice,
                    // It also works without a SPICE display.
                    "qemu-vdagent" => is_new,
                    _ => false,
                }
            {
                device.put(agent.clone());
            }
        }
        if !has_spice {
            devices.remove_all(|device| {
                let kind = device.attribute("type").unwrap_or_default();
                matches!(device.name(), "channel" | "redirdev" | "smartcard")
                    && matches!(kind, "spicevmc" | "spiceport")
            });
        }
        let has_agent = devices.elements().any(is_agent);
        if let Some(agent) = agent.filter(|_| is_new && !has_agent) {
            self.add_device(agent);
        }
        self.fit_acceleration();
    }

    /// Whether a display uses the host's graphics card.
    pub fn has_gl(&self) -> bool {
        self.graphics().any(|graphics| {
            graphics.gl() == Some(true) || graphics.kind() == Some(GraphicsType::EglHeadless)
        })
    }

    /// A VM does not start if its graphics card has 3D acceleration, but no
    /// display has OpenGL.
    pub fn fit_acceleration(&mut self) {
        if !self.has_gl() {
            for mut video in self.videos_mut() {
                video.set_accel_3d(None);
            }
        }
    }

    // Graphics and sound cards

    /// Which graphics card has the screen that the guest starts with.
    pub fn main_video(&self) -> usize {
        let main = self
            .videos()
            .position(|video| video.primary() == Some(true));
        main.unwrap_or(0)
    }

    pub fn set_main_video(&mut self, index: usize) {
        for (position, mut video) in self.videos_mut().enumerate() {
            video.set_primary((position == index).then_some(true));
        }
    }

    // Serial ports and controllers

    /// The first console is another name for the first serial port. Without
    /// this, libvirt would undo a change of only one of them.
    pub fn fit_serial_console(&mut self) {
        let console = self.consoles().position(|it| it.is_serial_console());
        let Some(place) = console.map(|index| DeviceRef::new("console", index)) else {
            return;
        };
        let serial = self.device(&DeviceRef::new("serial", 0));
        let new = serial
            .zip(self.device(&place))
            .map(|(serial, console)| console_of(serial, console));
        match new {
            Some(new) => self.replace_device(&place, new),
            None => {
                self.remove_device(&place);
            }
        }
    }

    /// The names of the disks on a controller, such as `sda`.
    pub fn disks_on(&self, controller: &Controller<&Element>) -> Vec<String> {
        let Some(kind) = controller.kind() else {
            return Vec::new();
        };
        let index = controller.index().unwrap_or(0);
        let is_here = |disk: &Disk<&Element>| {
            let on = disk.element().get("address@controller");
            disk.bus().is_some_and(|bus| bus.as_str() == kind.as_str())
                && on.unwrap_or("0").parse() == Ok(index)
        };
        let disks = self.disks().filter(is_here);
        disks
            .filter_map(|disk| disk.target().map(str::to_owned))
            .collect()
    }

    /// Whether USB is not turned off. libvirt adds a controller if none is there.
    pub fn has_usb(&self) -> bool {
        let is_off = |it: Controller<&Element>| it.is_usb() && it.model() == Some("none");
        !self.controllers().any(is_off)
    }

    /// Whether the VM is a PC, where libvirt adds a mouse and a keyboard.
    pub fn is_x86(&self) -> bool {
        let arch = self.element().get("os/type@arch");
        matches!(arch, None | Some("x86_64" | "i686"))
    }

    // Watchdogs

    /// Such as `pc-q35-9.0`.
    pub fn is_q35(&self) -> bool {
        self.machine()
            .is_some_and(|machine| machine.contains("q35"))
    }

    pub fn is_i440fx(&self) -> bool {
        let machine = self.machine().unwrap_or_default();
        machine == "pc" || machine.starts_with("pc-i440fx")
    }

    /// QEMU only has one for all of them.
    pub fn set_watchdog_action(&mut self, action: &WatchdogAction) {
        for mut watchdog in self.watchdogs_mut() {
            watchdog.set_action(Some(action.clone()));
        }
    }

    // Sound outputs

    /// An ID that no sound output has.
    pub fn free_audio_id(&self) -> u32 {
        let used: Vec<_> = self.audios().filter_map(|audio| audio.id()).collect();
        (1..).find(|id| !used.contains(id)).unwrap_or(1)
    }

    /// Sound cards and displays that use it get the default one.
    pub fn remove_audio(&mut self, place: &DeviceRef) {
        let id = self.remove_device(place);
        let Some(id) = id.and_then(|audio| Audio(audio).id()) else {
            return;
        };
        let id = id.to_string();
        for device in self.devices_element().elements_mut() {
            if matches!(device.name(), "sound" | "graphics") {
                device.remove_all(|child| {
                    child.name() == "audio" && child.attribute("id") == Some(&id)
                });
            }
        }
    }

    pub fn set_usb_ports(&mut self, controller: &DeviceRef, ports: u32) {
        if let Some(element) = self.device_mut(controller) {
            Controller(element).set_ports(Some(ports));
        }
        self.free_usb_ports(controller);
    }

    /// Also removes the parts of a USB 2 controller.
    pub fn remove_usb_controller(&mut self, controller: &DeviceRef) {
        let place = self.remove_usb_companions(controller);
        self.remove_device(&place);
    }

    /// Returns where `controller` is afterwards.
    fn remove_usb_companions(&mut self, controller: &DeviceRef) -> DeviceRef {
        let mut place = controller.clone();
        let Some(index) = self.device(controller).map(|main| Controller(main).index()) else {
            return place;
        };
        let (mut position, mut before) = (0, 0);
        self.devices_element().remove_all(|device| {
            if device.name() != "controller" {
                return false;
            }
            position += 1;
            let is_part = position - 1 != controller.index
                && Controller(device).is_companion()
                && Controller(device).index() == index;
            if is_part && position - 1 < controller.index {
                before += 1;
            }
            is_part
        });
        place.index -= before;
        place
    }

    /// Lets libvirt pick another port for the devices on ports that are gone.
    pub(crate) fn free_usb_ports(&mut self, controller: &DeviceRef) {
        let Some(main) = self.device(controller).map(Controller) else {
            return;
        };
        let ports = match main.model() {
            _ if main.is_usb3() => main.ports().unwrap_or(4),
            Some(USB2_MODEL | "ehci") => 6,
            _ => 2,
        };
        let bus = main.index().unwrap_or(0).to_string();
        for device in self.devices_element().elements_mut() {
            let is_gone = device.find("address").is_some_and(|address| {
                let port = address.attribute("port").unwrap_or_default();
                // "1.2" is the second port of a hub in the first one.
                let port = port.split('.').next().and_then(|port| port.parse().ok());
                address.attribute("type") == Some("usb")
                    && address.attribute("bus") == Some(&bus)
                    && port.is_some_and(|port: u32| port > ports)
            });
            if is_gone {
                device.remove("address");
            }
        }
    }

    /// libvirt adds most missing controllers by itself. Not these two.
    fn add_controller(&mut self, bus: &DiskBus) {
        let (kind, new) = match bus {
            // The default is an old model that many guests have no driver for.
            DiskBus::Scsi => (
                ControllerType::Scsi,
                Element::new("controller").with("@model", "virtio-scsi"),
            ),
            // It needs a serial number, which its disks must not contradict.
            DiskBus::Nvme => (
                ControllerType::Nvme,
                Element::new("controller").with("serial", &random_serial()),
            ),
            _ => return,
        };
        let exists = self
            .controllers()
            .any(|controller| controller.kind().as_ref() == Some(&kind));
        if !exists {
            let mut controller = Controller(new);
            controller.set_kind(Some(kind));
            controller.set_index(Some(0));
            self.add_device(controller.0);
        }
    }

    /// Adds what devices need that got their own choice while `other` had it
    /// for another device. See `go_back`.
    pub(crate) fn keep_what_others_need(&mut self, other: &Self) {
        let buses: Vec<_> = self.disks().filter_map(|disk| disk.bus()).collect();
        for bus in buses {
            self.add_controller(&bus);
        }
        let has_virtiofs = self
            .filesystems()
            .any(|folder| folder.driver() == FilesystemDriver::Virtiofs);
        if has_virtiofs && other.shared_memory() && !self.shared_memory() {
            self.set_shared_memory(true);
        }
        self.fit_scsi_addresses();
    }

    /// The first name on `bus` that no disk has yet, such as `vdb`.
    pub fn free_target(&self, bus: &DiskBus) -> String {
        let name = |index| match bus {
            DiskBus::Nvme => format!("nvme0n{}", index + 1),
            _ => format!("{}{}", bus_prefix(bus), letters(index)),
        };
        (0..)
            .map(name)
            .find(|name| !self.disks().any(|disk| disk.target() == Some(name)))
            .expect("there are more names than disks")
    }

    // Firmware and boot order

    /// `None` when it starts a kernel or uses firmware the forms do not know.
    pub fn firmware(&self) -> Option<Firmware> {
        let os = self.element().find("os")?;
        let feature = |name| {
            os.find("firmware")?
                .all("feature")
                .find(|feature| feature.attribute("name") == Some(name))?
                .attribute("enabled")
        };
        let can_be_secure = match feature("secure-boot") {
            Some(enabled) => enabled == "yes",
            None => os.get("loader@secure") == Some("yes"),
        };
        let uefi = if can_be_secure && feature("enrolled-keys") == Some("no") {
            Firmware::UefiWithoutKeys
        } else {
            Firmware::Uefi {
                secure_boot: can_be_secure,
            }
        };
        match os.get("@firmware") {
            Some("efi") => Some(uefi),
            Some("bios") => Some(Firmware::Bios),
            Some(_) => None,
            None if os.find("kernel").is_some() => None,
            None if os.get("loader@type") == Some("pflash") => Some(uefi),
            None if os.find("loader").is_some() => None,
            None => Some(Firmware::Bios),
        }
    }

    /// The file with the VM's UEFI settings.
    pub fn nvram(&self) -> Option<&str> {
        let nvram = self.element().find("os/nvram")?;
        match nvram.find("source") {
            Some(source) => source.attribute("file"),
            None => nvram.get(""),
        }
    }

    /// The disk or partition of the host that is there in place of a file.
    pub fn nvram_device(&self) -> Option<&str> {
        self.element().get("os/nvram/source@dev")
    }

    /// Keeps the way in which the file is written.
    pub fn set_nvram(&mut self, path: &str) {
        let nvram = self.element_mut().find_or_add("os/nvram");
        let place = if nvram.find("source").is_some() {
            "source@file"
        } else {
            ""
        };
        nvram.set(place, Some(path));
    }

    /// Lets libvirt find the right firmware image. The VM gets new UEFI
    /// settings, because the old ones can have the wrong keys.
    pub fn set_firmware(&mut self, firmware: Firmware) {
        if self.firmware() == Some(firmware) {
            return;
        }
        let new_nvram = self.nvram().and_then(new_nvram_file);
        let os = self.top_level("os");
        // libvirt stores the image it found here, and would keep using it.
        for name in ["firmware", "loader", "nvram"] {
            os.remove(name);
        }
        match firmware {
            Firmware::Bios => os.remove_attribute("firmware"),
            Firmware::Uefi { .. } | Firmware::UefiWithoutKeys => {
                os.set_attribute("firmware", "efi");
                let has_keys = firmware == Firmware::Uefi { secure_boot: true };
                let can_be_secure = has_keys || firmware == Firmware::UefiWithoutKeys;
                let feature = |name, enabled| {
                    Element::new("feature")
                        .with("@enabled", if enabled { "yes" } else { "no" })
                        .with("@name", name)
                };
                let choice = Element::new("firmware")
                    .with_child(feature("enrolled-keys", has_keys))
                    .with_child(feature("secure-boot", can_be_secure));
                os.insert_in_order(choice, OS_ORDER);
                if let Some(path) = new_nvram {
                    os.insert_in_order(Element::new("nvram").with("", &path), OS_ORDER);
                }
            }
        }
    }

    /// Starts over with new UEFI settings, in a new file. The old file stays,
    /// because only the host can delete it. Returns whether there is one.
    pub fn reset_nvram(&mut self) -> bool {
        let new = self.nvram().and_then(new_nvram_file);
        if let Some(path) = &new {
            self.set_nvram(path);
        }
        new.is_some()
    }

    /// The devices it tries to start from, in order.
    pub fn boot_order(&self) -> Vec<DeviceRef> {
        let mut ordered: Vec<(u32, DeviceRef)> = self
            .device_refs()
            .filter_map(|(device, element)| {
                Some((element.get("boot@order")?.parse().ok()?, device))
            })
            .collect();
        if !ordered.is_empty() {
            ordered.sort_by_key(|(order, _)| *order);
            return ordered.into_iter().map(|(_, device)| device).collect();
        }
        // The older way only names kinds of devices, and libvirt takes the
        // first of each.
        let os = self.element().find("os");
        os.into_iter()
            .flat_map(|os| os.all("boot"))
            .filter_map(|boot| boot.attribute("dev").map(BootClass::from))
            .filter_map(|class| {
                self.device_refs()
                    .find(|(_, element)| boot_class(element).as_ref() == Some(&class))
                    .map(|(device, _)| device)
            })
            .collect()
    }

    pub fn set_boot_order(&mut self, order: &[DeviceRef]) {
        if self.boot_order() == order {
            return;
        }
        // libvirt refuses a mix of both ways.
        if let Some(os) = self.element_mut().find_mut("os") {
            os.remove_all(|child| child.name() == "boot");
        }
        let all: Vec<_> = self.device_refs().map(|(device, _)| device).collect();
        for device in all {
            let place = order.iter().position(|other| *other == device);
            let place = place.map(|place| (place + 1).to_string());
            if let Some(element) = self.device_mut(&device) {
                element.set("boot@order", place.as_deref());
            }
        }
    }

    /// Every device with its place.
    pub fn device_refs(&self) -> impl Iterator<Item = (DeviceRef, &Element)> {
        let mut counts = std::collections::HashMap::new();
        self.devices().map(move |element| {
            let count = counts.entry(element.name()).or_insert(0);
            let device = DeviceRef::new(element.name(), *count);
            *count += 1;
            (device, element)
        })
    }

    // Processor and memory

    /// The most vCPUs it can have without a restart.
    pub fn max_vcpus(&self) -> u32 {
        let count = self.element().get("vcpu");
        count
            .and_then(|count| count.trim().parse().ok())
            .unwrap_or(1)
    }

    /// The vCPUs it starts with. In the live definition, what it has now.
    pub fn vcpus(&self) -> u32 {
        self.element()
            .get("vcpu@current")
            .and_then(|count| count.parse().ok())
            .unwrap_or_else(|| self.max_vcpus())
    }

    /// Whether a running VM got vCPUs after it started. libvirt lists each vCPU
    /// then, and only those can be taken away again.
    pub fn has_added_vcpus(&self) -> bool {
        let list = self.element().find("vcpus");
        list.is_some_and(|list| {
            list.elements().any(|vcpu| {
                vcpu.get("@enabled") == Some("yes") && vcpu.get("@hotpluggable") == Some("yes")
            })
        })
    }

    /// `max` is at least `current`, and both are at least 1.
    pub fn set_vcpus(&mut self, current: u32, max: u32) {
        let current = current.max(1);
        let max = max.max(current);
        if (current, max) == (self.vcpus(), self.max_vcpus()) {
            return;
        }
        let new_max = max != self.max_vcpus();
        let vcpu = self.top_level("vcpu");
        vcpu.set_text(&max.to_string());
        let current = (current != max).then(|| current.to_string());
        vcpu.set("@current", current.as_deref());
        // Says which vCPUs are plugged in, for the old counts.
        self.element_mut().remove("vcpus");
        if new_max {
            self.fit_topology(max);
            self.fit_numa_cells(max);
        }
    }

    /// Runs `change`, which may set other vCPU counts. NUMA cells that only
    /// differ from `original` because the maximum went down get back what fits
    /// into the new one. Otherwise a number on the way to the final one would
    /// decide which cell has which vCPUs.
    pub fn change_vcpus(&mut self, original: &Self, change: impl FnOnce(&mut Self)) {
        let follows = self.has_numa_cells_of(original);
        change(self);
        if follows && let Some(numa) = self.element_mut().find_mut("cpu/numa") {
            for (cell, old) in numa.all_mut("cell").zip(original.numa_cells()) {
                cell.set("@cpus", old.attribute("cpus"));
            }
            self.fit_numa_cells(self.max_vcpus());
        }
    }

    /// Whether the NUMA cells have the same vCPUs as in `original`, apart from
    /// those above the maximum.
    pub fn has_numa_cells_of(&self, original: &Self) -> bool {
        let max = self.max_vcpus();
        let fitting = original.numa_cells().map(|cell| {
            let cpus = cell.attribute("cpus");
            (cell.attribute("id"), cpus.and_then(|cpus| below(cpus, max)))
        });
        self.numa_cells()
            .map(|cell| {
                (
                    cell.attribute("id"),
                    cell.attribute("cpus").map(str::to_owned),
                )
            })
            .eq(fitting)
    }

    pub fn numa_cells(&self) -> impl Iterator<Item = &Element> {
        let numa = self.element().find("cpu/numa");
        numa.into_iter().flat_map(|numa| numa.all("cell"))
    }

    /// libvirt refuses cells with vCPUs that the VM does not have. New vCPUs go
    /// into the first cell, which libvirt does itself.
    fn fit_numa_cells(&mut self, vcpus: u32) {
        let Some(numa) = self.element_mut().find_mut("cpu/numa") else {
            return;
        };
        for cell in numa.all_mut("cell") {
            let cpus = cell.attribute("cpus").and_then(|cpus| below(cpus, vcpus));
            cell.set("@cpus", cpus.as_deref());
        }
    }

    /// How the guest sees its vCPUs, if that is set.
    pub fn topology(&self) -> Option<Topology> {
        let topology = self.element().find("cpu/topology")?;
        Some(Topology {
            sockets: count(topology, "sockets"),
            cores: count(topology, "cores"),
            threads: count(topology, "threads"),
        })
    }

    /// Changes the maximum of the vCPUs to what the topology adds up to. If the
    /// VM had all its vCPUs from the start, it still does. Without a topology,
    /// the counts stay.
    pub fn set_topology(&mut self, new: Option<Topology>) {
        if self.topology() == new {
            return;
        }
        let Some(new) = new else {
            let cpu = self.top_level("cpu");
            cpu.remove("topology");
            if cpu.is_empty() {
                self.element_mut().remove("cpu");
            }
            return;
        };
        let cpu = self.top_level("cpu");
        if cpu.find("topology").is_none() {
            cpu.insert_in_order(Element::new("topology"), &["model", "vendor", "topology"]);
        }
        let Some(topology) = cpu.find_mut("topology") else {
            return;
        };
        for (name, value) in [
            ("sockets", new.sockets),
            ("cores", new.cores),
            ("threads", new.threads),
        ] {
            topology.set_attribute(name, &value.max(1).to_string());
        }
        let max = ["sockets", "dies", "clusters", "cores", "threads"]
            .into_iter()
            .map(|name| count(topology, name))
            .fold(1, u32::saturating_mul);
        let current = if self.vcpus() == self.max_vcpus() {
            max
        } else {
            self.vcpus().min(max)
        };
        self.set_vcpus(current, max);
    }

    /// libvirt refuses a topology that does not add up to the vCPU count.
    fn fit_topology(&mut self, vcpus: u32) {
        let Some(topology) = self.element_mut().find_mut("cpu/topology") else {
            return;
        };
        let per_socket = ["dies", "clusters", "cores", "threads"]
            .into_iter()
            .map(|name| count(topology, name))
            .fold(1, u32::saturating_mul);
        if per_socket > 0 && vcpus.is_multiple_of(per_socket) {
            topology.set_attribute("sockets", &(vcpus / per_socket).to_string());
            return;
        }
        for name in ["sockets", "dies", "clusters", "threads"] {
            if topology.attribute(name).is_some() {
                topology.set_attribute(name, "1");
            }
        }
        topology.set_attribute("cores", &vcpus.to_string());
    }

    pub fn cpu(&self) -> CpuModel {
        let element = self.element();
        let model = || element.get("cpu/model").unwrap_or_default().to_owned();
        match element.get("cpu@mode") {
            Some("host-passthrough") => CpuModel::HostPassthrough,
            Some("host-model") => CpuModel::HostModel,
            Some("maximum") => CpuModel::Maximum,
            _ if element.find("cpu/model").is_some() => CpuModel::Custom(model()),
            _ => CpuModel::Default,
        }
    }

    /// Keeps the topology, but not the features, because each model has its own.
    pub fn set_cpu(&mut self, model: &CpuModel) {
        if self.cpu() == *model {
            return;
        }
        let cpu = self.top_level("cpu");
        for name in ["mode", "match", "check", "migratable"] {
            cpu.remove_attribute(name);
        }
        cpu.remove_all(|child| matches!(child.name(), "model" | "vendor" | "feature"));
        // libvirt refuses the host's cache for any other processor.
        if !matches!(model, CpuModel::HostPassthrough | CpuModel::Maximum)
            && cpu.get("cache@mode") == Some("passthrough")
        {
            cpu.remove("cache");
        }
        match model {
            CpuModel::Default => {
                if cpu.is_empty() {
                    self.element_mut().remove("cpu");
                }
            }
            CpuModel::HostPassthrough => cpu.set_attribute("mode", "host-passthrough"),
            CpuModel::HostModel => cpu.set_attribute("mode", "host-model"),
            CpuModel::Maximum => cpu.set_attribute("mode", "maximum"),
            CpuModel::Custom(name) => {
                cpu.set_attribute("mode", "custom");
                cpu.set_attribute("match", "exact");
                let model = Element::new("model")
                    .with("@fallback", "allow")
                    .with("", name);
                cpu.insert_in_order(model, &["model"]);
            }
        }
    }

    /// The memory it starts with, in bytes. In the live definition, what the
    /// guest has now.
    pub fn memory(&self) -> Option<u64> {
        self.element()
            .find("currentMemory")
            .and_then(|element| read_size(element, "KiB"))
            .or_else(|| self.max_memory())
    }

    /// What all memory modules have together, in bytes. libvirt counts them as
    /// part of the maximum.
    fn module_memory(&self) -> u64 {
        self.devices()
            .filter(|device| device.name() == "memory")
            .filter_map(|module| read_size(module.find("target/size")?, "KiB"))
            .fold(0, u64::saturating_add)
    }

    /// Both are in bytes, and `max` is at least `current`. With memory
    /// modules, it is also large enough to leave some memory besides them.
    pub fn set_memory(&mut self, current: u64, max: u64) {
        const LEAST_BESIDES_MODULES: u64 = 64 << 20;
        let modules = self.module_memory();
        let mut max = max.max(current);
        if modules > 0 {
            let least = modules.saturating_add(LEAST_BESIDES_MODULES);
            // It may have had less before.
            let old = self.max_memory().filter(|&old| old > modules);
            max = max.max(old.map_or(least, |old| old.min(least)));
        }
        write_size(self.top_level("memory"), max, "KiB");
        write_size(self.top_level("currentMemory"), current, "KiB");
        let root = self.element_mut();
        // The limit for adding memory modules.
        if let Some(limit) = root.find_mut("maxMemory")
            && read_size(limit, "KiB").is_some_and(|limit| limit < max)
        {
            write_size(limit, max, "KiB");
        }
        // libvirt adds up the NUMA cells and the modules, and ignores
        // <memory>. How to divide it is only clear when there is one cell.
        if let Some(numa) = root.find_mut("cpu/numa") {
            let mut cells: Vec<_> = numa.all_mut("cell").collect();
            if let [cell] = cells.as_mut_slice() {
                cell.set_attribute("memory", &(max - modules).div_ceil(1024).to_string());
                cell.set_attribute("unit", "KiB");
            }
        }
    }

    /// Whether other processes on the host can use the VM's memory, which
    /// virtiofs needs.
    pub fn shared_memory(&self) -> bool {
        self.element().get("memoryBacking/access@mode") == Some("shared")
    }

    pub fn set_shared_memory(&mut self, shared: bool) {
        if shared == self.shared_memory() {
            return;
        }
        let backing = self.top_level("memoryBacking");
        if shared {
            if backing.find("source").is_none() && backing.find("hugepages").is_none() {
                backing.set("source@type", Some("memfd"));
            }
            backing.set("access@mode", Some("shared"));
        } else {
            backing.remove("access");
            if backing.get("source@type") == Some("memfd") {
                backing.remove("source");
            }
            if backing.is_empty() {
                self.element_mut().remove("memoryBacking");
            }
        }
    }

    /// Memory that the host can also reach with a file descriptor.
    pub fn use_memfd(&mut self) {
        self.top_level("memoryBacking")
            .set("source@type", Some("memfd"));
    }

    // Channels

    pub fn has_channel(&self, name: &str) -> bool {
        self.channels().any(|channel| channel.name() == Some(name))
    }

    pub fn has_guest_agent(&self) -> bool {
        self.has_channel(Channel::GUEST_AGENT)
    }

    pub fn has_spice_agent(&self) -> bool {
        self.has_channel(Channel::SPICE_AGENT)
    }

    /// Only the definition of a running VM knows this.
    pub fn agent_connected(&self) -> bool {
        self.channels().any(|channel| {
            channel.name() == Some(Channel::GUEST_AGENT) && channel.state() == Some("connected")
        })
    }

    /// The type of each graphics device, such as `spice`, in libvirt's order.
    pub fn graphics_types(&self) -> Vec<&str> {
        self.devices()
            .filter(|device| device.name() == "graphics")
            .map(|graphics| graphics.attribute("type").unwrap_or_default())
            .collect()
    }

    /// The render node that the graphics device at `index` draws on with
    /// OpenGL. While the VM runs, libvirt also tells which one it chose itself.
    pub fn render_node(&self, index: usize) -> Option<&str> {
        let mut graphics = self.devices().filter(|device| device.name() == "graphics");
        let gl = graphics.nth(index)?.find("gl")?;
        (gl.attribute("enable") == Some("yes"))
            .then(|| gl.attribute("rendernode"))
            .flatten()
    }

    // Metadata

    /// The part of `<metadata>` that belongs to `namespace`.
    pub fn metadata(&self, namespace: &str) -> Option<&Element> {
        let root = self.element();
        let metadata = root.find("metadata")?;
        metadata
            .elements()
            .find(|child| namespace_in(child, &[metadata, root]) == Some(namespace))
    }

    /// Replaces or removes the part of `<metadata>` that belongs to `namespace`.
    pub(crate) fn set_metadata(&mut self, namespace: &str, new: Option<Element>) {
        let position = self.metadata_position(namespace);
        let Some(new) = new else {
            if let Some(position) = position {
                let metadata = self.top_level("metadata");
                let mut index = 0;
                metadata.remove_all(|_| {
                    index += 1;
                    index - 1 == position
                });
                if metadata.is_empty() {
                    self.element_mut().remove("metadata");
                }
            }
            return;
        };
        let metadata = self.top_level("metadata");
        match position.and_then(|position| metadata.elements_mut().nth(position)) {
            Some(old) => *old = new,
            None => metadata.push(new),
        }
    }

    fn metadata_position(&self, namespace: &str) -> Option<usize> {
        let ours = self.metadata(namespace)?;
        self.element()
            .find("metadata")?
            .elements()
            .position(|child| std::ptr::eq(child, ours))
    }

    /// The namespaces in `<metadata>`.
    pub(crate) fn metadata_namespaces(&self) -> Vec<&str> {
        let root = self.element();
        let Some(metadata) = root.find("metadata") else {
            return Vec::new();
        };
        metadata
            .elements()
            .filter_map(|child| namespace_in(child, &[metadata, root]))
            .collect()
    }

    /// The `<metadata>` of `namespace` in the form that
    /// `virDomainSetMetadata` wants, which adds the prefix itself.
    pub fn plain_metadata(&self, namespace: &str) -> Option<String> {
        let element = self.metadata(namespace)?;
        Some(element.without_namespace(namespace).to_string())
    }

    /// The libosinfo ID that virt-manager, GNOME Boxes and this app store.
    pub fn os_id(&self) -> Option<&str> {
        self.metadata(LIBOSINFO)?
            .elements()
            .find(|child| child.local_name() == "os")?
            .attribute("id")
    }

    pub fn set_os_id(&mut self, id: Option<&str>) {
        if id == self.os_id() {
            return;
        }
        let new = id.map(|id| {
            Element::new("libosinfo:libosinfo")
                .with("@xmlns:libosinfo", LIBOSINFO)
                .with("libosinfo:os@id", id)
        });
        self.set_metadata(LIBOSINFO, new);
    }

    /// The XML of the parts with these names, such as `vcpu` and `cpu`.
    pub fn section(&self, names: &[&str]) -> String {
        let parts = self.element().elements();
        let parts = parts.filter(|part| names.contains(&part.name()));
        parts
            .map(Element::to_pretty_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Replaces what `section` returned for the same names. Parts that are the
    /// same stay as they are.
    pub fn set_section(&mut self, names: &[&str], text: &str) -> Result<(), SectionError> {
        self.replace_parts(names, &parse_section(names, text)?);
        Ok(())
    }

    fn replace_parts(&mut self, names: &[&str], new: &Element) {
        let root = self.element_mut();
        for &name in names {
            let pretty = |element: &Element| -> Vec<String> {
                element.all(name).map(Element::to_pretty_string).collect()
            };
            if pretty(root) == pretty(new) {
                continue;
            }
            let count = (root.all(name).count(), new.all(name).count());
            if let (1, 1, Some(part)) = (count.0, count.1, new.find(name)) {
                root.replace(name, part.clone(), DOMAIN_ORDER);
                continue;
            }
            root.remove_all(|part| part.name() == name);
            for part in new.all(name) {
                root.insert_in_order(part.clone(), DOMAIN_ORDER);
            }
        }
    }

    fn boot_devices(&self) -> impl Iterator<Item = (DeviceRef, &Element)> {
        self.device_refs().filter(|(_, device)| can_boot(device))
    }

    /// The XML that decides about the boot order: `os`, and the devices that a
    /// VM can start from. Those are always there, because each can get a place
    /// in the order.
    pub fn boot_section(&self) -> String {
        let mut devices = Element::new("devices");
        for (_, device) in self.boot_devices() {
            devices.push(device.clone());
        }
        let mut text = self.section(&["os"]);
        if devices.elements().next().is_some() {
            text.push('\n');
            text.push_str(&devices.to_pretty_string());
        }
        text
    }

    /// Replaces what `boot_section` returned.
    pub fn set_boot_section(&mut self, text: &str) -> Result<(), SectionError> {
        let new = parse_section(&["os", "devices"], text)?;
        let devices: Vec<_> = new.all("devices").flat_map(Element::elements).collect();
        let old: Vec<_> = self.boot_devices().map(|(place, _)| place).collect();
        // Otherwise it is not clear which is which.
        let tags = old.iter().map(|place| place.tag.as_str());
        if !tags.eq(devices.iter().map(|device| device.name())) {
            return Err(SectionError::OtherDevices);
        }
        self.replace_parts(&["os"], &new);
        for (place, device) in old.iter().zip(devices) {
            let is_same = self
                .device(place)
                .is_some_and(|old| old.to_pretty_string() == device.to_pretty_string());
            if !is_same {
                self.replace_device(place, device.clone());
            }
        }
        Ok(())
    }

    /// What this app stored in the definition.
    pub fn app_data(&self) -> AppData {
        self.metadata(AppData::NAMESPACE)
            .map(AppData::read)
            .unwrap_or_default()
    }

    pub fn set_app_data(&mut self, data: &AppData) {
        if self.app_data() == *data {
            return;
        }
        let mut element = match self.metadata(AppData::NAMESPACE) {
            Some(element) => element.clone(),
            None => Element::new(&format!("{}:app", AppData::PREFIX))
                .with(&format!("@xmlns:{}", AppData::PREFIX), AppData::NAMESPACE),
        };
        data.write(&mut element);
        let keep = element.elements().next().is_some();
        self.set_metadata(AppData::NAMESPACE, keep.then_some(element));
    }
}

impl fmt::Display for DomainDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// `parents` are the elements around `element`, from the inside.
fn namespace_in<'a>(element: &'a Element, parents: &[&'a Element]) -> Option<&'a str> {
    let prefix = element.prefix();
    std::iter::once(element)
        .chain(parents.iter().copied())
        .find_map(|element| element.namespace(prefix))
}

/// How the vCPUs look to the guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Topology {
    pub sockets: u32,
    pub cores: u32,
    pub threads: u32,
}

/// Why a section of the definition cannot be replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionError {
    Invalid(XmlError),
    /// The part with this name belongs somewhere else.
    Stranger(String),
    /// Devices were added, removed or moved.
    OtherDevices,
}

fn parse_section(names: &[&str], text: &str) -> Result<Element, SectionError> {
    let new = Element::parse(&format!("<domain>{text}</domain>")).map_err(SectionError::Invalid)?;
    let stranger = new.elements().find(|part| !names.contains(&part.name()));
    if let Some(stranger) = stranger {
        return Err(SectionError::Stranger(stranger.name().into()));
    }
    Ok(new)
}

/// Whether a VM can start from this kind of device.
pub fn can_boot(device: &Element) -> bool {
    matches!(device.name(), "disk" | "interface" | "hostdev")
}

/// The numbers of a list such as `0-3,^2,8` that are below `end`, or `None` if
/// there are none. A list that cannot be read stays as it is.
fn below(list: &str, end: u32) -> Option<String> {
    let mut result = Vec::new();
    for item in list.split(',').map(str::trim) {
        let (first, last) = item.split_once('-').unwrap_or((item, item));
        let number = |text: &str| text.trim().trim_start_matches('^').parse::<u32>();
        let (Ok(from), Ok(to)) = (number(first), number(last)) else {
            return Some(list.to_owned());
        };
        if to < end {
            result.push(item.to_owned());
        } else if from < end.saturating_sub(1) {
            result.push(format!("{from}-{}", end - 1));
        } else if from < end {
            result.push(from.to_string());
        }
    }
    (!result.is_empty()).then(|| result.join(","))
}

/// Of a `topology` element.
fn count(topology: &Element, name: &str) -> u32 {
    let value = topology.attribute(name);
    value.and_then(|value| value.parse().ok()).unwrap_or(1)
}

fn boot_class(device: &Element) -> Option<BootClass> {
    match device.name() {
        "disk" => Some(match Disk(device).device_type() {
            Some(DiskDevice::CdRom) => BootClass::CdRom,
            Some(DiskDevice::Floppy) => BootClass::Floppy,
            _ => BootClass::HardDisk,
        }),
        "interface" => Some(BootClass::Network),
        _ => None,
    }
}

/// `web_VARS.fd` → `web_VARS-1A2B3C4D.fd`, with another number each time. Only
/// the host knows which files exist, and libvirt would use an old one as it is.
/// `None` without a folder.
pub fn new_nvram_file(path: &str) -> Option<String> {
    let name = path.rfind('/')? + 1;
    let (stem, extension) = match path[name..].rfind('.') {
        Some(dot) if dot > 0 => path.split_at(name + dot),
        _ => (path, ""),
    };
    let is_number = |text: &str| {
        let is_random = text.len() == 8
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'A'..=b'F'));
        // Older versions of this app counted.
        is_random || text.parse::<u32>().is_ok_and(|number| number > 1)
    };
    let base = stem
        .rsplit_once('-')
        .filter(|(base, number)| base.len() > name && is_number(number))
        .map_or(stem, |(base, _)| base);
    let number = random_serial();
    Some(format!("{base}-{}{extension}", &number[..8]))
}

fn bus_prefix(bus: &DiskBus) -> &'static str {
    match bus {
        DiskBus::Virtio | DiskBus::Other(_) => "vd",
        DiskBus::Scsi | DiskBus::Sata | DiskBus::Usb => "sd",
        DiskBus::Ide => "hd",
        DiskBus::Fdc => "fd",
        DiskBus::Sd => "mmcblk",
        DiskBus::Xen => "xvd",
        DiskBus::Nvme => "nvme",
    }
}

/// `vda` → `vd`, `nvme0n1` → `nvme`.
fn prefix(target: &str) -> &str {
    if target.starts_with("nvme") {
        return "nvme";
    }
    if target.starts_with("mmcblk") {
        return "mmcblk";
    }
    let letters = if target.starts_with("xvd") { 3 } else { 2 };
    target.get(..letters).unwrap_or(target)
}

/// 0 → a, 25 → z, 26 → aa.
fn letters(mut index: usize) -> String {
    let mut name = Vec::new();
    loop {
        name.push(b'a' + (index % 26) as u8);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    name.iter().rev().map(|byte| char::from(*byte)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{DiskFormat, DiskSource, NicModel, NicSource, VideoModel};

    const XML: &str = r#"<domain type='kvm' id='1'>
  <name>fedora</name>
  <title>R&amp;D box</title>
  <metadata>
    <libosinfo:libosinfo xmlns:libosinfo="http://libosinfo.org/xmlns/libvirt/domain/1.0">
      <libosinfo:os id="http://fedoraproject.org/fedora/44"/>
    </libosinfo:libosinfo>
  </metadata>
  <devices>
    <channel type='spicevmc'><target type='virtio' name='com.redhat.spice.0' state='connected'/></channel>
    <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0' state='connected'/></channel>
    <graphics type='dbus' p2p='yes'/>
    <graphics type='spice'><listen type='none'/></graphics>
  </devices>
</domain>"#;

    /// The name without its random number.
    fn stem(path: &str) -> &str {
        let (stem, rest) = path.rsplit_once('-').unwrap();
        assert_eq!(rest.trim_end_matches(".fd").len(), 8, "{path}");
        stem
    }

    #[test]
    fn new_uefi_settings_get_a_new_file() {
        for (old, new) in [
            ("/a/web_VARS.fd", "/a/web_VARS"),
            ("/a/web_VARS-2.fd", "/a/web_VARS"),
            ("/a/web_VARS-0A1B2C3D.fd", "/a/web_VARS"),
            ("/a.b/web-1", "/a.b/web-1"),
        ] {
            assert_eq!(stem(&new_nvram_file(old).unwrap()), new);
        }
        // An old file can have any number that was used before.
        let new = || new_nvram_file("/a/web_VARS.fd");
        assert_ne!(new(), new());
        assert_eq!(new_nvram_file("relative"), None);

        let mut vm = domain(
            "<os firmware='efi'><type>hvm</type><loader>/x.fd</loader>\
             <nvram template='/t.fd'>/a/web_VARS.fd</nvram></os>",
        );
        assert!(vm.reset_nvram());
        let first = vm.nvram().unwrap().to_owned();
        assert_eq!(stem(&first), "/a/web_VARS");
        assert_eq!(vm.nvram_template(), Some("/t.fd"));
        // The new firmware can need another template.
        vm.set_firmware(Firmware::Uefi { secure_boot: true });
        assert_eq!(stem(vm.nvram().unwrap()), "/a/web_VARS");
        assert_ne!(vm.nvram(), Some(first.as_str()));
        assert_eq!((vm.nvram_template(), vm.loader()), (None, None));
        vm.set_firmware(Firmware::Bios);
        assert_eq!(vm.nvram(), None);
        assert!(!vm.reset_nvram());

        // The other way to write it.
        let mut vm = domain("<os><nvram type='file'><source file='/a/web_VARS.fd'/></nvram></os>");
        assert!(vm.reset_nvram());
        let new = vm.nvram().unwrap();
        assert_eq!(stem(new), "/a/web_VARS");
        assert_eq!(vm.element().get("os/nvram/source@file"), Some(new));
        assert_eq!(vm.element().get("os/nvram"), None);
    }

    fn domain(inside: &str) -> DomainDef {
        DomainDef::parse(format!("<domain>\n  <name>a</name>\n{inside}</domain>")).unwrap()
    }

    #[test]
    fn the_render_node_belongs_to_a_display() {
        let domain = domain(
            "<devices><graphics type='spice'><gl enable='no' rendernode='/a'/></graphics>\
             <graphics type='spice'><gl enable='yes' rendernode='/b'/></graphics>\
             <graphics type='vnc'/></devices>",
        );
        assert_eq!(domain.render_node(0), None);
        assert_eq!(domain.render_node(1), Some("/b"));
        assert_eq!(domain.render_node(2), None);
        assert_eq!(domain.render_node(3), None);
    }

    #[test]
    fn summary_fields_are_read() {
        let domain = DomainDef::parse(XML).unwrap();
        assert_eq!(domain.name(), Some("fedora"));
        assert_eq!(domain.title(), Some("R&D box"));
        assert_eq!(domain.os_id(), Some("http://fedoraproject.org/fedora/44"));
        assert!(domain.agent_connected());
        assert_eq!(domain.graphics_types(), ["dbus", "spice"]);
        assert_eq!(domain.xml(), XML);
    }

    #[test]
    fn everything_but_the_root_is_optional() {
        let domain = DomainDef::parse("<domain><title> </title></domain>").unwrap();
        assert_eq!(
            (domain.name(), domain.title(), domain.os_id()),
            (None, None, None)
        );
        assert!(!domain.agent_connected());
        assert!(domain.graphics_types().is_empty());
        assert_eq!(domain.disks().count(), 0);
        assert_eq!((domain.vcpus(), domain.memory()), (1, None));
        assert_eq!(domain.cpu(), CpuModel::Default);
        assert!(domain.boot_order().is_empty());
        assert!(DomainDef::parse("<network/>").is_err());
    }

    #[test]
    fn a_configured_agent_is_not_a_connected_one() {
        let xml = XML.replace(
            "name='org.qemu.guest_agent.0' state='connected'",
            "name='org.qemu.guest_agent.0' state='disconnected'",
        );
        let domain = DomainDef::parse(xml).unwrap();
        assert!(!domain.agent_connected());
        assert!(domain.has_guest_agent());
    }

    #[test]
    fn a_section_can_be_edited_on_its_own() {
        const CPU: &[&str] = &["vcpu", "cputune", "cpu"];
        let mut domain = DomainDef::parse(
            "<domain type='kvm'>\n  <memory>9</memory>\n  <vcpu  current='1'>2</vcpu>\n  \
             <os/>\n  <cpu mode='host-model'/>\n</domain>\n",
        )
        .unwrap();
        let before = domain.xml();
        let text = domain.section(CPU);
        assert!(
            text.starts_with("<vcpu") && !text.contains("<memory>"),
            "{text}"
        );
        assert_eq!(domain.set_section(CPU, &text), Ok(()));
        assert_eq!(domain.xml(), before);

        let new = "<vcpu>7</vcpu>\n<cputune>\n  <shares>9</shares>\n</cputune>";
        assert_eq!(domain.set_section(CPU, new), Ok(()));
        assert_eq!(domain.section(CPU), new);
        assert_eq!(domain.vcpus(), 7);

        let stranger = Err(SectionError::Stranger("memory".into()));
        assert_eq!(domain.set_section(CPU, "<memory>1</memory>"), stranger);
        assert!(domain.set_section(CPU, "<vcpu>7").is_err());
        assert_eq!(domain.section(CPU), new);
    }

    #[test]
    fn the_boot_order_can_be_edited_on_its_own() {
        let mut domain = DomainDef::parse(
            "<domain>\n  <os>\n    <type>hvm</type>\n  </os>\n  <devices>\n    \
             <emulator>/qemu</emulator>\n    <disk type='file'>\n      <boot order='1'/>\n    \
             </disk>\n    <video/>\n    <interface type='user'/>\n  </devices>\n</domain>\n",
        )
        .unwrap();
        let before = domain.xml();
        let text = domain.boot_section();
        assert_eq!(
            text,
            "<os>\n  <type>hvm</type>\n</os>\n<devices>\n  <disk type='file'>\n    \
             <boot order='1'/>\n  </disk>\n  <interface type='user'/>\n</devices>"
        );
        assert_eq!(domain.set_boot_section(&text), Ok(()));
        assert_eq!(domain.xml(), before);

        let new = text
            .replace("<boot order='1'/>", "")
            .replace(
                "<interface type='user'/>",
                "<interface type='user'><boot order='1'/></interface>",
            )
            .replace("</os>", "<bootmenu enable='yes'/></os>");
        assert_eq!(domain.set_boot_section(&new), Ok(()));
        assert_eq!(domain.boot_order(), [DeviceRef::new("interface", 0)]);
        assert_eq!(domain.boot_menu(), Some(true));
        assert!(domain.xml().contains("<emulator>/qemu</emulator>\n"));
        assert_eq!(
            domain.element().find("devices").unwrap().elements().count(),
            4
        );

        let after = domain.xml();
        let fewer = Err(SectionError::OtherDevices);
        assert_eq!(domain.set_boot_section("<os/>"), fewer);
        let stranger = Err(SectionError::Stranger("cpu".into()));
        assert_eq!(domain.set_boot_section(&format!("{text}<cpu/>")), stranger);
        assert_eq!(domain.xml(), after);
    }

    #[test]
    fn app_data_survives_next_to_other_metadata() {
        let mut domain = DomainDef::parse(XML).unwrap();
        let data = AppData {
            icon: Some("server".into()),
            folder: Some("Work/Dev & test".into()),
            favourite: true,
            notes: Some("line 1\nline 2".into()),
            pending_rename: Some("new".into()),
            pending_file_name: Some("files".into()),
            rename_files: vec!["/images/a & b.qcow2".into(), "/images/c".into()],
            keep_files: vec!["/images/d".into()],
            console: None,
        };
        domain.set_app_data(&data);
        assert_eq!(domain.app_data(), data);
        assert!(domain.os_id().is_some());
        assert!(domain.xml().contains(
            "\n    <vc:app xmlns:vc='https://github.com/Mr-Tinkerer/virtual-commando/xmlns/1'>\n      \
             <vc:icon>server</vc:icon>\n"
        ));
        let again = DomainDef::parse(domain.xml()).unwrap();
        assert_eq!(again.app_data(), data);
        let plain = domain.plain_metadata(AppData::NAMESPACE).unwrap();
        assert!(plain.starts_with("<app>\n  <icon>server</icon>"), "{plain}");

        domain.set_app_data(&AppData::default());
        assert_eq!(domain.xml(), XML);
    }

    #[test]
    fn app_data_from_a_newer_version_is_kept() {
        let mut domain = domain(&format!(
            "<metadata><x:app xmlns:x='{}'><x:future a='1'/><x:icon>old</x:icon></x:app></metadata>",
            AppData::NAMESPACE
        ));
        let mut data = domain.app_data();
        assert_eq!(data.icon.as_deref(), Some("old"));
        data.icon = Some("new".into());
        domain.set_app_data(&data);
        assert!(
            domain
                .xml()
                .contains("<x:future a='1'/><x:icon>new</x:icon>")
        );
    }

    #[test]
    fn the_os_can_be_changed_and_removed() {
        let mut domain = domain("");
        let before = domain.xml();
        domain.set_os_id(Some("http://alpinelinux.org/alpinelinux/3.23"));
        assert_eq!(
            domain.os_id(),
            Some("http://alpinelinux.org/alpinelinux/3.23")
        );
        domain.set_os_id(None);
        assert_eq!(domain.xml(), before);
    }

    #[test]
    fn usb_controllers_change_with_all_their_parts() {
        let mut domain = domain(
            "<devices>\
             <controller type='usb' index='0' model='ich9-uhci1'><master startport='0'/></controller>\
             <controller type='usb' index='0' model='ich9-ehci1'><address type='pci'/></controller>\
             <controller type='usb' index='0' model='ich9-uhci2'><master startport='2'/></controller>\
             <controller type='usb' index='1' model='ich9-uhci1'><master startport='0'/></controller>\
             <input type='tablet' bus='usb'><address type='usb' bus='0' port='1'/></input>\
             <input type='mouse' bus='usb'><address type='usb' bus='0' port='5.1'/></input>\
             </devices>",
        );
        let models = |domain: &DomainDef| -> Vec<String> {
            let models = domain
                .controllers()
                .map(|c| c.model().unwrap_or("-").to_owned());
            models.collect()
        };
        let addresses = |domain: &DomainDef| {
            let inputs = domain.devices().filter(|device| device.name() == "input");
            inputs
                .filter(|input| input.find("address").is_some())
                .count()
        };
        let place = domain.set_usb_model(&DeviceRef::new("controller", 1), Some("qemu-xhci"));
        assert_eq!(place, DeviceRef::new("controller", 0));
        assert_eq!(models(&domain), ["qemu-xhci", "ich9-uhci1"]);
        let main = domain.controllers().next().unwrap();
        assert_eq!(main.ports(), Some(15));
        assert!(main.element().find("address").is_none());
        assert_eq!(addresses(&domain), 2);
        domain.set_usb_ports(&place, 4);
        assert_eq!(addresses(&domain), 1);

        let place = domain.set_usb_model(&place, Some("ich9-ehci1"));
        assert_eq!(models(&domain).len(), 5);
        assert_eq!(domain.controllers().next().unwrap().ports(), None);
        let parts = domain
            .controllers()
            .filter(|c| c.is_companion() && c.index() == Some(0));
        assert_eq!(
            parts.filter_map(|c| c.first_port()).collect::<Vec<_>>(),
            [0, 2, 4]
        );
        domain.remove_usb_controller(&place);
        assert_eq!(models(&domain), ["ich9-uhci1"]);
    }

    #[test]
    fn acceleration_goes_with_the_last_opengl() {
        let mut domain = domain(
            "<devices><graphics type='dbus' p2p='yes'><gl enable='yes'/></graphics>\
             <video><model type='virtio' heads='1'><acceleration accel3d='yes'/></model></video></devices>",
        );
        let has_3d = |domain: &DomainDef| domain.videos().next().unwrap().accel_3d();
        domain.fit_acceleration();
        assert_eq!(has_3d(&domain), Some(true));
        // Without an address, SPICE has OpenGL too.
        domain.set_graphics_kind(&DeviceRef::new("graphics", 0), &GraphicsType::Spice);
        assert_eq!((domain.has_gl(), has_3d(&domain)), (true, Some(true)));
        domain.remove_graphics(&DeviceRef::new("graphics", 0));
        assert_eq!(has_3d(&domain), None);
        assert!(!domain.xml().contains("acceleration"), "{}", domain.xml());
    }

    #[test]
    fn only_one_graphics_card_is_the_main_one() {
        let mut domain = domain(
            "<devices><video><model type='virtio' primary='yes'/></video>\
             <video><model type='qxl'/></video></devices>",
        );
        assert_eq!(domain.main_video(), 0);
        domain.set_main_video(1);
        assert_eq!(domain.main_video(), 1);
        assert_eq!(domain.xml().matches("primary=").count(), 1);
    }

    #[test]
    fn the_console_follows_the_first_serial_port() {
        let mut domain = domain(
            "<devices><serial type='pty'><target type='isa-serial' port='0'/></serial>\
             <console type='pty' tty='/dev/pts/1'><source path='/dev/pts/1'/><target type='serial' port='0'/></console>\
             <console type='pty'><target type='virtio' port='1'/></console></devices>",
        );
        let serial = DeviceRef::new("serial", 0);
        let mut port = CharDevice(domain.device_mut(&serial).unwrap());
        port.set_kind(&crate::CharKind::File);
        port.set_path(Some("/a.log"));
        domain.fit_serial_console();
        let console = domain.consoles().next().unwrap();
        assert_eq!(console.path(), Some("/a.log"));
        assert!(console.is_serial_console() && console.element().attribute("tty").is_none());

        domain.remove_device(&serial);
        domain.fit_serial_console();
        assert_eq!(domain.consoles().count(), 1);
        assert!(!domain.consoles().next().unwrap().is_serial_console());
    }

    #[test]
    fn controllers_know_their_disks() {
        let domain = domain(
            "<devices><disk><target dev='sda' bus='sata'/><address type='drive' controller='0'/></disk>\
             <disk><target dev='sdb' bus='sata'/><address type='drive' controller='1'/></disk>\
             <disk><target dev='sdc' bus='scsi'/></disk>\
             <controller type='sata' index='0'/><controller type='sata' index='1'/>\
             <controller type='scsi' index='0'/></devices>",
        );
        let on: Vec<_> = domain
            .controllers()
            .map(|it| domain.disks_on(&it))
            .collect();
        assert_eq!(on, [["sda"], ["sdb"], ["sdc"]]);
    }

    #[test]
    fn all_watchdogs_do_the_same() {
        let mut domain = domain(
            "<os><type machine='pc-q35-9.0'>hvm</type></os>\
             <devices><watchdog model='itco' action='reset'/><watchdog model='i6300esb'/></devices>",
        );
        assert!(domain.is_q35() && !domain.is_i440fx());
        domain.set_watchdog_action(&WatchdogAction::Pause);
        assert_eq!(domain.xml().matches("action='pause'").count(), 2);
    }

    #[test]
    fn nothing_uses_a_sound_output_that_is_gone() {
        let mut domain = domain(
            "<devices><graphics type='vnc'><audio id='2'/></graphics>\
             <sound model='usb'><audio id='2'/></sound><sound model='ac97'><audio id='1'/></sound>\
             <audio id='1' type='none'/><audio id='2' type='file' path='/a.wav'/></devices>",
        );
        assert_eq!(domain.free_audio_id(), 3);
        domain.remove_audio(&DeviceRef::new("audio", 1));
        assert_eq!(domain.free_audio_id(), 2);
        assert!(!domain.xml().contains("id='2'"), "{}", domain.xml());
        assert!(domain.xml().contains("<audio id='1'/></sound>"));
    }

    #[test]
    fn another_kind_of_display_keeps_who_can_connect() {
        let mut domain = domain(
            "<devices><graphics type='spice' port='5905' autoport='no' listen='0.0.0.0' passwd='secret'>\
             <listen type='address' address='0.0.0.0'/><image compression='off'/></graphics>\
             <channel type='spicevmc'><target type='virtio' name='com.redhat.spice.0'/></channel>\
             <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0'/></channel>\
             <redirdev bus='usb' type='spicevmc'/><audio id='1' type='spice'/></devices>",
        );
        let place = DeviceRef::new("graphics", 0);
        domain.set_graphics_kind(&place, &GraphicsType::Vnc);
        let get = |domain: &DomainDef| Graphics(domain.device(&place).unwrap().clone());
        let vnc = get(&domain);
        assert_eq!(vnc.kind(), Some(GraphicsType::Vnc));
        assert_eq!(vnc.address(), Some("0.0.0.0"));
        assert_eq!(vnc.fixed_port(), Some(5905));
        assert_eq!(vnc.password(), Some("secret"));
        assert!(vnc.element().find("image").is_none());
        assert_eq!(domain.channels().count(), 1);
        assert!(domain.devices().all(|device| device.name() != "redirdev"));
        let audio = domain.device(&DeviceRef::new("audio", 0)).unwrap();
        assert_eq!(audio.attribute("type"), Some("none"));

        domain.set_graphics_kind(&place, &GraphicsType::Spice);
        assert_eq!(domain.channels().count(), 2);
        let audio = domain.device(&DeviceRef::new("audio", 0)).unwrap();
        assert_eq!(audio.attribute("type"), Some("spice"));

        domain.set_graphics_kind(&place, &GraphicsType::DBus);
        let dbus = get(&domain);
        assert_eq!((dbus.peer_to_peer(), dbus.password()), (Some(true), None));
        assert_eq!(dbus.listen_type(), None);
        let agent = |domain: &DomainDef| {
            let mut channels = domain.channels();
            let agent = channels.find(|channel| channel.name() == Some(Channel::SPICE_AGENT));
            agent.and_then(|agent| agent.element().attribute("type").map(str::to_owned))
        };
        assert_eq!(agent(&domain).as_deref(), Some("qemu-vdagent"));
        let audio = domain.device(&DeviceRef::new("audio", 0)).unwrap();
        assert_eq!(audio.attribute("type"), Some("dbus"));
        domain.set_graphics_kind(&place, &GraphicsType::Spice);
        assert_eq!(agent(&domain).as_deref(), Some("spicevmc"));
        assert_eq!(get(&domain).listen_type(), Some("none"));
        domain.set_graphics_kind(&place, &GraphicsType::Vnc);
        assert_eq!(agent(&domain), None);
        domain.set_graphics_kind(&place, &GraphicsType::Spice);
        let change = |domain: &mut DomainDef, change: fn(&mut Graphics<&mut Element>)| {
            change(&mut Graphics(domain.device_mut(&place).unwrap()));
        };
        change(&mut domain, |spice| {
            spice.set_password(Some("longer than eight"));
            spice.set_listen_kind("none");
            spice.set_gl(Some(true));
        });
        let spice = get(&domain);
        assert_eq!((spice.address(), spice.fixed_port()), (None, None));
        assert_eq!(spice.auto_port(), None);
        change(&mut domain, |spice| spice.set_listen_kind("address"));
        let spice = get(&domain);
        assert_eq!((spice.gl(), spice.auto_port()), (None, Some(true)));
        domain.set_graphics_kind(&place, &GraphicsType::Vnc);
        assert_eq!(get(&domain).password(), None);
    }

    #[test]
    fn a_second_kind_of_display_goes_next_to_the_first() {
        let mut vm = domain(
            "<devices><graphics type='spice' passwd='x'/><audio id='1' type='spice'/></devices>",
        );
        let before = vm.xml();
        vm.add_graphics_kind(&GraphicsType::Spice);
        assert_eq!(vm.xml(), before);
        vm.add_graphics_kind(&GraphicsType::DBus);
        assert_eq!(vm.graphics_types(), ["spice", "dbus"]);
        let dbus = vm.graphics().nth(1).unwrap();
        assert_eq!(dbus.peer_to_peer(), Some(true));
        // The sound stays where it is.
        let audio = vm.device(&DeviceRef::new("audio", 0)).unwrap();
        assert_eq!(audio.attribute("type"), Some("spice"));

        // With OpenGL, there can only be one.
        let mut vm = domain(
            "<devices><graphics type='spice'><listen type='none'/><gl enable='yes'/></graphics></devices>",
        );
        vm.add_graphics_kind(&GraphicsType::DBus);
        assert_eq!(vm.graphics_types(), ["dbus"]);
        assert!(vm.has_gl());
        vm.add_graphics_kind(&GraphicsType::Spice);
        assert_eq!(vm.graphics_types(), ["spice"]);
    }

    #[test]
    fn a_muted_output_stays_silent() {
        let place = DeviceRef::new("graphics", 0);
        let sound = |domain: &DomainDef| -> Vec<String> {
            let kinds = domain.audios().map(|audio| audio.0.get("@type"));
            kinds.flatten().map(str::to_owned).collect()
        };
        let vm = |kind: &str, audio: &str| {
            domain(&format!(
                "<devices><graphics type='{kind}'/>{audio}</devices>"
            ))
        };
        let muted = "<audio id='1' type='none'/>";
        let mut spice = vm("spice", muted);
        spice.set_graphics_kind(&place, &GraphicsType::DBus);
        assert_eq!(sound(&spice), ["none"]);
        let mut both = vm("spice", &format!("{muted}<audio id='2' type='spice'/>"));
        both.set_graphics_kind(&place, &GraphicsType::DBus);
        assert_eq!(sound(&both), ["none", "dbus"]);
        // The other output has the sound already.
        let mut host = vm("vnc", &format!("{muted}<audio id='2' type='pipewire'/>"));
        host.set_graphics_kind(&place, &GraphicsType::Spice);
        assert_eq!(sound(&host), ["none", "pipewire"]);
        // VNC has no sound that anybody could turn off.
        let mut vnc = vm("vnc", muted);
        vnc.set_graphics_kind(&place, &GraphicsType::Spice);
        assert_eq!(sound(&vnc), ["spice"]);
    }

    #[test]
    fn disks_get_free_names_and_the_right_controller() {
        let mut domain = domain("");
        let new = |bus| Disk::new(DiskDevice::Disk, bus, DiskFormat::Qcow2);
        let first = domain.add_disk(new(DiskBus::Virtio));
        domain.add_disk(new(DiskBus::Virtio));
        domain.add_disk(new(DiskBus::Sata));
        domain.add_disk(new(DiskBus::Nvme));
        assert_eq!(domain.controllers().count(), 1);
        domain.add_disk(new(DiskBus::Scsi));
        let targets: Vec<_> = domain
            .disks()
            .map(|disk| disk.target().unwrap().to_owned())
            .collect();
        assert_eq!(targets, ["vda", "vdb", "sda", "nvme0n1", "sdb"]);
        assert_eq!(domain.controllers().count(), 2);
        assert_eq!(domain.free_target(&DiskBus::Nvme), "nvme0n2");

        domain.set_disk_bus(&first, DiskBus::Sata);
        domain.set_disk_bus(&first, DiskBus::Usb);
        let disk = domain.disks().next().unwrap();
        assert_eq!(
            (disk.target(), disk.bus()),
            (Some("sdc"), Some(DiskBus::Usb))
        );

        domain.remove_device(&first);
        assert_eq!(domain.disks().next().unwrap().target(), Some("vdb"));
        assert_eq!(domain.free_target(&DiskBus::Virtio), "vda");
    }

    #[test]
    fn the_main_graphics_card_stays_the_main_one() {
        let mut vm = domain(
            "<devices><video><model type='virtio'/></video>\
             <video><model type='virtio' heads='2'/></video></devices>",
        );
        let set = |vm: &mut DomainDef, index, model| {
            vm.videos_mut().nth(index).unwrap().set_model(&model);
        };
        let primary = |vm: &DomainDef| vm.videos().map(|it| it.primary()).collect::<Vec<_>>();
        set(&mut vm, 0, VideoModel::Bochs);
        assert_eq!(primary(&vm), [None, None], "nobody chose one");
        vm.set_main_video(1);
        for model in [VideoModel::Qxl, VideoModel::Vga] {
            set(&mut vm, 1, model);
            assert_eq!(primary(&vm), [None, Some(true)]);
            assert_eq!(vm.main_video(), 1);
        }
    }

    #[test]
    fn scsi_disks_get_places_that_the_controller_has() {
        let mut vm = domain("");
        let new = |bus| Disk::new(DiskDevice::Disk, bus, DiskFormat::Qcow2);
        vm.add_disk(new(DiskBus::Sata));
        for _ in 0..2 {
            vm.add_disk(new(DiskBus::Scsi));
        }
        let places = |vm: &DomainDef| -> Vec<_> {
            let scsi = vm.disks().filter(|disk| disk.bus() == Some(DiskBus::Scsi));
            let place = |disk: Disk<&Element>| {
                let number = |name| disk.element().get(&format!("address@{name}"))?.parse().ok();
                Some((number("target")?, number("unit")?))
            };
            scsi.map(place).collect::<Vec<Option<(u32, u32)>>>()
        };
        assert_eq!(places(&vm), [None, None], "libvirt picks them");
        let mut controllers = vm.device_refs();
        let is_scsi = |device: &Element| device.get("@type") == Some("scsi");
        let controller = controllers.find(|(_, it)| is_scsi(it)).unwrap().0;
        drop(controllers);

        vm.set_controller_model(&controller, Some("vmpvscsi"));
        assert_eq!(places(&vm), [Some((0, 0)), Some((1, 0))]);
        // One that comes later.
        vm.add_disk(new(DiskBus::Scsi));
        let sata = DeviceRef::new("disk", 0);
        vm.set_disk_bus(&sata, DiskBus::Scsi);
        let targets = [3, 0, 1, 2].map(|target| Some((target, 0)));
        assert_eq!(places(&vm), targets);
        vm.set_controller_model(&controller, Some("lsisas1068"));
        assert_eq!(places(&vm), targets, "they are right already");
        vm.set_controller_model(&controller, Some("virtio-scsi"));
        assert_eq!(places(&vm), targets, "it works with both");
        // This one has no targets.
        vm.set_controller_model(&controller, Some("lsilogic"));
        let units = [1, 0, 2, 3].map(|unit| Some((0, unit)));
        assert_eq!(places(&vm), units);

        // As libvirt stores them.
        vm.set_controller_model(&controller, Some("vmpvscsi"));
        assert!(places(&vm).iter().flatten().all(|(_, unit)| *unit == 0));
    }

    #[test]
    fn a_disk_only_keeps_the_options_of_its_bus() {
        let everything = "  <devices>\n    <disk type='file' device='disk'>\n      \
             <driver name='qemu' type='qcow2' cache='none' discard='unmap' queues='2' \
             queue_size='128' iothread='1' event_idx='on' ioeventfd='on' packed='on' \
             page_per_vq='on' iommu='on' ats='on'><iothreads><iothread id='1'/></iothreads>\
             <statistics><statistic interval='1'/></statistics></driver>\n      \
             <target dev='xvda' bus='xen' removable='on' rotation_rate='1' dpofua='on'/>\n      \
             <geometry cyls='1' heads='2' secs='3' trans='lba'/>\n      \
             <serial>S</serial>\n      <wwn>5000c50015ea71ad</wwn>\n      \
             <vendor>V</vendor>\n      <product>P</product>\n    </disk>\n  </devices>\n";
        let place = DeviceRef::new("disk", 0);
        // As libvirt 12.0 accepts them.
        for (bus, count, expected) in [
            (DiskBus::Virtio, 10, "statistics geometry"),
            (
                DiskBus::Scsi,
                0,
                "statistics geometry removable rotation dpofua wwn vendor product",
            ),
            (DiskBus::Sata, 0, "statistics geometry rotation product"),
            (
                DiskBus::Ide,
                0,
                "statistics geometry trans rotation wwn product",
            ),
            (DiskBus::Usb, 0, "statistics removable"),
            (DiskBus::Nvme, 0, "geometry"),
        ] {
            let mut domain = domain(everything);
            domain.set_disk_bus(&place, bus.clone());
            let disk = domain.device(&place).unwrap();
            let virtio = [
                "@queues",
                "@queue_size",
                "@iothread",
                "/iothreads/iothread@id",
                "@event_idx",
                "@ioeventfd",
                "@packed",
                "@page_per_vq",
                "@iommu",
                "@ats",
            ];
            let has = |path: &&str| disk.get(&format!("driver{path}")).is_some();
            assert_eq!(virtio.iter().filter(|path| has(path)).count(), count);
            let others = [
                ("statistics", "driver/statistics/statistic@interval"),
                ("geometry", "geometry@cyls"),
                ("trans", "geometry@trans"),
                ("removable", "target@removable"),
                ("rotation", "target@rotation_rate"),
                ("dpofua", "target@dpofua"),
                ("wwn", "wwn"),
                ("vendor", "vendor"),
                ("product", "product"),
            ];
            let left = others.iter().filter(|(_, path)| disk.get(path).is_some());
            let left: Vec<_> = left.map(|(name, _)| *name).collect();
            assert_eq!(left.join(" "), expected, "{bus:?}");
            // Every bus has these.
            assert_eq!(disk.get("driver@cache"), Some("none"));
            assert_eq!(disk.get("driver@discard"), Some("unmap"));
        }
    }

    #[test]
    fn a_disk_gets_its_options_back_with_its_bus() {
        let new = |device: &str, driver: &str, target: &str, more: &str| {
            domain(&format!(
                "  <devices>\n    <disk type='file' device='{device}'>\n      <driver name='qemu'{driver}/>\n      \
                 <target dev='sda' {target}/>\n      {more}\n    </disk>\n  </devices>\n"
            ))
        };
        let place = DeviceRef::new("disk", 0);
        let go = |domain: &mut DomainDef, saved: &Element, buses: &[DiskBus]| {
            for bus in buses {
                Disk(domain.device_mut(&place).unwrap()).restore_options(saved, bus);
                domain.set_disk_bus(&place, bus.clone());
            }
            domain.device(&place).unwrap().clone()
        };

        let mut virtio = new("disk", " iothread='1' queues='2'", "bus='virtio'", "");
        let saved = virtio.device(&place).unwrap().clone();
        let disk = go(&mut virtio, &saved, &[DiskBus::Sata, DiskBus::Usb]);
        assert_eq!(disk.get("driver@iothread"), None);
        let disk = go(&mut virtio, &saved, &[DiskBus::Virtio]);
        assert_eq!(disk.get("driver@iothread"), Some("1"));
        assert_eq!(disk.get("driver@queues"), Some("2"));

        // Only what the new bus has, also of an element that went away.
        let geometry = "<geometry cyls='1' heads='2' secs='3' trans='lba'/>";
        let mut ide = new("disk", "", "bus='ide' rotation_rate='1'", geometry);
        let saved = ide.device(&place).unwrap().clone();
        let disk = go(&mut ide, &saved, &[DiskBus::Usb, DiskBus::Sata]);
        assert_eq!(disk.get("geometry@cyls"), Some("1"));
        assert_eq!(disk.get("geometry@trans"), None);
        assert_eq!(disk.get("target@rotation_rate"), Some("1"));
        let disk = go(&mut ide, &saved, &[DiskBus::Ide]);
        assert_eq!(disk.get("geometry@trans"), Some("lba"));

        // What was removed on a bus that has it stays away.
        let mut scsi = new("disk", "", "bus='scsi' removable='on'", "<wwn>1</wwn>");
        let saved = scsi.device(&place).unwrap().clone();
        scsi.device_mut(&place).unwrap().set("wwn", None);
        let disk = go(&mut scsi, &saved, &[DiskBus::Ide, DiskBus::Scsi]);
        assert_eq!(disk.get("wwn"), None);
        assert_eq!(disk.get("target@removable"), Some("on"));

        // A SCSI drive always has removable media, so libvirt refuses to say so.
        let mut drive = new("cdrom", "", "bus='usb' removable='on'", "");
        let saved = drive.device(&place).unwrap().clone();
        let disk = go(&mut drive, &saved, &[DiskBus::Scsi]);
        assert_eq!(disk.get("target@removable"), None);
    }

    #[test]
    fn names_go_on_after_z() {
        let names = [0, 25, 26, 51, 52, 701, 702].map(letters);
        assert_eq!(names, ["a", "z", "aa", "az", "ba", "zz", "aaa"]);
    }

    #[test]
    fn firmware_changes_forget_the_old_image() {
        let mut domain = domain(
            "  <os firmware='efi'>\n    <type arch='x86_64' machine='q35'>hvm</type>\n    \
             <firmware>\n      <feature enabled='yes' name='enrolled-keys'/>\n      \
             <feature enabled='yes' name='secure-boot'/>\n    </firmware>\n    \
             <loader readonly='yes' secure='yes' type='pflash'>/code.fd</loader>\n    \
             <nvram template='/vars.fd'>/a_VARS.fd</nvram>\n  </os>\n",
        );
        let secure = Firmware::Uefi { secure_boot: true };
        let uefi = Firmware::Uefi { secure_boot: false };
        let before = domain.xml();
        assert_eq!(domain.firmware(), Some(secure));
        assert_eq!(domain.nvram_template(), Some("/vars.fd"));
        domain.set_firmware(secure);
        assert_eq!(domain.xml(), before);

        domain.set_firmware(uefi);
        assert_eq!(domain.firmware(), Some(uefi));
        assert_eq!(domain.loader(), None);
        // The old file has keys that turn Secure Boot on.
        assert_eq!(stem(domain.nvram().unwrap()), "/a_VARS");
        assert_eq!(domain.nvram_template(), None);
        domain.set_firmware(Firmware::UefiWithoutKeys);
        assert_eq!(domain.firmware(), Some(Firmware::UefiWithoutKeys));
        assert_eq!(stem(domain.nvram().unwrap()), "/a_VARS");
        domain.set_firmware(Firmware::Bios);
        assert_eq!(
            domain.element().find("os").unwrap().to_string(),
            "<os>\n    <type arch='x86_64' machine='q35'>hvm</type>\n  </os>"
        );
        assert_eq!(domain.firmware(), Some(Firmware::Bios));
    }

    #[test]
    fn firmware_set_by_hand_is_recognized() {
        let firmware = |os: &str| domain(&format!("<os>{os}</os>")).firmware();
        let uefi = |secure_boot| Some(Firmware::Uefi { secure_boot });
        assert_eq!(firmware("<loader type='pflash'>/x</loader>"), uefi(false));
        assert_eq!(
            firmware("<loader type='pflash' secure='yes'>/x</loader>"),
            uefi(true)
        );
        // What libvirt stores for plain UEFI on Arch.
        let no_keys = "<firmware><feature enabled='no' name='enrolled-keys'/>\
                       <feature enabled='yes' name='secure-boot'/></firmware>\
                       <loader type='pflash' secure='yes'>/x</loader>";
        assert_eq!(firmware(no_keys), Some(Firmware::UefiWithoutKeys));
        assert_eq!(firmware("<loader>/hvmloader</loader>"), None);
        assert_eq!(firmware("<kernel>/vmlinuz</kernel>"), None);
    }

    #[test]
    fn the_boot_order_moves_to_the_devices() {
        let mut domain = domain(
            "<os><boot dev='cdrom'/><boot dev='hd'/></os><devices>\
             <disk device='disk'/><disk device='cdrom'/><disk device='disk'/><interface/></devices>",
        );
        let [disk, cdrom] = [0, 1].map(|index| DeviceRef::new("disk", index));
        let nic = DeviceRef::new("interface", 0);
        assert_eq!(domain.boot_order(), [cdrom.clone(), disk.clone()]);
        let before = domain.xml();
        domain.set_boot_order(&[cdrom, disk.clone()]);
        assert_eq!(domain.xml(), before);

        domain.set_boot_order(&[nic.clone(), disk.clone()]);
        assert_eq!(domain.boot_order(), [nic, disk]);
        assert!(domain.element().find("os/boot").is_none());
        assert!(domain.disks().nth(1).unwrap().boot_order().is_none());
        domain.set_boot_order(&[]);
        assert!(domain.boot_order().is_empty());
    }

    #[test]
    fn vcpus_and_topology_stay_consistent() {
        let mut domain = domain(
            "<vcpu placement='static'>4</vcpu><vcpus><vcpu id='0'/></vcpus>\
             <cpu><topology sockets='1' dies='1' cores='2' threads='2'/></cpu>",
        );
        assert_eq!((domain.vcpus(), domain.max_vcpus()), (4, 4));
        domain.set_vcpus(2, 8);
        assert_eq!((domain.vcpus(), domain.max_vcpus()), (2, 8));
        assert!(domain.element().find("vcpus").is_none());
        assert!(domain.xml().contains(
            "<vcpu placement='static' current='2'>8</vcpu>\
             <cpu><topology sockets='2' dies='1' cores='2' threads='2'/></cpu>"
        ));
        domain.set_vcpus(3, 3);
        assert!(domain.xml().contains(
            "<vcpu placement='static'>3</vcpu>\
             <cpu><topology sockets='1' dies='1' cores='3' threads='1'/></cpu>"
        ));
        domain.set_vcpus(6, 2);
        assert_eq!((domain.vcpus(), domain.max_vcpus()), (6, 6));
    }

    #[test]
    fn added_vcpus_are_found() {
        let has_added = |second: &str| {
            domain(&format!(
                "<vcpu current='2'>3</vcpu><vcpus>\
                 <vcpu id='0' enabled='yes' hotpluggable='no' order='1'/>\
                 <vcpu id='1' {second}/>\
                 <vcpu id='2' enabled='no' hotpluggable='yes'/></vcpus>"
            ))
            .has_added_vcpus()
        };
        assert!(has_added("enabled='yes' hotpluggable='yes' order='2'"));
        assert!(!has_added("enabled='yes' hotpluggable='no' order='2'"));
        assert!(!domain("<vcpu current='2'>4</vcpu>").has_added_vcpus());
    }

    #[test]
    fn the_topology_sets_the_maximum() {
        let topology = |sockets, cores, threads| {
            Some(Topology {
                sockets,
                cores,
                threads,
            })
        };
        let mut domain = domain("<vcpu>1</vcpu>");
        let before = domain.xml();
        assert_eq!(domain.topology(), None);
        domain.set_topology(topology(1, 4, 2));
        assert_eq!(domain.topology(), topology(1, 4, 2));
        assert_eq!((domain.vcpus(), domain.max_vcpus()), (8, 8));
        domain.set_vcpus(2, 8);
        domain.set_topology(topology(2, 4, 2));
        assert_eq!((domain.vcpus(), domain.max_vcpus()), (2, 16));
        domain.set_topology(topology(1, 1, 1));
        assert_eq!((domain.vcpus(), domain.max_vcpus()), (1, 1));
        domain.set_topology(None);
        assert_eq!(domain.xml(), before);

        // What the app does not know still counts.
        let mut domain = self::domain(
            "<vcpu>4</vcpu><cpu mode='host-model'>\
             <topology sockets='1' dies='2' cores='2' threads='1'/><feature name='x'/></cpu>",
        );
        domain.set_topology(topology(1, 2, 2));
        assert_eq!(domain.max_vcpus(), 8);
        assert!(domain.xml().contains("dies='2'"));
        domain.set_topology(None);
        assert_eq!(domain.cpu(), CpuModel::HostModel);
    }

    #[test]
    fn numa_cells_only_have_vcpus_that_exist() {
        let cells = |domain: &DomainDef| -> Vec<Option<String>> {
            let cells = domain.numa_cells();
            cells
                .map(|cell| cell.attribute("cpus").map(str::to_owned))
                .collect()
        };
        let some = |cpus: &str| Some(cpus.to_owned());
        let mut one = domain(
            "<vcpu>4</vcpu><cpu><topology sockets='1' cores='4' threads='1'/>\
             <numa><cell id='0' cpus='0-3' memory='1048576' unit='KiB'/></numa></cpu>",
        );
        let mut smaller_topology = one.clone();
        one.set_vcpus(2, 4);
        assert_eq!(cells(&one), [some("0-3")]);
        one.set_vcpus(2, 2);
        assert_eq!(cells(&one), [some("0-1")]);
        smaller_topology.set_topology(Some(Topology {
            sockets: 1,
            cores: 1,
            threads: 1,
        }));
        assert_eq!(cells(&smaller_topology), [some("0")]);

        let original = domain(
            "<vcpu>8</vcpu><cpu><numa><cell id='0' cpus='0-2,6' memory='1'/>\
             <cell id='1' cpus='3-5,7' memory='1'/><cell id='2' memory='1'/></numa></cpu>",
        );
        let mut several = original.clone();
        // Numbers on the way to the last one leave nothing behind.
        for (max, expected) in [
            (7, [some("0-2,6"), some("3-5"), None]),
            (5, [some("0-2"), some("3-4"), None]),
            (2, [some("0-1"), None, None]),
            (4, [some("0-2"), some("3"), None]),
            (9, [some("0-2,6"), some("3-5,7"), None]),
        ] {
            several.change_vcpus(&original, |domain| domain.set_vcpus(max, max));
            assert_eq!(cells(&several), expected, "{max}");
            assert!(several.has_numa_cells_of(&original));
        }
        several.change_vcpus(&original, |domain| domain.set_vcpus(8, 8));
        assert_eq!(crate::diff(&several, &original), []);

        // Cells that someone changed do not go back.
        let mut changed = original.clone();
        let numa = changed.element_mut().find_mut("cpu/numa").unwrap();
        for (cell, cpus) in numa.all_mut("cell").zip(["0-3", "4-7"]) {
            cell.set("@cpus", Some(cpus));
        }
        changed.change_vcpus(&original, |domain| domain.set_vcpus(6, 6));
        assert_eq!(cells(&changed), [some("0-3"), some("4-5"), None]);
        assert!(!changed.has_numa_cells_of(&original));
    }

    #[test]
    fn numbers_below_a_limit() {
        for (list, expected) in [
            ("0-7", Some("0-3")),
            ("0-7,^2", Some("0-3,^2")),
            ("0-7,^6", Some("0-3")),
            ("3-4", Some("3")),
            ("1, 3,5", Some("1,3")),
            ("4-7", None),
            ("4294967295", None),
            ("x", Some("x")),
        ] {
            assert_eq!(below(list, 4).as_deref(), expected, "{list}");
        }
    }

    #[test]
    fn cpu_models_keep_the_topology() {
        let mut domain = domain("<cpu><topology sockets='1' cores='1' threads='1'/></cpu>");
        let before = domain.xml();
        for model in [
            CpuModel::HostPassthrough,
            CpuModel::Custom("EPYC".into()),
            CpuModel::HostModel,
            CpuModel::Maximum,
        ] {
            domain.set_cpu(&model);
            assert_eq!(domain.cpu(), model);
            assert!(domain.element().find("cpu/topology").is_some());
        }
        domain.set_cpu(&CpuModel::Default);
        assert_eq!(domain.xml(), before);
    }

    #[test]
    fn only_the_hosts_cpu_keeps_the_hosts_cache() {
        let vm = |cache: &str| {
            domain(&format!(
                "<cpu mode='host-passthrough'><cache mode='{cache}'/></cpu>"
            ))
        };
        let custom = CpuModel::Custom("EPYC".into());
        for (model, keeps) in [
            (CpuModel::Maximum, true),
            (CpuModel::HostModel, false),
            (custom, false),
            (CpuModel::Default, false),
        ] {
            let mut host = vm("passthrough");
            host.set_cpu(&model);
            assert_eq!(host.element().find("cpu/cache").is_some(), keeps);
            let mut disabled = vm("disable");
            disabled.set_cpu(&model);
            assert!(disabled.element().find("cpu/cache").is_some());
        }
    }

    #[test]
    fn memory_is_in_bytes() {
        let mut domain = domain("<memory unit='GiB'>4</memory>");
        assert_eq!(domain.memory(), Some(4 << 30));
        domain.set_memory(2 << 30, 8 << 30);
        assert_eq!(domain.memory(), Some(2 << 30));
        assert_eq!(domain.max_memory(), Some(8 << 30));
        assert!(domain.xml().contains("<memory unit='GiB'>8</memory>"));
        domain.set_memory(9 << 30, 1 << 30);
        assert_eq!(domain.max_memory(), Some(9 << 30));
    }

    #[test]
    fn memory_modules_are_part_of_the_memory() {
        const MIB: u64 = 1 << 20;
        let mut domain = domain(
            "<maxMemory slots='16' unit='KiB'>4194304</maxMemory>\
             <memory unit='KiB'>1310720</memory>\
             <cpu><numa><cell id='0' cpus='0' memory='1' unit='GiB'/></numa></cpu>\
             <devices>\
             <memory model='dimm'><target><size unit='MiB'>128</size></target></memory>\
             <memory model='virtio-mem'><target><size>131072</size></target></memory>\
             </devices>",
        );
        let cell = |domain: &DomainDef| {
            let cell = domain.element().find("cpu/numa/cell").unwrap();
            assert_eq!(cell.attribute("unit"), Some("KiB"));
            cell.attribute("memory").unwrap().parse::<u64>().unwrap() / 1024
        };
        for _ in 0..2 {
            domain.set_memory(1536 * MIB, 1536 * MIB);
            assert_eq!(domain.memory(), Some(1536 * MIB));
            assert_eq!(domain.max_memory(), Some(1536 * MIB));
            assert_eq!(cell(&domain), 1280);
        }

        // The modules alone are not enough.
        domain.set_memory(64 * MIB, 64 * MIB);
        assert_eq!(domain.memory(), Some(64 * MIB));
        assert_eq!(domain.max_memory(), Some(320 * MIB));
        assert_eq!(cell(&domain), 64);

        // A VM that has less keeps it.
        domain.set_only_max_memory(272 * MIB);
        domain.set_memory(128 * MIB, 272 * MIB);
        assert_eq!(domain.max_memory(), Some(272 * MIB));
        assert_eq!(cell(&domain), 16);
    }

    #[test]
    fn shared_memory_leaves_huge_pages_alone() {
        let mut plain = domain("");
        let before = plain.xml();
        plain.set_shared_memory(true);
        assert!(plain.shared_memory());
        assert!(plain.xml().contains("<source type='memfd'/>"));
        plain.set_shared_memory(false);
        assert_eq!(plain.xml(), before);

        let mut huge = domain("<memoryBacking><hugepages/></memoryBacking>");
        huge.set_shared_memory(true);
        assert!(huge.xml().contains("<hugepages/><access mode='shared'/>"));
    }

    #[test]
    fn new_parts_go_where_libvirt_puts_them() {
        let mut domain = domain("  <vcpu>1</vcpu>\n  <devices>\n    <video/>\n  </devices>\n");
        domain.set_memory(1 << 20, 1 << 20);
        let nic = Interface::new(&NicSource::Network("default".into()), NicModel::Virtio);
        domain.add_device(nic.0);
        let mut disk = Disk::new(DiskDevice::CdRom, DiskBus::Sata, DiskFormat::Raw);
        disk.set_source(Some(&DiskSource::File("/a.iso".into())));
        domain.add_disk(disk);
        let mac = domain
            .interfaces()
            .next()
            .unwrap()
            .mac()
            .unwrap()
            .to_owned();
        assert_eq!(
            domain.xml(),
            format!(
                "<domain>
  <name>a</name>
  <memory unit='KiB'>1024</memory>
  <currentMemory unit='KiB'>1024</currentMemory>
  <vcpu>1</vcpu>
  <devices>
    <disk type='file' device='cdrom'>
      <driver name='qemu' type='raw'/>
      <source file='/a.iso'/>
      <target bus='sata' dev='sda'/>
      <readonly/>
    </disk>
    <interface type='network'>
      <mac address='{mac}'/>
      <source network='default'/>
      <model type='virtio'/>
    </interface>
    <video/>
  </devices>
</domain>"
            )
        );
    }
}
