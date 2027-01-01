// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The devices of a VM. Each type wraps the device's element: `&Element` to
//! read it, `&mut Element` to change it in place, and `Element` for a new one.

use std::borrow::{Borrow, BorrowMut};
use std::hash::{BuildHasher, RandomState};

use crate::fields::element;
use crate::tree::Element;
use crate::value::values;

/// The order in which libvirt writes the devices.
pub(crate) const DEVICE_ORDER: &[&str] = &[
    "emulator",
    "disk",
    "controller",
    "lease",
    "filesystem",
    "interface",
    "smartcard",
    "serial",
    "parallel",
    "console",
    "channel",
    "input",
    "tpm",
    "graphics",
    "sound",
    "audio",
    "video",
    "hostdev",
    "redirdev",
    "redirfilter",
    "hub",
    "watchdog",
    "memballoon",
    "rng",
    "nvram",
    "panic",
    "shmem",
    "memory",
    "iommu",
    "vsock",
    "crypto",
    "pstore",
];

values! {
    DiskDevice {
        Disk = "disk",
        CdRom = "cdrom",
        Floppy = "floppy",
        /// A SCSI device of the host that the guest controls directly.
        Lun = "lun",
    }

    DiskBus {
        Virtio = "virtio",
        Scsi = "scsi",
        Sata = "sata",
        Ide = "ide",
        Usb = "usb",
        Nvme = "nvme",
        Fdc = "fdc",
        Sd = "sd",
        Xen = "xen",
    }

    DiskFormat {
        Qcow2 = "qcow2",
        Raw = "raw",
        Vmdk = "vmdk",
        Vdi = "vdi",
        Vpc = "vpc",
        Qed = "qed",
    }

    CacheMode {
        Default = "default",
        None = "none",
        WriteThrough = "writethrough",
        WriteBack = "writeback",
        DirectSync = "directsync",
        Unsafe = "unsafe",
    }

    IoMode {
        Threads = "threads",
        Native = "native",
        IoUring = "io_uring",
    }

    DiscardMode {
        Unmap = "unmap",
        Ignore = "ignore",
    }

    TrayState {
        Closed = "closed",
        Open = "open",
    }
}

/// Where the contents of a disk are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiskSource {
    File(String),
    /// A block device of the host, such as `/dev/sdb`.
    Block(String),
    Volume {
        pool: String,
        volume: String,
    },
    /// Something the forms cannot show, such as a network disk. The text is
    /// libvirt's name for the type.
    Other(String),
}

element! {
    Disk at "domain/devices/disk"
        also "source@file" "source@dev" "source@pool" "source@volume" "@type";

    device_type / set_device_type: [DiskDevice] "@device";
    /// Use `DomainDef::set_disk_bus` to change it, because more has to change
    /// with it.
    bus / set_bus: [DiskBus] "target@bus";
    /// Its name in this VM, such as `vda`. Every disk has a different one.
    target / set_target: str "target@dev";
    /// Whether the guest has opened the tray.
    tray / set_tray: [TrayState] "target@tray";
    format / set_format: [DiskFormat] "driver@type";
    cache / set_cache: [CacheMode] "driver@cache";
    io_mode / set_io_mode: [IoMode] "driver@io";
    discard / set_discard: [DiscardMode] "driver@discard";
    serial / set_serial: str "serial";
    read_only / set_read_only: flag "readonly";
    shareable / set_shareable: flag "shareable";
    /// Its place in the boot order, from 1.
    boot_order / set_boot_order: [u32] "boot@order";
}

impl<E: Borrow<Element>> Disk<E> {
    /// Whether the guest sees a drive with removable media.
    pub fn is_removable(&self) -> bool {
        matches!(
            self.device_type(),
            Some(DiskDevice::CdRom | DiskDevice::Floppy)
        )
    }

    /// `None` for an empty drive.
    pub fn source(&self) -> Option<DiskSource> {
        let element = self.element();
        let text = |path| element.get(path).map(str::to_owned);
        match element.get("@type").unwrap_or("file") {
            "file" => text("source@file").map(DiskSource::File),
            "block" => text("source@dev").map(DiskSource::Block),
            "volume" => Some(DiskSource::Volume {
                pool: text("source@pool")?,
                volume: text("source@volume")?,
            }),
            other => Some(DiskSource::Other(other.into())),
        }
    }
}

impl Disk<Element> {
    /// Add it with `DomainDef::add_disk`, which picks a free target name.
    pub fn new(device: DiskDevice, bus: DiskBus, format: DiskFormat) -> Self {
        let read_only = device == DiskDevice::CdRom;
        let element = Element::new("disk")
            .with("@type", "file")
            .with("@device", device.as_str())
            .with("driver@name", "qemu")
            .with("driver@type", format.as_str())
            .with("target@bus", bus.as_str());
        let mut disk = Self(element);
        disk.set_read_only(read_only);
        disk
    }
}

/// The options that libvirt refuses for a disk on `bus`.
fn options_without(bus: &DiskBus, device: Option<&DiskDevice>) -> Vec<&'static str> {
    use DiskBus::{Ide, Nvme, Sata, Scsi, Usb, Virtio};
    let is_drive = matches!(device, Some(DiskDevice::CdRom | DiskDevice::Floppy));
    let options: [(bool, &[&str]); 8] = [
        (
            matches!(bus, Virtio),
            &[
                "driver@queues",
                "driver@queue_size",
                "driver@iothread",
                "driver/iothreads",
                "driver@event_idx",
                "driver@ioeventfd",
                "driver@packed",
                "driver@page_per_vq",
                "driver@iommu",
                "driver@ats",
            ],
        ),
        (matches!(bus, Scsi), &["vendor", "target@dpofua"]),
        (
            matches!(bus, Scsi | Sata | Ide),
            &["product", "target@rotation_rate"],
        ),
        // libvirt refuses it for SATA too.
        (matches!(bus, Scsi | Ide), &["wwn"]),
        (
            matches!(bus, Usb) || matches!(bus, Scsi) && !is_drive,
            &["target@removable"],
        ),
        // The whole element comes first, because it has the attribute.
        (!matches!(bus, Usb), &["geometry"]),
        (matches!(bus, Ide), &["geometry@trans"]),
        (!matches!(bus, Nvme), &["driver/statistics"]),
    ];
    let missing = options.into_iter().filter(|(has, _)| !has);
    missing.flat_map(|(_, paths)| paths).copied().collect()
}

impl<E: BorrowMut<Element>> Disk<E> {
    /// Removes what its bus does not have.
    pub(crate) fn fit_to_bus(&mut self) {
        if let Some(bus) = self.bus() {
            let missing = options_without(&bus, self.device_type().as_ref());
            self.element_mut().remove_options(missing);
        }
    }

    /// Gets back the options that `saved`, the same disk in the saved settings,
    /// has and that its bus does not have, but `bus` does. For going back to an
    /// old bus: call it before `DomainDef::set_disk_bus`.
    pub fn restore_options(&mut self, saved: &Element, bus: &DiskBus) {
        let Some(old) = self.bus() else {
            return;
        };
        let device = self.device_type();
        let still_missing = options_without(bus, device.as_ref());
        let mut options = options_without(&old, device.as_ref());
        options.retain(|option| !still_missing.contains(option));
        self.element_mut().restore_options(saved, options);
    }

