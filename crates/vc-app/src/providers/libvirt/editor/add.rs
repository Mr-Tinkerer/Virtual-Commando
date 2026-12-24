// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The picker behind "Add Device…". It adds a device with settings that make
//! sense, and shows its page, where everything about it can change.

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_xml::{
    Audio, AudioKind, Channel, CharDevice, CharKind, DeviceRef, DiscardMode, DiskDevice,
    DiskSource, DomainDef, Element, Filesystem, FilesystemDriver, Graphics, HostDevice, Input,
    InputBus, InputKind, Rng, RngBackend, SerialModel, Sound, SoundModel, Tpm, TpmBackend,
    TpmModel, TpmVersion, UsbDevice, Video, VideoModel, Watchdog, WatchdogAction, WatchdogModel,
    random_serial,
};

use super::{VcHardwareEditor, network, storage};
use crate::errors;
use crate::logging::steps::{self, N_, Step};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    HardDisk,
    CdDrive,
    NetworkCard,
    Display,
    GraphicsCard,
    SoundCard,
    SoundOutput,
    UsbDevice,
    SharedFolder,
    Tpm,
    RandomNumbers,
    InputDevice,
    SerialPort,
    TextConsole,
    UsbRedirection,
    Watchdog,
    GuestAgent,
    SpiceAgent,
}

struct Entry {
    kind: Kind,
    icon: &'static str,
    title: String,
    text: String,
    /// Why it cannot be added now.
    problem: Option<String>,
}

fn groups(editor: &VcHardwareEditor, domain: &DomainDef) -> Vec<(String, Vec<Entry>)> {
    let entry = |kind, icon, title, text| Entry {
        kind,
        icon,
        title,
        text,
        problem: None,
    };
    let once = |mut entry: Entry, exists: bool| {
        if exists {
            entry.problem = Some(gettext("It already has one"));
        }
        entry
    };
    let options = editor.options();
    let mut usb = entry(
        Kind::UsbDevice,
        "media-removable-symbolic",
        gettext("USB Device"),
        gettext("Hands a device that is plugged into the host to the guest"),
    );
    if options.usb_devices.is_empty() {
        usb.problem = Some(gettext("No USB devices are plugged into the host"));
    }
    let mut redirection = entry(
        Kind::UsbRedirection,
        "media-removable-symbolic",
        gettext("USB Redirection"),
        gettext("Brings a USB device from another computer to the guest"),
    );
    if !domain.graphics_types().contains(&"spice") {
        redirection.problem = Some(gettext("It needs a SPICE display"));
    }
    if !domain.has_usb() {
        for entry in [&mut usb, &mut redirection] {
            entry.problem = Some(gettext("It needs a USB controller"));
        }
    }
    let mut tpm = entry(
        Kind::Tpm,
        "security-high-symbolic",
        "TPM".into(),
        gettext("Keeps keys safe. Windows 11 needs one."),
    );
    let can_have_tpm = options
        .capabilities
        .as_ref()
        .is_none_or(|host| !host.tpm_models().is_empty());
    if !can_have_tpm {
        tpm.problem = Some(gettext("The host needs the package “swtpm” for this"));
    }
    let mut graphics_card = entry(
        Kind::GraphicsCard,
        "video-display-symbolic",
        gettext("Graphics Card"),
        gettext("What the guest draws its screen with. Every card can have its own screens."),
    );
    let is_off = |video: Video<&Element>| video.model() == Some(VideoModel::None);
    if domain.videos().any(is_off) {
        graphics_card.problem = Some(gettext(
            "Choose another model than “None” for the first one",
        ));
    }
    let has = |tag: &str| domain.devices().any(|device| device.name() == tag);
    vec![
        (
            gettext("Storage"),
            vec![
                entry(
                    Kind::HardDisk,
                    "drive-harddisk-symbolic",
                    gettext("Hard Disk"),
                    gettext("A new or an existing disk image"),
                ),
                entry(
                    Kind::CdDrive,
                    "drive-optical-symbolic",
                    gettext("CD/DVD Drive"),
                    gettext("For ISO files"),
                ),
                entry(
                    Kind::SharedFolder,
                    "folder-publicshare-symbolic",
                    gettext("Shared Folder"),
                    gettext("A folder of the host that the guest can use"),
                ),
            ],
        ),
        (
            gettext("Network"),
            vec![entry(
                Kind::NetworkCard,
                "network-wired-symbolic",
                gettext("Network Card"),
                gettext("Connects it to a network"),
            )],
        ),
        (
            gettext("Display"),
            vec![
                once(
                    entry(
                        Kind::Display,
                        "video-display-symbolic",
                        gettext("Display"),
                        gettext("Shows the screen in the console"),
                    ),
                    has("graphics"),
                ),
                graphics_card,
            ],
        ),
        (
            gettext("Sound"),
            vec![
                entry(
                    Kind::SoundCard,
                    "audio-speakers-symbolic",
                    gettext("Sound Card"),
                    gettext("What the guest plays its sound with"),
                ),
                entry(
                    Kind::SoundOutput,
                    "audio-speakers-symbolic",
                    gettext("Sound Output"),
                    gettext("Another way for the host to play sound, for example to a file"),
                ),
            ],
        ),
        (
            gettext("Input and USB"),
            vec![
                entry(
                    Kind::InputDevice,
                    "input-tablet-symbolic",
                    gettext("Input Device"),
                    gettext("A tablet, a mouse, a keyboard, or one of the host"),
                ),
                usb,
                redirection,
            ],
        ),
        (
            gettext("Serial Ports and Consoles"),
            vec![
                entry(
                    Kind::SerialPort,
                    "utilities-terminal-symbolic",
                    gettext("Serial Port"),
                    gettext("For text in both directions, already while the guest starts"),
                ),
                entry(
                    Kind::TextConsole,
                    "utilities-terminal-symbolic",
                    gettext("Text Console"),
                    gettext("Like a serial port, but faster. Needs a VirtIO driver."),
                ),
            ],
        ),
        (
            gettext("System"),
            vec![
                once(tpm, has("tpm")),
                entry(
                    Kind::RandomNumbers,
                    "view-refresh-symbolic",
                    gettext("Random Numbers"),
                    gettext("Good random numbers from the host, for faster starts"),
                ),
                once(
                    entry(
                        Kind::Watchdog,
                        "alarm-symbolic",
                        gettext("Watchdog"),
                        gettext("Restarts the guest when it hangs"),
                    ),
                    // The one of the chipset does not count.
                    domain
                        .watchdogs()
                        .any(|watchdog| watchdog.model() != Some(WatchdogModel::Itco)),
                ),
            ],
        ),
        (
            gettext("Guest Agents"),
            vec![
                once(
                    entry(
                        Kind::GuestAgent,
                        "utilities-terminal-symbolic",
                        gettext("Guest Agent"),
                        gettext("For IP addresses and clean shutdowns"),
                    ),
                    domain.has_guest_agent(),
                ),
                once(
                    entry(
                        Kind::SpiceAgent,
                        "utilities-terminal-symbolic",
                        gettext("SPICE Agent"),
                        gettext("For the clipboard and the size of the screen"),
                    ),
                    domain.has_spice_agent(),
                ),
            ],
        ),
    ]
}

