// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Names for everything in a VM's definition, in plain language.

use gettextrs::gettext;
use virtual_commando_xml::{
    AudioKind, BalloonModel, Channel, CharDevice, CharKind, Controller, ControllerType, CpuModel,
    Disk, DiskBus, DiskDevice, DiskSource, DomainDef, Element, Filesystem, FilesystemDriver,
    Firmware, Graphics, GraphicsType, HostDevice, Input, InputBus, InputKind, Interface,
    MemoryBalloon, NicSource, Rng, RngBackend, SerialModel, SoundModel, Tpm, TpmBackend, UsbDevice,
    UserBackend, Video, VideoModel, Watchdog, WatchdogAction, WatchdogModel,
};

use crate::format;

/// A device as the user sees it in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Description {
    pub icon: &'static str,
    pub title: String,
    pub summary: String,
}

fn description(icon: &'static str, title: String, parts: Vec<Option<String>>) -> Description {
    Description {
        icon,
        title,
        summary: join(parts),
    }
}

pub fn join(parts: Vec<Option<String>>) -> String {
    let parts: Vec<_> = parts
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(" · ")
}

/// `None` for what is not worth a line, such as the parts of the PCI bus that
/// libvirt adds by itself.
pub fn describe(device: &Element) -> Option<Description> {
    let attribute = |path| device.get(path).map(str::to_owned);
    Some(match device.name() {
        "emulator" => return None,
        "disk" => disk(&Disk(device)),
        "controller" => return controller(&Controller(device)),
        "interface" => interface(&Interface(device)),
        "graphics" => {
            let kind = Graphics(device).kind();
            description(
                "video-display-symbolic",
                gettext("Display"),
                vec![kind.map(|kind| graphics_name(&kind))],
            )
        }
        "video" => {
            let model = Video(device).model();
            description(
                "video-display-symbolic",
                gettext("Graphics Card"),
                vec![model.map(|model| video_name(&model))],
            )
        }
        "tpm" => tpm(&Tpm(device)),
        "filesystem" => shared_folder(&Filesystem(device)),
        "hostdev" => host_device(&HostDevice(device)),
        "rng" => {
            let backend = match Rng(device).backend() {
                RngBackend::Random(path) => path,
                RngBackend::Builtin => gettext("built in"),
                RngBackend::Egd { host, port } => format!("{host}:{port}"),
                RngBackend::Other(kind) => kind,
            };
            description(
                "view-refresh-symbolic",
                gettext("Random Numbers"),
                vec![Some(backend)],
            )
        }
        "channel" => channel(&Channel(device)),
        "sound" => description(
            "audio-speakers-symbolic",
            gettext("Sound"),
            vec![attribute("@model").map(|model| sound_name(&model.as_str().into()))],
        ),
        "audio" => description(
            "audio-speakers-symbolic",
            gettext("Sound Output"),
            vec![attribute("@type").map(|kind| audio_name(&kind.as_str().into()))],
        ),
        "input" => {
            let input = Input(device);
            let kind = input.kind()?;
            let icon = match kind {
                InputKind::Keyboard => "input-keyboard-symbolic",
                InputKind::Tablet => "input-tablet-symbolic",
                _ => "input-mouse-symbolic",
            };
            let title = match kind {
                InputKind::Evdev | InputKind::Passthrough => gettext("Input"),
                ref kind => input_name(kind),
            };
            let detail = input.device().map(str::to_owned);
            let bus = input.bus().map(|bus| input_bus(&bus));
            description(icon, title, vec![detail.or(bus)])
        }
        "serial" | "parallel" | "console" => {
            let title = match device.name() {
                "serial" => gettext("Serial Port"),
                "parallel" => gettext("Parallel Port"),
                _ => gettext("Text Console"),
            };
            let port = CharDevice(device);
            let model = port.serial_model().filter(|_| device.name() == "serial");
            description(
                "utilities-terminal-symbolic",
                title,
                vec![
                    port.kind().map(|kind| char_name(&kind)),
                    model.map(|model| serial_name(&model)),
                ],
            )
        }
        "redirdev" => {
            let kind = CharDevice(device).kind();
            description(
                "media-removable-symbolic",
                gettext("USB Redirection"),
                vec![kind.map(|kind| char_name(&kind))],
            )
        }
        "memballoon" => {
            let model = MemoryBalloon(device).model();
            description(
                "vc-memory-symbolic",
                gettext("Memory Balloon"),
                vec![model.map(|model| balloon_name(&model))],
            )
        }
        "watchdog" => {
            let watchdog = Watchdog(device);
            description(
                "alarm-symbolic",
                gettext("Watchdog"),
                vec![
                    watchdog.model().map(|model| watchdog_name(&model)),
                    watchdog.action().map(|action| watchdog_action(&action)),
                ],
            )
        }
        "panic" => description(
            "dialog-warning-symbolic",
            gettext("Crash Notifier"),
            vec![attribute("@model")],
        ),
        "vsock" => description(
            "network-wired-symbolic",
            "vsock".into(),
            vec![attribute("cid@address")],
        ),
        other => description(
            "application-x-addon-symbolic",
            other.into(),
            vec![attribute("@model").or_else(|| attribute("@type"))],
        ),
    })
}