    /// Points it at something else, or ejects the media with `None`.
    ///
    /// `DiskSource::Other` is only for reading and changes nothing here.
    pub fn set_source(&mut self, source: Option<&DiskSource>) {
        if self.source().as_ref() == source {
            return;
        }
        let (kind, attributes): (_, &[_]) = match source {
            None => (None, &[]),
            Some(DiskSource::File(path)) => (Some("file"), &[("file", path)]),
            Some(DiskSource::Block(path)) => (Some("block"), &[("dev", path)]),
            Some(DiskSource::Volume { pool, volume }) => {
                (Some("volume"), &[("pool", pool), ("volume", volume)])
            }
            Some(DiskSource::Other(_)) => return,
        };
        let element = self.element_mut();
        // What libvirt found out about the old one does not apply any more.
        element.remove("backingStore");
        let Some(kind) = kind else {
            element.remove("source");
            // An empty drive of any other type is not valid.
            element.set("@type", Some("file"));
            return;
        };
        element.set("@type", Some(kind));
        let mut new = Element::new("source");
        // What to do when the file is missing is a setting of the drive.
        let policy = element.get("source@startupPolicy").map(str::to_owned);
        for (name, value) in attributes {
            new.set_attribute(name, value);
        }
        if let Some(policy) = policy {
            new.set_attribute("startupPolicy", &policy);
        }
        element.replace("source", new, &["driver", "source", "target"]);
    }
}

values! {
    ControllerType {
        Usb = "usb",
        Pci = "pci",
        Scsi = "scsi",
        Sata = "sata",
        Ide = "ide",
        Nvme = "nvme",
        VirtioSerial = "virtio-serial",
        Fdc = "fdc",
        Ccid = "ccid",
    }
}

element! {
    Controller at "domain/devices/controller";
    kind / set_kind: [ControllerType] "@type";
    model / set_model: str "@model";
    index / set_index: [u32] "@index";
    /// Only for USB 3. QEMU has 4 when nothing is set.
    ports / set_ports: [u32] "@ports";
    /// Only for the parts of a USB 2 controller that handle USB 1 devices.
    /// Where their ports begin on the main one.
    first_port / set_first_port: [u32] "master@startport";
    /// Only for VirtIO.
    queues / set_queues: [u32] "driver@queues";
    /// Only for NVMe.
    serial / set_serial: str "serial";
}

impl<E: std::borrow::Borrow<Element>> Controller<E> {
    pub fn is_usb(&self) -> bool {
        self.kind() == Some(ControllerType::Usb)
    }

    /// Whether the guest needs a VirtIO driver for it.
    pub fn is_virtio(&self) -> bool {
        self.model()
            .is_some_and(|model| model.starts_with("virtio"))
    }

    /// Whether it belongs to another USB controller, which has the same index.
    pub fn is_companion(&self) -> bool {
        self.is_usb() && self.first_port().is_some()
    }

    /// Whether it is for USB 3, where the number of ports can be set.
    pub fn is_usb3(&self) -> bool {
        self.is_usb() && matches!(self.model(), Some("qemu-xhci" | "nec-xhci"))
    }
}

impl<E: std::borrow::BorrowMut<Element>> Controller<E> {
    /// Call `DomainDef::set_controller_model`, because more can have to change.
    pub(crate) fn change_model(&mut self, model: Option<&str>) {
        if self.model() == model {
            return;
        }
        self.set_model(model);
        self.element_mut().remove("address");
        if !self.is_virtio() {
            self.element_mut().remove("driver");
        }
    }
}

values! {
    InputKind {
        /// The pointer goes where the user points, without capturing it.
        Tablet = "tablet",
        Mouse = "mouse",
        Keyboard = "keyboard",
        /// A device of the host that QEMU reads.
        Evdev = "evdev",
        /// A device of the host that the guest sees as it is.
        Passthrough = "passthrough",
    }

    InputBus {
        Usb = "usb",
        Virtio = "virtio",
        Ps2 = "ps2",
        Xen = "xen",
    }
}

element! {
    Input at "domain/devices/input" also "@type" "@bus" "source@dev" "source@evdev";
    /// Whether all input devices of the host switch together with it. The
    /// only value is `all`.
    grab / set_grab: str "source@grab";
    repeat / set_repeat: on_off "source@repeat";
    /// The keys that switch between host and guest.
    toggle / set_toggle: str "source@grabToggle";
}

impl<E: Borrow<Element>> Input<E> {
    pub fn kind(&self) -> Option<InputKind> {
        self.element().get("@type").map(InputKind::from)
    }

    pub fn bus(&self) -> Option<InputBus> {
        self.element().get("@bus").map(InputBus::from)
    }

    /// The device of the host.
    pub fn device(&self) -> Option<&str> {
        let element = self.element();
        element.get("source@dev").or(element.get("source@evdev"))
    }
}

impl Input<Element> {
    pub fn new(kind: &InputKind, bus: &InputBus) -> Self {
        let element = Element::new("input").with("@type", kind.as_str());
        Self(element.with("@bus", bus.as_str()))
    }
}

impl<E: BorrowMut<Element>> Input<E> {
    /// Also changes the bus if the new kind cannot have it.
    pub fn set_kind(&mut self, kind: &InputKind) {
        if self.kind().as_ref() == Some(kind) {
            return;
        }
        let device = self.device().unwrap_or("/dev/input/event0").to_owned();
        let bus = self.bus();
        let element = self.element_mut();
        element.remove("address");
        element.remove("source");
        element.set("@type", Some(kind.as_str()));
        let bus = match kind {
            InputKind::Evdev => None,
            InputKind::Passthrough => Some(InputBus::Virtio),
            InputKind::Tablet if bus == Some(InputBus::Ps2) => Some(InputBus::Usb),
            _ => bus.or(Some(InputBus::Usb)),
        };
        element.set("@bus", bus.as_ref().map(InputBus::as_str));
        if bus != Some(InputBus::Virtio) {
            element.set("@model", None);
            element.remove("driver");
        }
        if matches!(kind, InputKind::Evdev | InputKind::Passthrough) {
            self.set_device(&device);
        }
    }

    pub fn set_bus(&mut self, bus: &InputBus) {
        if self.bus().as_ref() == Some(bus) {
            return;
        }
        let element = self.element_mut();
        element.remove("address");
        element.remove("driver");
        element.set("@model", None);
        element.set("@bus", Some(bus.as_str()));
    }

    pub fn set_device(&mut self, path: &str) {
        let name = if self.kind() == Some(InputKind::Passthrough) {
            "source@evdev"
        } else {
            "source@dev"
        };
        self.element_mut().set(name, Some(path));
    }
}

values! {
    NicModel {
        Virtio = "virtio",
        E1000e = "e1000e",
        E1000 = "e1000",
        Rtl8139 = "rtl8139",
        Igb = "igb",
        Vmxnet3 = "vmxnet3",
        Pcnet = "pcnet",
        Ne2kPci = "ne2k_pci",
    }

    /// What runs a user-mode network.
    UserBackend {
        Passt = "passt",
        Slirp = "default",
    }
}

/// What a network card is connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NicSource {
    /// One of libvirt's virtual networks.
    Network(String),
    /// A bridge of the host.
    Bridge(String),
    /// A private network that needs no permissions on the host.
    User(UserBackend),
    /// Something the forms cannot show, such as macvtap. The text is
    /// libvirt's name for the type.
    Other(String),
}

element! {
    Interface at "domain/devices/interface"
        also "@type" "source@network" "source@bridge" "backend@type" "link@state";

    mac / set_mac: str "mac@address";
    model / set_model: [NicModel] "model@type";
    /// The name of its network device on the host.
    target / set_target: str "target@dev";
    /// Its place in the boot order, from 1.
    boot_order / set_boot_order: [u32] "boot@order";
}

impl<E: Borrow<Element>> Interface<E> {
    pub fn source(&self) -> NicSource {
        let element = self.element();
        let text = |path| element.get(path).unwrap_or_default().to_owned();
        match element.get("@type").unwrap_or_default() {
            "network" => NicSource::Network(text("source@network")),
            "bridge" => NicSource::Bridge(text("source@bridge")),
            "user" => NicSource::User(
                element
                    .get("backend@type")
                    .map_or(UserBackend::Slirp, UserBackend::from),
            ),
            other => NicSource::Other(other.into()),
        }
    }

