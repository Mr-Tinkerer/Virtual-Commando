// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the options of the lists mean. A row shows the text of the option that
//! is chosen. A value that this version does not know has none.

use gettextrs::gettext;
use virtual_commando_xml::{
    AccessMode, AudioKind, BalloonModel, CacheMode, CharKind, CpuModel, DEFAULT_DEBUG_IOBASE,
    DiscardMode, DiskBus, DiskFormat, FIRMWARE_IOBASE, FilesystemDriver, Firmware, GraphicsType,
    InputBus, InputKind, IoMode, NicModel, NicSource, RngBackend, SerialModel, SoundCodec,
    SoundModel, TpmModel, TpmVersion, UserBackend, VideoModel, WatchdogAction, WatchdogModel,
};

use super::other::Reach;

/// For a list whose options need no explanation.
pub fn none<T>(_: &T) -> String {
    String::new()
}

fn default() -> String {
    gettext("The hypervisor decides")
}

pub fn processor(model: &CpuModel) -> String {
    match model {
        CpuModel::Default => {
            gettext("The hypervisor decides. That is often an old model with few features.")
        }
        CpuModel::HostPassthrough => gettext(
            "The fastest. The virtual machine can only move to hosts with the same processor.",
        ),
        CpuModel::HostModel => {
            gettext("Nearly as fast, and can move to hosts with a similar processor")
        }
        CpuModel::Maximum => {
            gettext("Every feature that is possible on this host. It should not move to others.")
        }
        CpuModel::Custom(_) => {
            gettext("Can move to every host whose processor has the features of the model")
        }
    }
}

pub fn firmware(firmware: &Option<Firmware>) -> String {
    let Some(firmware) = firmware else {
        return gettext("Set in the XML");
    };
    let warning =
        gettext("An installed guest usually only starts with the firmware it was installed with.");
    format!("{} {warning}", firmware_about(*firmware))
}

pub fn firmware_about(firmware: Firmware) -> String {
    match firmware {
        Firmware::Bios => gettext("For old systems."),
        Firmware::Uefi { secure_boot: false } => gettext("For current systems."),
        Firmware::Uefi { secure_boot: true } => {
            gettext("Only starts systems with a trusted signature, such as Windows 11.")
        }
        Firmware::UefiWithoutKeys => gettext(
            "Could check signatures, but starts any system until you or the guest add keys to it.",
        ),
    }
}

pub fn bus(bus: &Option<DiskBus>) -> String {
    match bus {
        Some(DiskBus::Virtio) => gettext("The fastest, if the guest has a driver for it"),
        Some(DiskBus::Scsi) => {
            gettext("Fast, and good for many disks. The guest needs a driver for it.")
        }
        Some(DiskBus::Sata) => gettext("Slower, but nearly every guest has a driver for it"),
        Some(DiskBus::Ide) => gettext("Slow. Only for very old guests."),
        Some(DiskBus::Usb) => gettext("Looks like a USB drive to the guest"),
        Some(DiskBus::Nvme) => {
            gettext("Looks like an NVMe SSD to the guest. Current systems have a driver for it.")
        }
        Some(_) => String::new(),
        None => default(),
    }
}

fn format_text(format: &DiskFormat) -> String {
    match format {
        DiskFormat::Qcow2 => gettext("Grows as it fills up, and can have snapshots."),
        DiskFormat::Raw => gettext("A plain copy of the disk. Fast, but without snapshots."),
        DiskFormat::Vmdk => gettext("The format of VMware."),
        DiskFormat::Vdi => gettext("The format of VirtualBox."),
        DiskFormat::Vpc => {
            gettext("The VHD format of Virtual PC and of older versions of Hyper-V.")
        }
        _ => String::new(),
    }
}

pub fn new_format(format: &DiskFormat) -> String {
    format_text(format)
}

/// For an image that exists.
pub fn format(format: &Option<DiskFormat>) -> String {
    let about = format.as_ref().map_or_else(String::new, format_text);
    let warning = gettext("Another choice does not convert the image.");
    format!("{about} {warning}").trim_start().to_owned()
}