/// Whether the Details page has a line for this device. The rest is only in
/// the hardware editor.
pub fn is_important(device: &Element) -> bool {
    matches!(
        device.name(),
        "disk" | "interface" | "tpm" | "filesystem" | "hostdev"
    )
}

fn upper(text: String) -> String {
    text.to_uppercase()
}

fn disk(disk: &Disk<&Element>) -> Description {
    let (icon, title) = match disk.device_type() {
        Some(DiskDevice::CdRom) => ("drive-optical-symbolic", gettext("CD/DVD")),
        Some(DiskDevice::Floppy) => ("media-floppy-symbolic", gettext("Floppy")),
        _ => ("drive-harddisk-symbolic", gettext("Hard Disk")),
    };
    let source = match disk.source() {
        Some(source) => source_name(&source),
        None if disk.is_removable() => gettext("Empty"),
        None => gettext("No image yet"),
    };
    let has_image = !disk.is_removable() && disk.source().is_some();
    let format = disk.format().filter(|_| has_image);
    description(
        icon,
        title,
        vec![
            Some(source),
            disk.bus().map(|bus| bus_name(&bus)),
            format.map(|format| format.to_string()),
        ],
    )
}

fn controller(controller: &Controller<&Element>) -> Option<Description> {
    if controller.is_companion() {
        return None;
    }
    let kind = controller.kind()?;
    let model = if controller.is_usb() {
        Some(usb_model_name(controller.model()))
    } else {
        controller.model().map(controller_model)
    };
    let name = match &kind {
        ControllerType::Pci => return None,
        ControllerType::Nvme => "NVMe".into(),
        ControllerType::VirtioSerial => "VirtIO Serial".into(),
        ControllerType::Ccid => gettext("Smartcard"),
        other => upper(other.to_string()),
    };
    Some(description(
        "application-x-addon-symbolic",
        gettext("{type} Controller").replace("{type}", &name),
        vec![model],
    ))
}

/// The version of USB says more than the names of the models.
pub fn usb_model_name(model: Option<&str>) -> String {
    let version = match model {
        None => return gettext("Default"),
        Some("none") => return gettext("None"),
        Some("qemu-xhci") => return "USB 3".into(),
        Some("ich9-ehci1") => return "USB 2".into(),
        Some("nec-xhci") => "USB 3",
        Some("ehci") => "USB 2",
        Some(model) if model.ends_with("hci") || model.contains("-uhci") => "USB 1",
        Some(model) => return model.into(),
    };
    format!("{version} ({})", model.unwrap_or_default())
}

fn interface(interface: &Interface<&Element>) -> Description {
    description(
        "network-wired-symbolic",
        gettext("Network"),
        vec![
            Some(network_name(&interface.source())),
            interface.model().map(|model| model.to_string()),
            (!interface.link_up()).then(|| gettext("unplugged")),
        ],
    )
}

fn tpm(tpm: &Tpm<&Element>) -> Description {
    let (version, backend) = match tpm.backend() {
        TpmBackend::Emulator(version) => (version, gettext("emulated")),
        TpmBackend::Passthrough(device) => (None, device),
        TpmBackend::External(_) => (None, gettext("external")),
        TpmBackend::Other(kind) => (None, kind),
    };
    description(
        "security-high-symbolic",
        "TPM".into(),
        vec![
            version.map(|version| version.to_string()),
            Some(backend),
            tpm.model().map(|model| model.to_string()),
        ],
    )
}

fn shared_folder(folder: &Filesystem<&Element>) -> Description {
    let driver = match folder.driver() {
        FilesystemDriver::Path => "9p".into(),
        driver => driver.to_string(),
    };
    description(
        "folder-publicshare-symbolic",
        gettext("Shared Folder"),
        vec![folder.source().map(str::to_owned), Some(driver)],
    )
}

fn channel(channel: &Channel<&Element>) -> Description {
    let name = channel.name().unwrap_or_default();
    let title = match name {
        "org.qemu.guest_agent.0" => gettext("Guest Agent"),
        "com.redhat.spice.0" => gettext("SPICE Agent"),
        _ => gettext("Channel"),
    };
    description(
        "utilities-terminal-symbolic",
        title,
        vec![Some(name.to_owned())],
    )
}