pub fn open(editor: &VcHardwareEditor) {
    let Some(domain) = editor.read(|edit| edit.definition.clone()) else {
        return;
    };
    let page = adw::PreferencesPage::new();
    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder()
        .title(gettext("Add Device"))
        .content_width(480)
        .content_height(640)
        .child(&view)
        .build();
    let list = adw::PreferencesGroup::new();
    for (title, entries) in groups(editor, &domain) {
        let category = adw::ExpanderRow::builder()
            .title(title)
            .use_markup(false)
            .expanded(true)
            .build();
        for entry in entries {
            let can_add = entry.problem.is_none();
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(entry.title)
                .sensitive(can_add)
                .subtitle(entry.problem.unwrap_or(entry.text))
                .activatable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name(entry.icon));
            if can_add {
                row.add_suffix(&gtk::Image::from_icon_name("list-add-symbolic"));
            }
            let kind = entry.kind;
            row.connect_activated(glib::clone!(
                #[weak]
                editor,
                #[weak]
                dialog,
                move |_| {
                    dialog.close();
                    let step = Step::new("vm.add-device", N_("Add a device"));
                    let step = step.vm(editor.vm()).target(format!("{kind:?}"));
                    step.run(|| steps::spawn(async move { add(&editor, kind).await }));
                }
            ));
            category.add_row(&row);
        }
        list.add(&category);
    }
    page.add(&list);
    dialog.present(Some(editor));
}

pub async fn add(editor: &VcHardwareEditor, kind: Kind) {
    let mut volume = None;
    if kind == Kind::HardDisk {
        match storage::new_disk(editor).await {
            Ok(new) => volume = new,
            Err(error) => {
                errors::show(editor, &error);
                return;
            }
        }
    }
    let is_on_ssd = match &volume {
        Some(new) => {
            let source = DiskSource::File(new.path.clone());
            editor.is_on_ssd(&source).await
        }
        None => false,
    };
    let device = new_device(editor, kind);
    let mut place = None;
    editor.change(|edit| {
        let domain = &mut edit.definition;
        place = Some(match (kind, device) {
            (Kind::HardDisk | Kind::CdDrive, device) => {
                let mut disk = virtual_commando_xml::Disk(device);
                if kind == Kind::HardDisk {
                    // The guest can tell its disks apart by it.
                    disk.set_serial(Some(&random_serial()));
                }
                if let Some(volume) = &volume {
                    disk.set_source(Some(&DiskSource::File(volume.path.clone())));
                    if is_on_ssd {
                        disk.set_discard(Some(DiscardMode::Unmap));
                    }
                }
                domain.add_disk(disk)
            }
            (_, device) => domain.add_device(device),
        });
        if kind == Kind::SharedFolder {
            share_memory(domain, place.as_ref());
        }
        if let Some(volume) = volume {
            edit.create_volume(volume);
        }
    });
    if let Some(place) = place {
        editor.added(place);
    }
}