    /// Whether the virtual cable is plugged in.
    pub fn link_up(&self) -> bool {
        self.element().get("link@state") != Some("down")
    }
}

impl Interface<Element> {
    pub fn new(source: &NicSource, model: NicModel) -> Self {
        let element = Element::new("interface")
            .with("mac@address", &random_mac())
            .with("model@type", model.as_str());
        let mut interface = Self(element);
        interface.set_source(source);
        interface
    }
}

impl<E: BorrowMut<Element>> Interface<E> {
    /// `NicSource::Other` is only for reading and changes nothing here.
    pub fn set_source(&mut self, source: &NicSource) {
        if self.source() == *source {
            return;
        }
        let kind = match source {
            NicSource::Network(_) => "network",
            NicSource::Bridge(_) => "bridge",
            NicSource::User(_) => "user",
            NicSource::Other(_) => return,
        };
        let element = self.element_mut();
        let was_user = element.get("@type") == Some("user");
        element.set("@type", Some(kind));
        // These belong to the old connection.
        element.remove("source");
        element.remove("virtualport");
        // Only a card that the user connects by hand has it.
        element.remove_options(["target@managed"]);
        if kind == "user" {
            // These need a network device on the host. libvirt refuses them
            // now or when the VM starts.
            element.remove_options([
                "coalesce",
                "port",
                "vlan",
                "script",
                "downscript",
                "driver@queues",
            ]);
        }
        if *source == NicSource::User(UserBackend::Slirp) {
            element.remove("mtu");
        }
        if was_user || kind == "user" {
            element.remove("backend");
            element.remove_all(|child| matches!(child.name(), "ip" | "portForward"));
        }
        const ORDER: &[&str] = &["mac", "source", "target", "model", "backend"];
        match source {
            NicSource::Network(name) | NicSource::Bridge(name) => {
                let new = Element::new("source").with(&format!("@{kind}"), name);
                element.insert_in_order(new, ORDER);
            }
            NicSource::User(UserBackend::Slirp) | NicSource::Other(_) => {}
            NicSource::User(backend) => {
                let new = Element::new("backend").with("@type", backend.as_str());
                element.insert_in_order(new, ORDER);
            }
        }
    }

    pub fn set_link_up(&mut self, up: bool) {
        if up != self.link_up() {
            let state = if up { None } else { Some("down") };
            self.element_mut().set("link@state", state);
        }
    }
}

/// The standard library seeds this from the system's random numbers.
fn random() -> u64 {
    RandomState::new().hash_one(0)
}

/// A new serial number for a disk, short enough for every bus.
pub fn random_serial() -> String {
    format!("{:016X}", random())
}

/// A new UUID for a VM.
pub fn random_uuid() -> String {
    // The bits that say that it is random (version 4).
    let first = random() & !0xf000 | 0x4000;
    let second = random() & !(0b11 << 62) | 0b10 << 62;
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        first >> 32,
        first >> 16 & 0xffff,
        first & 0xffff,
        second >> 48,
        second & 0xffff_ffff_ffff
    )
}

/// A new address in the range that QEMU uses.
pub fn random_mac() -> String {
    let random = random().to_ne_bytes();
    format!(
        "52:54:00:{:02x}:{:02x}:{:02x}",
        random[0], random[1], random[2]
    )
}

/// Whether libvirt accepts `text` as the address of a network card.
pub fn is_valid_mac(text: &str) -> bool {
    let bytes: Vec<_> = text.split(':').collect();
    let first = bytes
        .first()
        .and_then(|byte| u8::from_str_radix(byte, 16).ok());
    bytes.len() == 6
        && bytes
            .iter()
            .all(|byte| byte.len() == 2 && byte.chars().all(|c| c.is_ascii_hexdigit()))
        // An odd first byte is for messages to many cards.
        && first.is_some_and(|byte| byte % 2 == 0)
        && text != "00:00:00:00:00:00"
}

values! {
    VideoModel {
        Virtio = "virtio",
        Qxl = "qxl",
        Vga = "vga",
        Bochs = "bochs",
        Ramfb = "ramfb",
        Vmvga = "vmvga",
        Cirrus = "cirrus",
        /// No graphics card at all. libvirt would add one by itself.
        None = "none",
    }

    GraphicsType {
        Spice = "spice",
        DBus = "dbus",
        Vnc = "vnc",
        Sdl = "sdl",
        EglHeadless = "egl-headless",
    }
}

element! {
    Video at "domain/devices/video" also "model@type" "model/resolution@x" "model/resolution@y";
    /// In KiB.
    vram / set_vram: [u64] "model@vram";
    /// In KiB. Only for QXL.
    ram / set_ram: [u64] "model@ram";
    /// In KiB. Only for QXL.
    vga_memory / set_vga_memory: [u64] "model@vgamem";
    /// How many screens it can have.
    heads / set_heads: [u32] "model@heads";
    primary / set_primary: yes_no "model@primary";
    accel_3d / set_accel_3d: yes_no "model/acceleration@accel3d";
    /// Shares the picture with the host instead of copying it.
    blob / set_blob: on_off "model@blob";
}

impl<E: Borrow<Element>> Video<E> {
    pub fn model(&self) -> Option<VideoModel> {
        self.element().get("model@type").map(VideoModel::from)
    }

    /// Width and height of the screen when the guest starts.
    pub fn resolution(&self) -> Option<(u32, u32)> {
        let read = |path| self.element().get(path)?.parse().ok();
        Some((read("model/resolution@x")?, read("model/resolution@y")?))
    }
}

impl Video<Element> {
    pub fn new(model: VideoModel) -> Self {
        Self(Element::new("video").with("model@type", model.as_str()))
    }
}

impl<E: BorrowMut<Element>> Video<E> {
    /// Also forgets the memory sizes and other options, because each model
    /// has its own. The main graphics card stays the main one.
    pub fn set_model(&mut self, model: &VideoModel) {
        if self.model().as_ref() == Some(model) {
            return;
        }
        let (heads, primary) = (self.heads(), self.primary());
        let element = self.element_mut();
        element.remove("address");
        element.remove("driver");
        let new = Element::new("model").with("@type", model.as_str());
        element.replace("model", new, &[]);
        if matches!(model, VideoModel::Virtio | VideoModel::Qxl) {
            self.set_heads(heads);
        }
        if *model != VideoModel::None {
            self.set_primary(primary);
        }
    }

    /// Also makes the video memory large enough for it.
    pub fn set_resolution(&mut self, size: Option<(u32, u32)>) {
        let element = self.element_mut();
        let Some((x, y)) = size else {
            element.set("model/resolution@x", None);
            element.set("model/resolution@y", None);
            return;
        };
        element.set("model/resolution@x", Some(&x.to_string()));
        element.set("model/resolution@y", Some(&y.to_string()));
        // Four bytes for each pixel. libvirt wants a power of two.
        let needed = (u64::from(x) * u64::from(y) * 4).div_ceil(1024);
        let needed = needed.next_power_of_two();
        if needed <= VIDEO_MEMORY {
            return;
        }
        match self.model() {
            Some(VideoModel::Vga | VideoModel::Bochs) if self.vram() < Some(needed) => {
                self.set_vram(Some(needed));
            }
            Some(VideoModel::Qxl) if self.vga_memory() < Some(needed) => {
                self.set_vga_memory(Some(needed));
            }
            _ => {}
        }
    }
}