fn host_device(device: &HostDevice<&Element>) -> Description {
    let (icon, title, name) = match device.usb() {
        Some(usb) => (
            "media-removable-symbolic",
            gettext("USB Device"),
            usb_name(&usb),
        ),
        None => (
            "application-x-addon-symbolic",
            gettext("Host Device"),
            upper(device.kind().unwrap_or_default().to_owned()),
        ),
    };
    description(icon, title, vec![Some(name)])
}

pub fn usb_name(device: &UsbDevice) -> String {
    match device {
        UsbDevice::Id { vendor, product } => format!("{vendor:04x}:{product:04x}"),
        UsbDevice::Address { bus, device } => gettext("Bus {bus}, device {device}")
            .replace("{bus}", &bus.to_string())
            .replace("{device}", &device.to_string()),
    }
}

/// The file name is enough to tell disks apart.
pub fn source_name(source: &DiskSource) -> String {
    match source {
        DiskSource::File(path) => path.rsplit('/').next().unwrap_or(path).into(),
        DiskSource::Block(device) => device.clone(),
        DiskSource::Volume { pool, volume } => format!("{pool}/{volume}"),
        DiskSource::Other(kind) => kind.clone(),
    }
}

pub fn bus_name(bus: &DiskBus) -> String {
    match bus {
        DiskBus::Virtio => "VirtIO".into(),
        DiskBus::Fdc => "FDC".into(),
        DiskBus::Nvme => "NVMe".into(),
        other => other.as_str().to_uppercase(),
    }
}

pub fn network_name(source: &NicSource) -> String {
    match source {
        NicSource::Network(name) => name.clone(),
        NicSource::Bridge(name) => gettext("Bridge {name}").replace("{name}", name),
        NicSource::User(UserBackend::Passt) => gettext("User mode (passt)"),
        NicSource::User(_) => gettext("User mode"),
        NicSource::Other(kind) => kind.clone(),
    }
}

pub fn graphics_name(kind: &GraphicsType) -> String {
    match kind {
        GraphicsType::DBus => "libmks (Beta)".into(),
        GraphicsType::EglHeadless => "EGL".into(),
        other => other.as_str().to_uppercase(),
    }
}

pub fn video_name(model: &VideoModel) -> String {
    match model {
        VideoModel::Virtio => "VirtIO".into(),
        VideoModel::Qxl => "QXL".into(),
        VideoModel::Vga => "VGA".into(),
        VideoModel::Bochs => "Bochs".into(),
        VideoModel::Vmvga => "VMware SVGA".into(),
        VideoModel::Cirrus => "Cirrus".into(),
        VideoModel::None => gettext("None"),
        other => other.to_string(),
    }
}

pub fn sound_name(model: &SoundModel) -> String {
    match model {
        SoundModel::Ich9 => "HD Audio (ICH9)".into(),
        SoundModel::Ich6 => "HD Audio (ICH6)".into(),
        SoundModel::Virtio => "VirtIO".into(),
        SoundModel::Usb => "USB".into(),
        SoundModel::Ac97 => "AC97".into(),
        SoundModel::Es1370 => "ES1370".into(),
        SoundModel::Sb16 => "Sound Blaster 16".into(),
        SoundModel::Speaker => gettext("PC speaker"),
        SoundModel::Other(other) => other.clone(),
    }
}

pub fn audio_name(kind: &AudioKind) -> String {
    match kind {
        AudioKind::Spice => "SPICE".into(),
        AudioKind::DBus => "libmks (Beta)".into(),
        AudioKind::PipeWire => "PipeWire".into(),
        AudioKind::PulseAudio => "PulseAudio".into(),
        AudioKind::Alsa => "ALSA".into(),
        AudioKind::Jack => "JACK".into(),
        AudioKind::Oss => "OSS".into(),
        AudioKind::Sdl => "SDL".into(),
        AudioKind::File => gettext("A file"),
        AudioKind::None => gettext("No sound"),
        AudioKind::Other(other) => other.clone(),
    }
}

pub fn watchdog_name(model: &WatchdogModel) -> String {
    match model {
        WatchdogModel::Itco => "iTCO".into(),
        WatchdogModel::I6300Esb => "Intel 6300ESB".into(),
        WatchdogModel::Ib700 => "iBASE IB700".into(),
        WatchdogModel::Diag288 => "DIAG288".into(),
        WatchdogModel::Other(other) => other.clone(),
    }
}

pub fn watchdog_action(action: &WatchdogAction) -> String {
    match action {
        WatchdogAction::Reset => gettext("Reset"),
        WatchdogAction::PowerOff => gettext("Force off"),
        WatchdogAction::Shutdown => gettext("Shut down"),
        WatchdogAction::Pause => gettext("Pause"),
        WatchdogAction::Dump => gettext("Save its memory"),
        WatchdogAction::InjectNmi => gettext("Interrupt it (NMI)"),
        WatchdogAction::Nothing => gettext("Do nothing"),
        WatchdogAction::Other(other) => other.clone(),
    }
}