pub fn cache(cache: &Option<CacheMode>) -> String {
    match cache {
        None | Some(CacheMode::Default) => {
            gettext("The hypervisor decides. That is usually “writeback”.")
        }
        Some(CacheMode::None) => {
            gettext("Skips the memory of the host. Good for fast drives, and for “native” I/O.")
        }
        Some(CacheMode::WriteThrough) => {
            gettext("Very safe, but slow, because every write waits for the drive")
        }
        Some(CacheMode::WriteBack) => {
            gettext("Fast. The host keeps writes in memory until the guest asks to save them.")
        }
        Some(CacheMode::DirectSync) => {
            gettext("Skips the memory of the host, and every write waits for the drive. Slow.")
        }
        Some(CacheMode::Unsafe) => {
            gettext("The fastest, but the data can be lost when the host crashes")
        }
        Some(CacheMode::Other(_)) => String::new(),
    }
}

pub fn io_mode(mode: &Option<IoMode>) -> String {
    match mode {
        None => gettext("The hypervisor decides. That is usually “threads”."),
        Some(IoMode::Threads) => gettext("Works with every cache mode"),
        Some(IoMode::Native) => gettext("Fast, but needs a cache of “none” or “directsync”"),
        Some(IoMode::IoUring) => gettext("The newest way, and fast with every cache mode"),
        Some(IoMode::Other(_)) => String::new(),
    }
}

pub fn discard(mode: &Option<DiscardMode>, is_on_ssd: bool) -> String {
    let is_unmap = *mode == Some(DiscardMode::Unmap);
    let about = match mode {
        None => gettext(
            "The hypervisor decides. Usually, space that the guest frees stays in use on the host.",
        ),
        Some(DiscardMode::Unmap) => gettext("Space that the guest frees goes back to the host."),
        Some(DiscardMode::Ignore) => {
            gettext("Space that the guest frees stays in use on the host.")
        }
        Some(DiscardMode::Other(_)) => String::new(),
    };
    let ssd = match (is_on_ssd, is_unmap) {
        (false, _) => return about,
        (true, true) => gettext("Good for this image, because it is on an SSD."),
        (true, false) => gettext("This image is on an SSD, where “unmap” is better."),
    };
    format!("{about} {ssd}").trim_start().to_owned()
}

pub fn nic(model: &Option<NicModel>) -> String {
    match model {
        Some(NicModel::Virtio) => gettext("The fastest, if the guest has a driver for it"),
        Some(NicModel::E1000e) => gettext(
            "Looks like an Intel card. Windows and most other systems have a driver for it.",
        ),
        Some(NicModel::E1000) => gettext("Looks like an older Intel card. For older systems."),
        Some(NicModel::Rtl8139) => {
            gettext("Looks like an old Realtek card. Slow, and only for very old systems.")
        }
        Some(NicModel::Igb) => gettext("Looks like an Intel card for servers"),
        Some(NicModel::Vmxnet3) => {
            gettext("The card of VMware. For guests that came from there and have its driver.")
        }
        Some(_) => String::new(),
        None => default(),
    }
}

pub fn network(source: &Option<NicSource>) -> String {
    match source {
        Some(NicSource::User(UserBackend::Passt)) => {
            gettext("Fast. A program of its own on the host.")
        }
        Some(NicSource::User(UserBackend::Slirp)) => gettext("Slower. A part of QEMU."),
        _ => String::new(),
    }
}

pub fn usb_model(model: &Option<String>) -> String {
    match model.as_deref() {
        Some("qemu-xhci") => {
            gettext("The best choice for current systems. Older devices also work with it.")
        }
        Some("ich9-ehci1") => {
            gettext("For guests without a driver for USB 3, such as Windows 7 and older")
        }
        Some("none") => gettext("The virtual machine has no USB"),
        None => gettext("The hypervisor decides. That is often USB 1, which is slow."),
        Some(_) => String::new(),
    }
}

pub fn graphics(kind: &Option<GraphicsType>) -> String {
    match kind {
        Some(GraphicsType::Spice) => gettext("Can also carry sound, the clipboard and USB devices"),
        Some(GraphicsType::Vnc) => {
            gettext("Works with many viewers, but not in this app, and only has the picture")
        }
        Some(GraphicsType::DBus) => gettext("The fastest, but only for this app on this computer"),
        _ => String::new(),
    }
}