/// What most graphics cards have when nothing is set, in KiB.
pub const VIDEO_MEMORY: u64 = 16 * 1024;

values! {
    SoundModel {
        Ich9 = "ich9",
        Virtio = "virtio",
        Usb = "usb",
        Ich6 = "ich6",
        Ac97 = "ac97",
        Es1370 = "es1370",
        Sb16 = "sb16",
        /// The beeper of old PCs.
        Speaker = "pcspk",
    }

    /// What can be plugged into the HD Audio cards.
    SoundCodec {
        Duplex = "duplex",
        Micro = "micro",
        Output = "output",
    }

    /// What plays the sound on the host.
    AudioKind {
        Spice = "spice",
        DBus = "dbus",
        PipeWire = "pipewire",
        PulseAudio = "pulseaudio",
        Alsa = "alsa",
        Jack = "jack",
        Oss = "oss",
        Sdl = "sdl",
        File = "file",
        None = "none",
    }
}

element! {
    Sound at "domain/devices/sound" also "@model";
    codec / set_codec: [SoundCodec] "codec@type";
    /// Only for USB: surround sound.
    multichannel / set_multichannel: yes_no "@multichannel";
    /// Only for VirtIO.
    streams / set_streams: [u32] "@streams";
    /// Which `Audio` plays it. The first one when missing.
    audio_id / set_audio_id: [u32] "audio@id";
}

impl<E: Borrow<Element>> Sound<E> {
    pub fn model(&self) -> Option<SoundModel> {
        self.element().get("@model").map(SoundModel::from)
    }

    pub fn has_codec(&self) -> bool {
        matches!(self.model(), Some(SoundModel::Ich9 | SoundModel::Ich6))
    }
}

impl Sound<Element> {
    pub fn new(model: &SoundModel) -> Self {
        Self(Element::new("sound").with("@model", model.as_str()))
    }
}

impl<E: BorrowMut<Element>> Sound<E> {
    /// Also forgets what only the old model has.
    pub fn set_model(&mut self, model: &SoundModel) {
        if self.model().as_ref() == Some(model) {
            return;
        }
        let codec = self.codec();
        let element = self.element_mut();
        element.set("@model", Some(model.as_str()));
        element.remove_all(|child| matches!(child.name(), "address" | "codec" | "driver"));
        self.set_multichannel(None);
        self.set_streams(None);
        if self.has_codec() {
            self.set_codec(codec);
        }
    }
}

element! {
    /// The parts called `input` and `output` have the same settings. The app
    /// reads them by their paths.
    Audio at "domain/devices/audio" also
        "@type" "@runtimeDir" "@serverName" "@path" "@driver"
        "input@mixingEngine" "input@fixedSettings" "input@voices" "input@bufferLength"
        "input/settings@frequency" "input/settings@channels" "input/settings@format"
        "input@dev" "input@name" "input@streamName" "input@latency"
        "input@serverName" "input@clientName" "input@connectPorts"
        "output@mixingEngine" "output@fixedSettings" "output@voices" "output@bufferLength"
        "output/settings@frequency" "output/settings@channels" "output/settings@format"
        "output@dev" "output@name" "output@streamName" "output@latency"
        "output@serverName" "output@clientName" "output@connectPorts";
    id / set_id: [u32] "@id";
    /// In microseconds.
    timer_period / set_timer_period: [u32] "@timerPeriod";
}

impl<E: Borrow<Element>> Audio<E> {
    pub fn kind(&self) -> Option<AudioKind> {
        self.element().get("@type").map(AudioKind::from)
    }
}

impl Audio<Element> {
    pub fn new(id: u32, kind: &AudioKind) -> Self {
        let element = Element::new("audio").with("@id", &id.to_string());
        Self(element.with("@type", kind.as_str()))
    }
}

impl<E: BorrowMut<Element>> Audio<E> {
    /// Keeps what every kind has, such as the format.
    pub fn set_kind(&mut self, kind: &AudioKind) {
        if self.kind().as_ref() == Some(kind) {
            return;
        }
        let forget = |element: &mut Element, common: &[&str]| {
            let names: Vec<_> = element
                .attributes()
                .map(|(name, _)| name.to_owned())
                .filter(|name| !common.contains(&name.as_str()))
                .collect();
            for name in names {
                element.remove_attribute(&name);
            }
        };
        let element = self.element_mut();
        forget(element, &["id", "type", "timerPeriod"]);
        element.set("@type", Some(kind.as_str()));
        for side in element.elements_mut() {
            forget(
                side,
                &["mixingEngine", "fixedSettings", "voices", "bufferLength"],
            );
        }
        let has_sides = *kind != AudioKind::None;
        element.remove_all(|side| {
            matches!(side.name(), "input" | "output") && (!has_sides || side.is_empty())
        });
    }
}

values! {
    WatchdogModel {
        /// Part of the Q35 chipset. libvirt adds it by itself.
        Itco = "itco",
        I6300Esb = "i6300esb",
        Ib700 = "ib700",
        Diag288 = "diag288",
    }

    /// What happens when the guest hangs.
    WatchdogAction {
        Reset = "reset",
        PowerOff = "poweroff",
        Shutdown = "shutdown",
        Pause = "pause",
        Dump = "dump",
        InjectNmi = "inject-nmi",
        Nothing = "none",
    }

    BalloonModel {
        Virtio = "virtio",
        Transitional = "virtio-transitional",
        NonTransitional = "virtio-non-transitional",
        /// No balloon at all. libvirt would add one by itself.
        None = "none",
    }
}

element! {
    Watchdog at "domain/devices/watchdog" also "@model";
    action / set_action: [WatchdogAction] "@action";
}

impl<E: Borrow<Element>> Watchdog<E> {
    pub fn model(&self) -> Option<WatchdogModel> {
        self.element().get("@model").map(WatchdogModel::from)
    }
}

impl Watchdog<Element> {
    pub fn new(model: &WatchdogModel) -> Self {
        Self(Element::new("watchdog").with("@model", model.as_str()))
    }
}

impl<E: BorrowMut<Element>> Watchdog<E> {
    pub fn set_model(&mut self, model: &WatchdogModel) {
        if self.model().as_ref() != Some(model) {
            let element = self.element_mut();
            // Most models cannot have one.
            element.remove("address");
            element.set("@model", Some(model.as_str()));
        }
    }
}

element! {
    MemoryBalloon at "domain/devices/memballoon" also "@model";
    auto_deflate / set_auto_deflate: on_off "@autodeflate";
    free_page_reporting / set_free_page_reporting: on_off "@freePageReporting";
    /// In seconds.
    stats_period / set_stats_period: [u32] "stats@period";
}

impl<E: Borrow<Element>> MemoryBalloon<E> {
    pub fn model(&self) -> Option<BalloonModel> {
        self.element().get("@model").map(BalloonModel::from)
    }
}

impl<E: BorrowMut<Element>> MemoryBalloon<E> {
    pub fn set_model(&mut self, model: &BalloonModel) {
        if self.model().as_ref() == Some(model) {
            return;
        }
        // Each model needs another kind of slot.
        self.element_mut().remove("address");
        if *model == BalloonModel::None {
            self.set_auto_deflate(None);
            self.set_free_page_reporting(None);
            self.set_stats_period(None);
            self.element_mut().remove("driver");
        }
        self.element_mut().set("@model", Some(model.as_str()));
    }
}

element! {
    Graphics at "domain/devices/graphics";
    kind / set_kind: [GraphicsType] "@type";
    port / set_port: [i32] "@port";
    tls_port / set_tls_port: [i32] "@tlsPort";
    auto_port / set_auto_port: yes_no "@autoport";
    password / set_password: str "@passwd";
    /// `none` when only this computer can connect, through libvirt.
    listen_type / set_listen_type: str "listen@type";
    listen_address / set_listen_address: str "listen@address";
    /// Only for D-Bus: connect through libvirt instead of a message bus.
    peer_to_peer / set_peer_to_peer: yes_no "@p2p";
    gl / set_gl: yes_no "gl@enable";
    gl_device / set_gl_device: str "gl@rendernode";
}