pub fn balloon_name(model: &BalloonModel) -> String {
    match model {
        BalloonModel::Virtio => "VirtIO".into(),
        BalloonModel::Transitional => gettext("VirtIO (transitional)"),
        BalloonModel::NonTransitional => gettext("VirtIO (non-transitional)"),
        BalloonModel::None => gettext("None"),
        BalloonModel::Other(other) => other.clone(),
    }
}

pub fn controller_model(model: &str) -> String {
    match model {
        "virtio-scsi" | "virtio" => "VirtIO".into(),
        "virtio-transitional" => gettext("VirtIO (transitional)"),
        "virtio-non-transitional" => gettext("VirtIO (non-transitional)"),
        "lsilogic" => "LSI Logic".into(),
        "lsisas1068" => "LSI SAS 1068".into(),
        "lsisas1078" => "LSI SAS 1078".into(),
        "vmpvscsi" => "VMware PVSCSI".into(),
        "am53c974" => "AMD AM53C974".into(),
        "dc390" => "Tekram DC-390".into(),
        other => other.into(),
    }
}

pub fn input_name(kind: &InputKind) -> String {
    match kind {
        InputKind::Tablet => gettext("Tablet"),
        InputKind::Mouse => gettext("Mouse"),
        InputKind::Keyboard => gettext("Keyboard"),
        InputKind::Evdev => gettext("Device of the host"),
        InputKind::Passthrough => gettext("Device of the host (VirtIO)"),
        InputKind::Other(other) => other.clone(),
    }
}

pub fn input_bus(bus: &InputBus) -> String {
    match bus {
        InputBus::Usb => "USB".into(),
        InputBus::Virtio => "VirtIO".into(),
        InputBus::Ps2 => "PS/2".into(),
        InputBus::Xen => "Xen".into(),
        InputBus::Other(other) => other.clone(),
    }
}

/// What is at the other end of a serial port.
pub fn char_name(kind: &CharKind) -> String {
    match kind {
        CharKind::Pty => gettext("A terminal"),
        CharKind::File => gettext("A file"),
        CharKind::Unix => gettext("A socket"),
        CharKind::Tcp => gettext("The network (TCP)"),
        CharKind::Udp => gettext("The network (UDP)"),
        CharKind::Dev => gettext("A port of the host"),
        CharKind::Pipe => gettext("A pipe"),
        CharKind::Stdio => gettext("The log"),
        CharKind::Null => gettext("Nothing"),
        CharKind::Spice | CharKind::SpicePort => "SPICE".into(),
        CharKind::Other(other) => other.clone(),
    }
}

pub fn serial_name(model: &SerialModel) -> String {
    match model {
        SerialModel::Isa => "ISA".into(),
        SerialModel::Pci => "PCI".into(),
        SerialModel::Usb => "USB".into(),
        SerialModel::Debug => gettext("Firmware messages"),
        SerialModel::Other(other) => other.clone(),
    }
}

pub fn firmware_name(firmware: Firmware) -> String {
    match firmware {
        Firmware::Bios => "BIOS".into(),
        Firmware::Uefi { secure_boot: true } => gettext("UEFI · Secure Boot"),
        Firmware::Uefi { secure_boot: false } => "UEFI".into(),
        Firmware::UefiWithoutKeys => gettext("UEFI · No Secure Boot Keys"),
    }
}

/// `None` for the hypervisor's default.
pub fn cpu_name(model: &CpuModel) -> Option<String> {
    Some(match model {
        CpuModel::Default => return None,
        CpuModel::HostPassthrough => "host-passthrough".into(),
        CpuModel::HostModel => "host-model".into(),
        CpuModel::Maximum => "maximum".into(),
        CpuModel::Custom(name) => name.clone(),
    })
}

pub fn processor(domain: &DomainDef) -> Description {
    let (vcpus, max) = (domain.vcpus(), domain.max_vcpus());
    let max = (max > vcpus).then(|| gettext("up to {n}").replace("{n}", &max.to_string()));
    description(
        "vc-cpu-symbolic",
        gettext("Processor"),
        vec![Some(format::vcpus(vcpus)), max, cpu_name(&domain.cpu())],
    )
}

pub fn memory(domain: &DomainDef) -> Option<Description> {
    let memory = domain.memory()?;
    let max = domain.max_memory().filter(|&max| max > memory);
    let max = max.map(|max| gettext("up to {size}").replace("{size}", &format::bytes(max)));
    Some(description(
        "vc-memory-symbolic",
        gettext("Memory"),
        vec![Some(format::bytes(memory)), max],
    ))
}