pub fn listen(kind: &str) -> String {
    match kind {
        "address" => gettext("Other apps can connect to an address and a port of the host"),
        "none" => gettext("Only apps that connect through libvirt, such as this one"),
        _ => gettext("Set in the XML"),
    }
}

pub fn listen_address(address: &Reach) -> String {
    match address {
        Reach::Default => {
            gettext("The host's configuration decides. That is usually only the host itself.")
        }
        Reach::Localhost => gettext("Only apps on the host itself can connect"),
        Reach::All => gettext("Every computer that reaches the host can connect. Set a password."),
        Reach::Interface => gettext(
            "Computers that reach the host through that interface can connect. Set a password.",
        ),
    }
}

pub fn video(model: &Option<VideoModel>) -> String {
    match model {
        Some(VideoModel::Virtio) => gettext("The best choice for most guests"),
        Some(VideoModel::Qxl) => gettext("Made for SPICE. Good for older guests with its driver."),
        Some(VideoModel::Vga) => gettext("Works in every guest, but is slow"),
        Some(VideoModel::Bochs) => gettext("Simple. For guests that start with UEFI."),
        Some(VideoModel::Ramfb) => {
            gettext("Very simple. Shows a picture until a real card takes over.")
        }
        Some(VideoModel::Vmvga) => gettext("The card of VMware. For guests that come from there."),
        Some(VideoModel::Cirrus) => gettext("Only for very old guests"),
        Some(VideoModel::None) => gettext("No graphics card, so the console has no picture"),
        Some(VideoModel::Other(_)) => String::new(),
        None => default(),
    }
}

pub fn sound_model(model: &Option<SoundModel>) -> String {
    match model {
        Some(SoundModel::Ich9) => gettext("The best choice for most guests"),
        Some(SoundModel::Virtio) => {
            gettext("Fast, but only current Linux guests have a driver for it")
        }
        Some(SoundModel::Usb) => gettext("Works without a sound card, and can have surround sound"),
        Some(SoundModel::Ich6) => gettext("Like ICH9, for older guests"),
        Some(SoundModel::Ac97) => gettext("For old guests, such as Windows XP"),
        Some(SoundModel::Es1370) => gettext("For guests from around the year 2000"),
        Some(SoundModel::Sb16) => gettext("For DOS and very old versions of Windows"),
        Some(SoundModel::Speaker) => gettext("Only beeps"),
        _ => String::new(),
    }
}

pub fn sound_codec(codec: &Option<SoundCodec>) -> String {
    match codec {
        Some(SoundCodec::Duplex) => gettext("The guest can play and record"),
        Some(SoundCodec::Micro) => gettext(
            "The guest can play and record. Helps guests that only record from microphones.",
        ),
        Some(SoundCodec::Output) => gettext("The guest can only play"),
        Some(SoundCodec::Other(_)) => String::new(),
        None => gettext("The hypervisor decides. That is usually line out and line in."),
    }
}

pub fn audio(kind: &Option<AudioKind>) -> String {
    let Some(kind) = kind else {
        return String::new();
    };
    match kind {
        AudioKind::Spice => gettext("The app with the display plays it, also on another computer"),
        AudioKind::DBus => gettext("This app plays it, together with the libmks (Beta) display"),
        AudioKind::PipeWire => gettext(
            "The host plays it, also without an open console. QEMU needs access to the PipeWire of a user.",
        ),
        AudioKind::PulseAudio => gettext(
            "The host plays it, also without an open console. QEMU needs access to the PulseAudio of a user, and does not find its server by itself.",
        ),
        AudioKind::Alsa => gettext(
            "The host's sound card plays it directly. Often silent when the host uses PipeWire or PulseAudio. Then choose that instead.",
        ),
        AudioKind::Jack => gettext("For music software on the host"),
        AudioKind::Oss => gettext("The old sound system, mostly for BSD"),
        AudioKind::Sdl => gettext(
            "The host plays it through the SDL library. Often silent when the host uses PipeWire or PulseAudio. Then choose that instead.",
        ),
        AudioKind::File => gettext("Nobody hears it. QEMU records it to a WAV file on the host."),
        AudioKind::None => gettext("The guest can have a sound card, but nobody hears it"),
        AudioKind::Other(_) => String::new(),
    }
}