/// The longest password that QEMU takes for VNC.
pub const VNC_PASSWORD: usize = 8;

impl<E: Borrow<Element>> Graphics<E> {
    /// `address` when nothing else is set.
    pub fn listen_kind(&self) -> &str {
        self.listen_type().unwrap_or("address")
    }

    /// `None` when the host's configuration decides.
    pub fn address(&self) -> Option<&str> {
        self.listen_address()
            .or_else(|| self.element().attribute("listen"))
    }

    /// `None` when libvirt picks one.
    pub fn fixed_port(&self) -> Option<u16> {
        let port = self.port().filter(|_| self.auto_port() != Some(true))?;
        u16::try_from(port).ok().filter(|port| *port > 0)
    }
}

impl<E: BorrowMut<Element>> Graphics<E> {
    /// `address` or `none`, which has no port. Everything about the old one is
    /// gone.
    pub fn set_listen_kind(&mut self, kind: &str) {
        if self.listen_kind() == kind {
            return;
        }
        let element = self.element_mut();
        element.remove_all(|child| child.name() == "listen");
        for name in ["@listen", "@port", "@tlsPort", "@autoport", "@socket"] {
            element.set(name, None);
        }
        self.set_listen_type(Some(kind));
        if kind != "none" {
            self.set_auto_port(Some(true));
            // QEMU only has OpenGL without a network.
            self.element_mut().remove("gl");
        }
    }

    pub fn set_address(&mut self, address: Option<&str>) {
        // libvirt wants both to be the same, and adds this one by itself.
        self.element_mut().set("@listen", None);
        self.set_listen_type(Some("address"));
        self.set_listen_address(address);
    }

    pub fn set_fixed_port(&mut self, port: Option<u16>) {
        self.set_auto_port(Some(port.is_none()));
        self.set_port(port.map(Into::into));
        if port.is_none() {
            self.set_tls_port(None);
        }
    }
}

impl Graphics<Element> {
    /// A SPICE display that is not reachable from the network.
    pub fn spice() -> Self {
        Self(
            Element::new("graphics")
                .with("@type", "spice")
                .with("listen@type", "none"),
        )
    }

    /// A D-Bus display, as libmks (Beta) needs it.
    pub fn dbus() -> Self {
        Self(
            Element::new("graphics")
                .with("@type", "dbus")
                .with("@p2p", "yes"),
        )
    }
}

/// Which device of the host a `<hostdev>` passes to the VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsbDevice {
    /// Any device with these IDs, whichever port it is in.
    Id { vendor: u16, product: u16 },
    /// Whatever has this address now. It changes when it is plugged in again.
    Address { bus: u32, device: u32 },
}

element! {
    HostDevice at "domain/devices/hostdev"
        also "@mode" "source/vendor@id" "source/product@id"
             "source/address@bus" "source/address@device";
    /// `usb`, `pci`, `mdev` and so on.
    kind / set_kind: str "@type";
    managed / set_managed: yes_no "@managed";
    startup_policy / set_startup_policy: str "source@startupPolicy";
    /// Its place in the boot order, from 1.
    boot_order / set_boot_order: [u32] "boot@order";
}

fn number(text: &str) -> Option<u32> {
    match text.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

impl<E: Borrow<Element>> HostDevice<E> {
    /// `None` when it is not a USB device.
    pub fn usb(&self) -> Option<UsbDevice> {
        if self.kind() != Some("usb") {
            return None;
        }
        let get = |path| self.element().get(path).and_then(number);
        // libvirt adds the address to an ID while the VM runs.
        match (get("source/vendor@id"), get("source/product@id")) {
            (Some(vendor), Some(product)) => Some(UsbDevice::Id {
                vendor: vendor.try_into().ok()?,
                product: product.try_into().ok()?,
            }),
            _ => Some(UsbDevice::Address {
                bus: get("source/address@bus")?,
                device: get("source/address@device")?,
            }),
        }
    }
}

impl HostDevice<Element> {
    pub fn new_usb(device: &UsbDevice) -> Self {
        let element = Element::new("hostdev")
            .with("@mode", "subsystem")
            .with("@type", "usb")
            .with("@managed", "yes");
        Self(match device {
            UsbDevice::Id { vendor, product } => element
                .with("source/vendor@id", &format!("{vendor:#06x}"))
                .with("source/product@id", &format!("{product:#06x}")),
            UsbDevice::Address { bus, device } => element
                .with("source/address@bus", &bus.to_string())
                .with("source/address@device", &device.to_string()),
        })
    }
}

values! {
    TpmModel {
        Tis = "tpm-tis",
        Crb = "tpm-crb",
        Spapr = "tpm-spapr",
    }

    TpmVersion {
        V2 = "2.0",
        V1 = "1.2",
    }
}

/// What is behind a TPM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TpmBackend {
    /// A software TPM that libvirt runs. No version means libvirt's default.
    Emulator(Option<TpmVersion>),
    /// The TPM of the host, such as `/dev/tpm0`.
    Passthrough(String),
    /// A software TPM that something else runs, at this socket.
    External(String),
    Other(String),
}

/// Where an emulated TPM keeps its data. Without one, libvirt has its own folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TpmStorage {
    File(String),
    /// libvirt deletes it together with the VM, and everything else in it too.
    Folder(String),
}

element! {
    Tpm at "domain/devices/tpm"
        also "backend@type" "backend@version" "backend/device@path"
             "backend/source@path" "backend/source@type" "backend/source@mode"
             "backend/active_pcr_banks/sha1" "backend/active_pcr_banks/sha256"
             "backend/active_pcr_banks/sha384" "backend/active_pcr_banks/sha512"
             "backend/profile@source" "backend/profile@name";
    model / set_model: [TpmModel] "@model";
    /// The next ones are only for the emulated TPM. This one is about keeping
    /// the data when the VM is removed from libvirt.
    persistent / set_persistent: yes_no "backend@persistent_state";
    /// How much swtpm writes into its log.
    debug / set_debug: [u32] "backend@debug";
    /// Only for the profile `custom`.
    remove_disabled / set_remove_disabled: str "backend/profile@removeDisabled";
}

/// The kinds of hashes that a TPM 2.0 can have.
pub const PCR_BANKS: [&str; 4] = ["sha1", "sha256", "sha384", "sha512"];

impl<E: Borrow<Element>> Tpm<E> {
    pub fn backend(&self) -> TpmBackend {
        let element = self.element();
        let text = |path| element.get(path).unwrap_or_default().to_owned();
        match element.get("backend@type").unwrap_or_default() {
            "emulator" => {
                TpmBackend::Emulator(element.get("backend@version").map(TpmVersion::from))
            }
            "passthrough" => TpmBackend::Passthrough(text("backend/device@path")),
            "external" => TpmBackend::External(text("backend/source@path")),
            other => TpmBackend::Other(other.into()),
        }
    }

    pub fn storage(&self) -> Option<TpmStorage> {
        let element = self.element();
        if element.get("backend@type") != Some("emulator") {
            return None;
        }
        let path = element.get("backend/source@path")?.to_owned();
        match element.get("backend/source@type")? {
            "file" => Some(TpmStorage::File(path)),
            "dir" => Some(TpmStorage::Folder(path)),
            _ => None,
        }
    }