/// virtiofs only works with it.
fn share_memory(domain: &mut DomainDef, folder: Option<&DeviceRef>) {
    let folder = folder.and_then(|place| domain.device(place));
    if folder.is_some_and(|folder| Filesystem(folder).driver() == FilesystemDriver::Virtiofs) {
        domain.set_shared_memory(true);
    }
}

fn new_device(editor: &VcHardwareEditor, kind: Kind) -> Element {
    let options = editor.options();
    let host = options.capabilities.as_ref();
    match kind {
        Kind::HardDisk => storage::new_device(editor, DiskDevice::Disk).0,
        Kind::CdDrive => storage::new_device(editor, DiskDevice::CdRom).0,
        Kind::NetworkCard => network::new_device(editor),
        Kind::Display => Graphics::spice().0,
        Kind::GraphicsCard => {
            let has_virtio =
                host.is_none_or(|host| host.video_models().contains(&VideoModel::Virtio));
            Video::new(if has_virtio {
                VideoModel::Virtio
            } else {
                VideoModel::Vga
            })
            .0
        }
        Kind::SoundCard => Sound::new(&SoundModel::Ich9).0,
        // Playing on the host only works after more settings.
        Kind::SoundOutput => {
            let id = editor.read(|edit| edit.definition.free_audio_id());
            Audio::new(id.unwrap_or(1), &AudioKind::None).0
        }
        Kind::UsbDevice => {
            let first = options.usb_devices.first();
            HostDevice::new_usb(&first.map_or(
                UsbDevice::Id {
                    vendor: 0,
                    product: 0,
                },
                |host| UsbDevice::Id {
                    vendor: host.vendor,
                    product: host.product,
                },
            ))
            .0
        }
        Kind::SharedFolder => {
            let drivers = host.map(|host| host.filesystem_drivers());
            let has_virtiofs = drivers.is_none_or(|drivers| {
                drivers.is_empty() || drivers.contains(&FilesystemDriver::Virtiofs)
            });
            let driver = if has_virtiofs {
                FilesystemDriver::Virtiofs
            } else {
                FilesystemDriver::Path
            };
            Filesystem::new(&driver, "/srv/share", "share").0
        }
        Kind::Tpm => {
            let has_crb = host.is_none_or(|host| host.tpm_models().contains(&TpmModel::Crb));
            let model = if has_crb {
                TpmModel::Crb
            } else {
                TpmModel::Tis
            };
            Tpm::new(model, &TpmBackend::Emulator(Some(TpmVersion::V2))).0
        }
        Kind::RandomNumbers => Rng::new(&RngBackend::Random("/dev/urandom".into())).0,
        Kind::InputDevice => {
            let has_usb = editor.read(|edit| edit.definition.has_usb()) != Some(false);
            let bus = if has_usb {
                InputBus::Usb
            } else {
                InputBus::Virtio
            };
            Input::new(&InputKind::Tablet, &bus).0
        }
        Kind::SerialPort => {
            let mut port = CharDevice::new("serial", &CharKind::Pty);
            // A PC has room for four normal ones.
            let count = editor.read(|edit| edit.definition.serials().count());
            if count.is_some_and(|count| count >= 4) {
                port.set_serial_model(&SerialModel::Pci);
            }
            port.0
        }
        Kind::TextConsole => {
            let console = CharDevice::new("console", &CharKind::Pty).0;
            console.with("target@type", "virtio")
        }
        Kind::UsbRedirection => {
            let device = Element::new("redirdev").with("@bus", "usb");
            device.with("@type", CharKind::Spice.as_str())
        }
        Kind::Watchdog => {
            let mut watchdog = Watchdog::new(&WatchdogModel::I6300Esb);
            // All have to do the same.
            let action = editor.read(|edit| {
                let mut others = edit.definition.watchdogs();
                others.find_map(|other| other.action())
            });
            watchdog.set_action(action.flatten().or(Some(WatchdogAction::Reset)));
            watchdog.0
        }
        Kind::GuestAgent => Channel::guest_agent().0,
        Kind::SpiceAgent => Channel::spice_agent().0,
    }
}