pub fn sound_format(format: &str) -> String {
    match format {
        "s8" => gettext("8 bits, signed"),
        "u8" => gettext("8 bits, unsigned"),
        "s16" => gettext("16 bits, signed. The same as a CD."),
        "u16" => gettext("16 bits, unsigned"),
        "s32" => gettext("32 bits, signed"),
        "u32" => gettext("32 bits, unsigned"),
        "f32" => gettext("32 bits, floating point"),
        "" => default(),
        _ => String::new(),
    }
}

pub fn watchdog_model(model: &Option<WatchdogModel>) -> String {
    match model {
        Some(WatchdogModel::Itco) => {
            gettext("Part of the Q35 chipset, so it is always there. Most guests have a driver.")
        }
        Some(WatchdogModel::I6300Esb) => gettext("An extra card that works with every chipset"),
        Some(WatchdogModel::Ib700) => gettext("An old card, for very old guests"),
        Some(WatchdogModel::Diag288) => gettext("The one of IBM mainframes"),
        _ => String::new(),
    }
}

pub fn watchdog_action(action: &Option<WatchdogAction>) -> String {
    match action {
        Some(WatchdogAction::Reset) => {
            gettext("Starts it again, like the reset button. Unsaved data is lost.")
        }
        Some(WatchdogAction::PowerOff) => gettext("Turns it off at once. Unsaved data is lost."),
        Some(WatchdogAction::Shutdown) => {
            gettext("Asks the guest to shut down. A guest that hangs usually does not react.")
        }
        Some(WatchdogAction::Pause) => gettext("Stops it, so that you can look at it"),
        Some(WatchdogAction::Dump) => gettext(
            "Writes its memory to a file on the host, for finding the cause, and lets it go on",
        ),
        Some(WatchdogAction::InjectNmi) => {
            gettext("Many guests then crash on purpose and save a report")
        }
        Some(WatchdogAction::Nothing) => gettext("The watchdog is there, but has no effect"),
        _ => String::new(),
    }
}

pub fn balloon(model: &Option<BalloonModel>) -> String {
    match model {
        Some(BalloonModel::Virtio) => gettext("The best choice for most guests"),
        Some(BalloonModel::Transitional) => {
            gettext("For old guests that only know the first version of VirtIO")
        }
        Some(BalloonModel::NonTransitional) => {
            gettext("Only for guests that know VirtIO 1.0 or newer")
        }
        Some(BalloonModel::None) => gettext("The guest always has its maximum of memory"),
        _ => String::new(),
    }
}

pub fn input(kind: &Option<InputKind>) -> String {
    match kind {
        Some(InputKind::Tablet) => {
            gettext("The pointer moves in and out of the console without capturing it")
        }
        Some(InputKind::Mouse) => {
            gettext("The console has to capture the pointer. Good for games.")
        }
        Some(InputKind::Keyboard) => gettext("Types what you type in the console"),
        Some(InputKind::Evdev) => gettext(
            "A keyboard or mouse of the host that switches between host and guest with a key press. Works without a console.",
        ),
        Some(InputKind::Passthrough) => {
            gettext("Only the guest has it while it runs. It needs a VirtIO driver.")
        }
        _ => String::new(),
    }
}

pub fn input_bus(bus: &Option<InputBus>) -> String {
    match bus {
        Some(InputBus::Usb) => gettext("Works in nearly every guest"),
        Some(InputBus::Virtio) => {
            gettext("Needs less work from the host, but a driver in the guest")
        }
        Some(InputBus::Ps2) => gettext("Built into every PC"),
        _ => String::new(),
    }
}

pub fn scsi_model(model: &Option<String>) -> String {
    match model.as_deref() {
        None => gettext("The hypervisor decides. That can be an old model."),
        Some("virtio-scsi") => gettext("The fastest, if the guest has a driver for it"),
        Some("lsilogic") => gettext("For old guests, such as Windows XP"),
        Some("lsisas1068") => gettext("For guests that come from VMware"),
        Some("lsisas1078") => gettext("For Windows Server 2008 and newer without VirtIO drivers"),
        Some("vmpvscsi") => gettext("The fast one of VMware. The guest needs VMware's driver."),
        Some("am53c974") => gettext("For very old guests"),
        Some("dc390") => gettext("Like AM53C974, with its own firmware"),
        _ => virtio_model(model),
    }
}