    /// Whether every start turns on `bank`. Without any, a TPM keeps those that
    /// it has.
    pub fn has_pcr_bank(&self, bank: &str) -> bool {
        let banks = self.element().find("backend/active_pcr_banks");
        banks.is_some_and(|banks| banks.find(bank).is_some())
    }

    /// What the TPM can do. libvirt adds the name of the one that it chose.
    pub fn profile(&self) -> Option<&str> {
        self.element().get("backend/profile@source")
    }
}

impl Tpm<Element> {
    pub fn new(model: TpmModel, backend: &TpmBackend) -> Self {
        let mut tpm = Self(Element::new("tpm").with("@model", model.as_str()));
        tpm.set_backend(backend);
        tpm
    }
}

impl<E: BorrowMut<Element>> Tpm<E> {
    /// `TpmBackend::Other` is only for reading and changes nothing here.
    pub fn set_backend(&mut self, backend: &TpmBackend) {
        if self.backend() == *backend {
            return;
        }
        let element = self.element_mut();
        if let (TpmBackend::Emulator(version), Some("emulator")) =
            (backend, element.get("backend@type"))
        {
            // Keeps other options, such as the encryption.
            let version = version.as_ref().map(TpmVersion::as_str);
            element.set("backend@version", version);
            // Profiles only exist for the version they were made with.
            if let Some(backend) = element.find_mut("backend") {
                backend.remove("profile");
                backend.remove("active_pcr_banks");
            }
            return;
        }
        let new = Element::new("backend");
        let new = match backend {
            TpmBackend::Emulator(version) => {
                let mut new = new.with("@type", "emulator");
                new.set("@version", version.as_ref().map(TpmVersion::as_str));
                new
            }
            TpmBackend::Passthrough(path) => {
                new.with("@type", "passthrough").with("device@path", path)
            }
            TpmBackend::External(path) => new
                .with("@type", "external")
                .with("source@type", "unix")
                .with("source@mode", "connect")
                .with("source@path", path),
            TpmBackend::Other(_) => return,
        };
        element.replace("backend", new, &[]);
    }

    /// Only for the emulated TPM.
    pub fn set_storage(&mut self, storage: Option<&TpmStorage>) {
        let Some(backend) = self.element_mut().find_mut("backend") else {
            return;
        };
        backend.remove("source");
        let (kind, path) = match storage {
            None => return,
            Some(TpmStorage::File(path)) => ("file", path),
            Some(TpmStorage::Folder(path)) => ("dir", path),
        };
        backend.set("source@type", Some(kind));
        backend.set("source@path", Some(path));
    }

    pub fn set_pcr_bank(&mut self, bank: &str, on: bool) {
        if self.has_pcr_bank(bank) == on {
            return;
        }
        let Some(backend) = self.element_mut().find_mut("backend") else {
            return;
        };
        let banks = backend.find_or_add("active_pcr_banks");
        if on {
            banks.push(Element::new(bank));
        } else {
            banks.remove(bank);
        }
        if banks.elements().next().is_none() {
            backend.remove("active_pcr_banks");
        }
    }

    pub fn set_profile(&mut self, profile: Option<&str>) {
        if self.profile() == profile {
            return;
        }
        if let Some(backend) = self.element_mut().find_mut("backend") {
            // The name belongs to the old one.
            backend.remove("profile");
            backend.set("profile@source", profile);
        }
    }
}

/// Where a random number generator gets its numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RngBackend {
    /// A device of the host, such as `/dev/urandom`.
    Random(String),
    /// QEMU's own generator.
    Builtin,
    /// A daemon that speaks the EGD protocol.
    Egd { host: String, port: String },
    /// Such as an EGD daemon at a socket.
    Other(String),
}

element! {
    Rng at "domain/devices/rng"
        also "backend@model" "backend" "backend@type" "backend/source@mode"
             "backend/source@host" "backend/source@service";
    model / set_model: str "@model";
    /// At most this many bytes in each period.
    rate_bytes / set_rate_bytes: [u32] "rate@bytes";
    /// In milliseconds.
    rate_period / set_rate_period: [u32] "rate@period";
}

impl<E: Borrow<Element>> Rng<E> {
    pub fn backend(&self) -> RngBackend {
        let element = self.element();
        let model = element.get("backend@model").unwrap_or_default();
        match model {
            "random" => RngBackend::Random(element.get("backend").unwrap_or("/dev/random").into()),
            "builtin" => RngBackend::Builtin,
            "egd" if element.get("backend@type") == Some("tcp") => {
                let source = element.find("backend/source");
                let get = |path| source.and_then(|source| source.get(path));
                match (get("@host"), get("@service")) {
                    (Some(host), Some(port)) => RngBackend::Egd {
                        host: host.into(),
                        port: port.into(),
                    },
                    _ => RngBackend::Other(model.into()),
                }
            }
            other => RngBackend::Other(other.into()),
        }
    }
}

impl Rng<Element> {
    pub fn new(backend: &RngBackend) -> Self {
        let mut rng = Self(Element::new("rng").with("@model", "virtio"));
        rng.set_backend(backend);
        rng
    }
}

impl<E: BorrowMut<Element>> Rng<E> {
    /// `RngBackend::Other` is only for reading and changes nothing here.
    pub fn set_backend(&mut self, backend: &RngBackend) {
        if self.backend() == *backend {
            return;
        }
        let new = Element::new("backend");
        let new = match backend {
            RngBackend::Random(path) => new.with("@model", "random").with("", path),
            RngBackend::Builtin => new.with("@model", "builtin"),
            RngBackend::Egd { host, port } => new
                .with("@model", "egd")
                .with("@type", "tcp")
                .with("source@mode", "connect")
                .with("source@host", host)
                .with("source@service", port),
            RngBackend::Other(_) => return,
        };
        self.element_mut()
            .replace("backend", new, &["rate", "backend"]);
    }
}

element! {
    /// A line between the host and a program in the guest.
    Channel at "domain/devices/channel";
    kind / set_kind: str "@type";
    target_type / set_target_type: str "target@type";
    /// What the guest program looks for, such as `org.qemu.guest_agent.0`.
    name / set_name: str "target@name";
    /// Whether a program in the guest uses it. Only known while the VM runs.
    state / set_state: str "target@state";
}

impl Channel<Element> {
    pub(crate) const GUEST_AGENT: &str = "org.qemu.guest_agent.0";
    pub(crate) const SPICE_AGENT: &str = "com.redhat.spice.0";

    fn virtio(kind: &str, name: &str) -> Self {
        Self(
            Element::new("channel")
                .with("@type", kind)
                .with("target@type", "virtio")
                .with("target@name", name),
        )
    }

    pub fn guest_agent() -> Self {
        Self::virtio("unix", Self::GUEST_AGENT)
    }

    /// For the clipboard and for changing the guest's resolution.
    pub fn spice_agent() -> Self {
        Self::virtio("spicevmc", Self::SPICE_AGENT)
    }

    /// The same without SPICE. The guest sees no difference.
    pub(crate) fn qemu_agent() -> Self {
        let mut agent = Self::virtio("qemu-vdagent", Self::SPICE_AGENT);
        agent.0.set("source/clipboard@copypaste", Some("yes"));
        agent
    }
}

values! {
    FilesystemDriver {
        Virtiofs = "virtiofs",
        /// Shares over 9p, which needs no other settings but is slower.
        Path = "path",
    }

    /// Whose permissions apply to files on the host.
    AccessMode {
        Passthrough = "passthrough",
        Mapped = "mapped",
        Squash = "squash",
    }
}

element! {
    /// A folder of the host that the guest can use.
    Filesystem at "domain/devices/filesystem" also "driver@type" "@accessmode";
    kind / set_kind: str "@type";
    source / set_source: str "source@dir";
    /// The name that the guest mounts it by.
    target / set_target: str "target@dir";
    read_only / set_read_only: flag "readonly";
}

impl<E: Borrow<Element>> Filesystem<E> {
    pub fn driver(&self) -> FilesystemDriver {
        self.element()
            .get("driver@type")
            .map_or(FilesystemDriver::Path, FilesystemDriver::from)
    }

    pub fn access_mode(&self) -> Option<AccessMode> {
        self.element().get("@accessmode").map(AccessMode::from)
    }
}

impl Filesystem<Element> {
    /// virtiofs also needs `DomainDef::set_shared_memory`.
    pub fn new(driver: &FilesystemDriver, source: &str, target: &str) -> Self {
        let access = match driver {
            FilesystemDriver::Virtiofs => AccessMode::Passthrough,
            _ => AccessMode::Mapped,
        };
        Self(
            Element::new("filesystem")
                .with("@type", "mount")
                .with("@accessmode", access.as_str())
                .with("driver@type", driver.as_str())
                .with("source@dir", source)
                .with("target@dir", target),
        )
    }
}

impl<E: BorrowMut<Element>> Filesystem<E> {
    /// Also drops the permissions of new files, which only "mapped" has.
    pub fn set_access_mode(&mut self, mode: Option<AccessMode>) {
        let element = self.element_mut();
        if mode != Some(AccessMode::Mapped) {
            element.remove_options(["@fmode", "@dmode"]);
        }
        element.set("@accessmode", mode.as_ref().map(AccessMode::as_str));
    }