pub fn virtio_model(model: &Option<String>) -> String {
    match model.as_deref() {
        None => default(),
        Some("virtio") => gettext("The best choice for most guests"),
        Some("virtio-transitional") => {
            gettext("For old guests that only know the first version of VirtIO")
        }
        Some("virtio-non-transitional") => gettext("Only for guests that know VirtIO 1.0 or newer"),
        Some(_) => String::new(),
    }
}

pub fn char_kind(kind: &Option<CharKind>) -> String {
    match kind {
        Some(CharKind::Pty) => gettext("Open it with “virsh console”"),
        Some(CharKind::File) => gettext("Everything that the guest sends is written to a file"),
        Some(CharKind::Unix) => gettext("For a program on the host"),
        Some(CharKind::Tcp) => gettext("For a program on this or another computer"),
        Some(CharKind::Udp) => gettext("Sends single packets, which can get lost"),
        Some(CharKind::Dev) => gettext("The guest talks to what is plugged into the host"),
        Some(CharKind::Pipe) => gettext("For a program on the host that reads a named pipe"),
        Some(CharKind::Stdio) => gettext("Goes into QEMU's log file of the virtual machine"),
        Some(CharKind::Null) => gettext("The guest has it, but nobody listens"),
        Some(CharKind::Spice) => gettext("The app with the SPICE display hands over its devices"),
        Some(CharKind::SpicePort) => gettext("The app with the SPICE display can open it"),
        _ => String::new(),
    }
}

pub fn char_mode(mode: &str) -> String {
    match mode {
        "bind" => gettext("The other program connects to the virtual machine"),
        "connect" => {
            gettext("The virtual machine connects to the other program, which has to run first")
        }
        _ => String::new(),
    }
}

pub fn serial_model(model: &Option<SerialModel>) -> String {
    match model {
        Some(SerialModel::Isa) => gettext("The normal port of a PC. Every guest knows it."),
        Some(SerialModel::Pci) => gettext("An extra card, for more than four ports"),
        Some(SerialModel::Usb) => gettext("Like a USB adapter"),
        Some(SerialModel::Debug) => gettext(
            "Only the messages of the BIOS or UEFI firmware, for finding problems. It stays empty if the firmware of your distribution is built without them, which is common for UEFI.",
        ),
        _ => String::new(),
    }
}

pub fn debug_iobase(iobase: &str) -> String {
    match iobase {
        FIRMWARE_IOBASE => gettext("Where BIOS and UEFI firmware writes its messages"),
        DEFAULT_DEBUG_IOBASE => {
            gettext("For programs in the guest that write there. The firmware does not.")
        }
        _ => String::new(),
    }
}

pub fn tpm_version(version: &Option<TpmVersion>) -> String {
    match version {
        Some(TpmVersion::V2) => gettext("Windows 11 needs this one"),
        Some(TpmVersion::V1) => gettext("Only for old systems"),
        Some(_) => String::new(),
        None => default(),
    }
}

pub fn tpm_storage(kind: &str) -> String {
    match kind {
        "dir" => gettext(
            "Use it only for this TPM. libvirt deletes the folder and everything in it together with the virtual machine.",
        ),
        "file" => gettext(
            "The program “swtpm” has to be able to write it, so create the file first and give that user access",
        ),
        _ => gettext("Under /var/lib/libvirt/swtpm for the system's virtual machines"),
    }
}

pub fn pcr_bank(bank: &str) -> String {
    match bank {
        "sha1" => gettext("Only for old software"),
        "sha256" => gettext("What most systems need"),
        "sha384" => gettext("For systems with stricter rules"),
        _ => gettext("Few systems use it. If all four are off, the TPM keeps what it has."),
    }
}

pub fn tpm_profile(profile: &Option<String>) -> String {
    match profile.as_deref() {
        None => gettext("The host decides. A profile only counts for a new TPM."),
        Some("default-v1") => gettext("All that the TPM can do. Needs libtpms 0.10."),
        Some("null") => gettext("Only what libtpms 0.9 can do, so the TPM also works there"),
        Some("custom") => gettext("Like “Everything”, but can leave out algorithms"),
        Some(_) => gettext("A profile from this computer or its distribution"),
    }
}