    /// Also drops the options of the old driver.
    pub fn set_driver(&mut self, driver: &FilesystemDriver) {
        if self.driver() == *driver {
            return;
        }
        if *driver == FilesystemDriver::Virtiofs {
            // It supports nothing else.
            self.set_access_mode(Some(AccessMode::Passthrough));
            self.element_mut().set("@multidevs", None);
        }
        let element = self.element_mut();
        element.remove("binary");
        let new = Element::new("driver").with("@type", driver.as_str());
        element.replace("driver", new, &["driver", "binary", "source", "target"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_resolution_gets_enough_memory() {
        let mut video = Video::new(VideoModel::Vga);
        video.set_resolution(Some((1920, 1080)));
        assert_eq!(video.vram(), None);
        video.set_resolution(Some((3840, 2160)));
        assert_eq!(video.vram(), Some(32 * 1024));
        video.set_resolution(None);
        assert_eq!(video.resolution(), None);
        assert!(video.element().find("model/resolution").is_none());

        let mut qxl = Video::new(VideoModel::Qxl);
        qxl.set_resolution(Some((3840, 2160)));
        assert_eq!((qxl.vram(), qxl.vga_memory()), (None, Some(32 * 1024)));
    }

    #[test]
    fn another_sound_card_loses_what_only_the_old_one_has() {
        let xml =
            "<sound model='ich9'><codec type='micro'/><audio id='2'/><address type='pci'/></sound>";
        let mut sound = Sound(Element::parse(xml).unwrap());
        sound.set_model(&SoundModel::Ich6);
        assert_eq!(sound.codec(), Some(SoundCodec::Micro));
        assert!(sound.element().find("address").is_none());
        sound.set_model(&SoundModel::Usb);
        assert_eq!((sound.codec(), sound.audio_id()), (None, Some(2)));
        sound.set_multichannel(Some(true));
        sound.set_model(&SoundModel::Virtio);
        assert_eq!(sound.multichannel(), None);
    }

    #[test]
    fn an_input_device_only_has_a_bus_that_works() {
        let mut input = Input::new(&InputKind::Mouse, &InputBus::Ps2);
        input.set_kind(&InputKind::Tablet);
        assert_eq!(input.bus(), Some(InputBus::Usb));
        input.set_kind(&InputKind::Evdev);
        input.set_device("/dev/input/event7");
        input.set_kind(&InputKind::Passthrough);
        assert_eq!(
            input.element().to_string(),
            "<input type='passthrough' bus='virtio'>\n  <source evdev='/dev/input/event7'/>\n</input>"
        );
        input.set_kind(&InputKind::Keyboard);
        assert_eq!(
            input.element().to_string(),
            "<input type='keyboard' bus='virtio'/>"
        );
    }

    #[test]
    fn a_balloon_that_is_off_has_no_settings() {
        let xml = "<memballoon model='virtio' autodeflate='on' freePageReporting='on'>\
                   <stats period='10'/><address type='pci'/></memballoon>";
        let mut balloon = MemoryBalloon(Element::parse(xml).unwrap());
        assert_eq!(balloon.stats_period(), Some(10));
        balloon.set_model(&BalloonModel::None);
        assert_eq!(balloon.element().to_string(), "<memballoon model='none'/>");
    }

    #[test]
    fn another_sound_output_keeps_the_format() {
        let xml = "<audio id='1' type='pulseaudio' serverName='a' timerPeriod='40'>\
                   <input name='x' latency='9'/>\
                   <output name='y' voices='2'/></audio>";
        let mut audio = Audio(Element::parse(xml).unwrap());
        audio.set_kind(&AudioKind::Alsa);
        assert_eq!(
            audio.element().to_string(),
            "<audio id='1' type='alsa' timerPeriod='40'><output voices='2'/></audio>"
        );
        audio.set_kind(&AudioKind::None);
        assert!(audio.element().find("output").is_none());
    }

    #[test]
    fn changing_media_keeps_the_drive() {
        let xml = "<disk type='file' device='cdrom'>\n  \
                   <driver name='qemu' type='raw'/>\n  \
                   <source file='/a.iso' startupPolicy='optional' index='2'/>\n  \
                   <backingStore/>\n  \
                   <target dev='sda' bus='sata'/>\n  \
                   <readonly/>\n\
                   </disk>";
        let mut disk = Disk(Element::parse(xml).unwrap());
        assert!(disk.is_removable() && disk.read_only());
        let iso = DiskSource::File("/a.iso".into());
        assert_eq!(disk.source().as_ref(), Some(&iso));
        disk.set_source(Some(&iso));
        assert_eq!(disk.element().to_string(), xml);

        disk.set_source(Some(&DiskSource::Block("/dev/sr0".into())));
        assert_eq!(
            disk.element().to_string(),
            "<disk type='block' device='cdrom'>\n  \
             <driver name='qemu' type='raw'/>\n  \
             <source dev='/dev/sr0' startupPolicy='optional'/>\n  \
             <target dev='sda' bus='sata'/>\n  \
             <readonly/>\n\
             </disk>"
        );
        disk.set_source(None);
        assert_eq!(disk.source(), None);
        assert_eq!(disk.element().get("@type"), Some("file"));
        assert_eq!(disk.target(), Some("sda"));
    }

    #[test]
    fn a_source_the_forms_do_not_know_stays() {
        let xml = "<disk type='network'><source protocol='nbd'><host name='a'/></source></disk>";
        let mut disk = Disk(Element::parse(xml).unwrap());
        let source = disk.source();
        assert_eq!(source, Some(DiskSource::Other("network".into())));
        disk.set_source(source.as_ref());
        assert_eq!(disk.element().to_string(), xml);
    }

    #[test]
    fn network_cards_switch_between_connections() {
        let network = NicSource::Network("default".into());
        let mut nic = Interface::new(&network, NicModel::Virtio);
        assert!(is_valid_mac(nic.mac().unwrap()));
        assert_eq!(nic.source(), network);
        for source in [
            NicSource::User(UserBackend::Passt),
            NicSource::User(UserBackend::Slirp),
            NicSource::Bridge("br0".into()),
            network,
        ] {
            nic.set_source(&source);
            assert_eq!(nic.source(), source);
        }
        assert!(nic.element().find("backend").is_none());
        let before = nic.element().to_string();
        nic.set_link_up(false);
        assert!(!nic.link_up());
        nic.set_link_up(true);
        assert_eq!(nic.element().to_string(), before);
    }

    #[test]
    fn a_user_network_loses_what_needs_a_device_on_the_host() {
        let options = "<vlan><tag id='4'/></vlan><port isolated='yes'/><script path='/a'/>\
                       <downscript path='/b'/><coalesce><rx><frames max='7'/></rx></coalesce>";
        let xml = format!(
            "<interface type='bridge'><source bridge='br0'/><target dev='a'/>\
             <driver name='qemu' queues='2'/>{options}<mtu size='1400'/></interface>"
        );
        let mut nic = Interface(Element::parse(&xml).unwrap());
        nic.set_source(&NicSource::Network("default".into()));
        for name in ["vlan", "port", "script", "downscript", "coalesce", "mtu"] {
            assert!(nic.element().find(name).is_some(), "{name}");
        }
        assert_eq!(nic.element().get("driver@queues"), Some("2"));
        nic.set_source(&NicSource::User(UserBackend::Passt));
        assert_eq!(
            nic.element().to_string(),
            "<interface type='user'><target dev='a'/><backend type='passt'/>\
             <driver name='qemu'/><mtu size='1400'/></interface>"
        );
        nic.set_source(&NicSource::User(UserBackend::Slirp));
        assert!(nic.element().find("mtu").is_none());

        let xml = "<interface type='ethernet'><target dev='a' managed='no'/></interface>";
        let mut nic = Interface(Element::parse(xml).unwrap());
        nic.set_source(&NicSource::Bridge("br0".into()));
        assert_eq!(nic.element().get("target@managed"), None);
        assert_eq!(nic.target(), Some("a"));
    }

    #[test]
    fn a_folder_only_keeps_the_options_of_its_permissions_and_method() {
        let xml = "<filesystem type='mount' accessmode='mapped' fmode='0644' dmode='0755' \
                   multidevs='remap'><driver type='path'/></filesystem>";
        let folder = || Filesystem(Element::parse(xml).unwrap());
        let options = |folder: &Filesystem<Element>| {
            ["@fmode", "@dmode", "@multidevs"].map(|name| folder.element().get(name).is_some())
        };
        let mut same = folder();
        same.set_access_mode(Some(AccessMode::Mapped));
        assert_eq!(options(&same), [true; 3]);
        // Without a mode, it is "passthrough".
        for mode in [
            Some(AccessMode::Passthrough),
            Some(AccessMode::Squash),
            None,
        ] {
            let mut other = folder();
            other.set_access_mode(mode.clone());
            assert_eq!(other.access_mode(), mode);
            assert_eq!(options(&other), [false, false, true]);
        }
        let mut virtiofs = folder();
        virtiofs.set_driver(&FilesystemDriver::Virtiofs);
        assert_eq!(options(&virtiofs), [false; 3]);
    }

    #[test]
    fn mac_addresses_are_checked() {
        assert!(is_valid_mac("52:54:00:aB:cd:ef"));
        for mac in [
            "",
            "52:54:00:ab:cd",
            "52:54:00:ab:cd:e",
            "53:54:00:ab:cd:ef",
            "52-54-00-ab-cd-ef",
            "00:00:00:00:00:00",
            "52:54:00:ab:cd:+1",
        ] {
            assert!(!is_valid_mac(mac), "{mac}");
        }
        assert_ne!(random_mac(), random_mac());
    }

    #[test]
    fn usb_devices_are_read_in_both_forms() {
        let id = UsbDevice::Id {
            vendor: 0x046d,
            product: 0xc52b,
        };
        let device = HostDevice::new_usb(&id);
        assert_eq!(device.element().get("source/vendor@id"), Some("0x046d"));
        assert_eq!(device.usb(), Some(id));
        let address = UsbDevice::Address { bus: 1, device: 12 };
        assert_eq!(HostDevice::new_usb(&address).usb(), Some(address));
        let pci = "<hostdev type='pci'><source><address bus='1' device='2'/></source></hostdev>";
        assert_eq!(HostDevice(Element::parse(pci).unwrap()).usb(), None);
    }

    #[test]
    fn backends_are_written_and_read_back() {
        let tpms = [
            TpmBackend::Emulator(Some(TpmVersion::V2)),
            TpmBackend::Emulator(None),
            TpmBackend::Passthrough("/dev/tpm0".into()),
            TpmBackend::External("/run/tpm.sock".into()),
        ];
        let mut tpm = Tpm::new(TpmModel::Crb, &TpmBackend::Emulator(Some(TpmVersion::V1)));
        for backend in tpms {
            tpm.set_backend(&backend);
            assert_eq!(tpm.backend(), backend);
        }
        assert_eq!(tpm.model(), Some(TpmModel::Crb));

        let rngs = [
            RngBackend::Random("/dev/urandom".into()),
            RngBackend::Egd {
                host: "localhost".into(),
                port: "1234".into(),
            },
            RngBackend::Builtin,
        ];
        let mut rng = Rng::new(&RngBackend::Builtin);
        for backend in rngs {
            rng.set_backend(&backend);
            assert_eq!(rng.backend(), backend);
        }
    }

    #[test]
    fn a_tpm_keeps_its_encryption_when_the_version_changes() {
        let xml = "<tpm model='tpm-crb'><backend type='emulator' version='1.2'>\
                   <encryption secret='x'/><profile name='y'/></backend></tpm>";
        let mut tpm = Tpm(Element::parse(xml).unwrap());
        tpm.set_backend(&TpmBackend::Emulator(Some(TpmVersion::V2)));
        assert_eq!(
            tpm.element().to_string(),
            xml.replace("1.2", "2.0").replace("<profile name='y'/>", "")
        );
    }

    #[test]
    fn an_emulated_tpm_has_storage_banks_and_a_profile() {
        let xml = "<tpm model='tpm-crb'><backend type='emulator' version='2.0'>\
                   <profile name='default-v1'/></backend></tpm>";
        let mut tpm = Tpm(Element::parse(xml).unwrap());
        assert_eq!((tpm.profile(), tpm.storage()), (None, None));
        let folder = TpmStorage::Folder("/a/web-tpm".into());
        tpm.set_storage(Some(&folder));
        assert_eq!(tpm.storage(), Some(folder));
        tpm.set_pcr_bank("sha256", true);
        tpm.set_pcr_bank("sha384", true);
        tpm.set_pcr_bank("sha256", false);
        assert!(tpm.has_pcr_bank("sha384") && !tpm.has_pcr_bank("sha256"));
        tpm.set_profile(Some("custom"));
        tpm.set_remove_disabled(Some("check"));
        let profile = tpm.element().find("backend/profile").unwrap();
        assert_eq!(
            profile.to_string(),
            "<profile source='custom' removeDisabled='check'/>"
        );

        tpm.set_storage(None);
        tpm.set_pcr_bank("sha384", false);
        tpm.set_profile(None);
        let backend = tpm.element().find("backend").unwrap();
        assert_eq!(
            backend.to_string(),
            "<backend type='emulator' version='2.0'/>"
        );
    }

    #[test]
    fn switching_the_video_model_drops_its_options() {
        let xml = "<video><model type='qxl' ram='65536' vram='65536' vgamem='16384' heads='2'/>\
                   <address type='pci'/></video>";
        let mut video = Video(Element::parse(xml).unwrap());
        assert_eq!((video.vram(), video.heads()), (Some(65536), Some(2)));
        video.set_model(&VideoModel::Virtio);
        assert_eq!(
            video.element().to_string(),
            "<video><model type='virtio' heads='2'/></video>"
        );
    }
}