pub fn tpm_disabled(value: &Option<String>) -> String {
    match value.as_deref() {
        None => gettext("The TPM may not start on hosts with strict rules (FIPS)"),
        Some("check") => gettext("Without those that this host has turned off"),
        Some("fips-host") => {
            gettext("Without all that a host with strict rules (FIPS) can turn off")
        }
        Some(_) => String::new(),
    }
}

pub fn tpm_model(model: &Option<TpmModel>) -> String {
    match model {
        Some(TpmModel::Crb) => gettext("The newer interface. Only for version 2.0."),
        Some(TpmModel::Tis) => gettext("The older interface. Works with every version."),
        Some(_) => String::new(),
        None => default(),
    }
}

pub fn rng(backend: &Option<RngBackend>) -> String {
    match backend {
        Some(RngBackend::Random(path)) if path == "/dev/random" => {
            gettext("Random numbers of the host. Old hosts can make the guest wait for them.")
        }
        Some(RngBackend::Random(_)) => gettext("Random numbers of the host, without waiting"),
        Some(RngBackend::Builtin) => gettext("QEMU makes the random numbers by itself"),
        Some(RngBackend::Egd { .. }) => gettext("Gets random numbers over the network"),
        _ => String::new(),
    }
}

pub fn folder_driver(driver: &Option<FilesystemDriver>) -> String {
    match driver {
        Some(FilesystemDriver::Virtiofs) => {
            gettext("Fast. Shares the memory of the virtual machine with the host.")
        }
        Some(FilesystemDriver::Path) => gettext("Slower, but does not need shared memory"),
        _ => String::new(),
    }
}

pub fn access(mode: &Option<AccessMode>) -> String {
    match mode {
        Some(AccessMode::Mapped) => gettext(
            "Owners and permissions that the guest sets are only stored next to the files, and do not apply on the host",
        ),
        Some(AccessMode::Passthrough) => gettext(
            "Owners and permissions that the guest sets also apply on the host. QEMU has to run as root for that.",
        ),
        Some(AccessMode::Squash) => {
            gettext("Like “passthrough”, but ignores owners that cannot be set on the host")
        }
        Some(AccessMode::Other(_)) => String::new(),
        None => default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every known option has its own text.
    fn check<T: Clone>(known: &[T], help: impl Fn(&Option<T>) -> String) {
        let texts: Vec<_> = known
            .iter()
            .map(|option| help(&Some(option.clone())))
            .collect();
        for (index, text) in texts.iter().enumerate() {
            assert!(!text.is_empty(), "option {index} has none");
            assert!(!texts[..index].contains(text), "twice: {text}");
        }
    }

    #[test]
    fn every_option_is_explained() {
        check(&DiskBus::KNOWN[..6], bus);
        check(&CacheMode::KNOWN[1..], cache);
        check(IoMode::KNOWN, io_mode);
        for is_on_ssd in [false, true] {
            check(DiscardMode::KNOWN, |mode| discard(mode, is_on_ssd));
        }
        check(&NicModel::KNOWN[..6], nic);
        check(VideoModel::KNOWN, video);
        check(SoundModel::KNOWN, sound_model);
        check(SoundCodec::KNOWN, sound_codec);
        check(AudioKind::KNOWN, audio);
        check(WatchdogModel::KNOWN, watchdog_model);
        check(WatchdogAction::KNOWN, watchdog_action);
        check(BalloonModel::KNOWN, balloon);
        check(InputKind::KNOWN, input);
        check(&InputBus::KNOWN[..3], input_bus);
        check(CharKind::KNOWN, char_kind);
        check(SerialModel::KNOWN, serial_model);
        check(FilesystemDriver::KNOWN, folder_driver);
        check(AccessMode::KNOWN, access);
    }

    #[test]
    fn the_ssd_is_part_of_the_help() {
        let is_named = |mode, is_on_ssd| discard(&mode, is_on_ssd).contains("SSD");
        assert!(is_named(None, true) && is_named(Some(DiscardMode::Unmap), true));
        assert!(!is_named(None, false));
    }
}
