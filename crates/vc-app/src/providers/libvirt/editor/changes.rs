// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the running VM only gets after it shuts down, in plain language.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;
use virtual_commando_libvirt::is_usual_channel;
use virtual_commando_xml::{
    Audio, Change, CharDevice, Controller, DeviceRef, Disk, DomainDef, Element, Filesystem,
    Graphics, GraphicsType, HostDevice, Input, Interface, Item, MemoryBalloon, PCR_BANKS, Rng,
    Sound, Tpm, TpmBackend, TpmStorage, Video, Watchdog, pending_changes,
};

use super::super::devices;
use super::{Page, VcHardwareEditor, character, other};
use crate::logging::private::is_plain;

/// How to take a line back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undo {
    /// Without paths, everything in the change.
    Values(Vec<(Change, Option<Vec<String>>)>),
    BootOrder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub label: String,
    pub old: String,
    pub new: String,
    /// The names in both that a report must not have, for the log.
    pub names: Vec<PrivateName>,
    pub undo: Undo,
}

/// What it is of, such as "file", and the name. `logging/private.rs` knows the
/// kinds.
pub type PrivateName = (&'static str, String);

impl Line {
    /// Whether the log only says that it changed. A description is a text for
    /// the user, like the notes. The others can have passwords for the guest.
    pub fn is_private(&self) -> bool {
        let is_private = |(change, paths): &(Change, Option<Vec<String>>)| {
            let Item::Setting(name) = &change.item else {
                return false;
            };
            let has = |starts: &[&str]| {
                let paths = paths.iter().flatten();
                let mut paths = paths.flat_map(|path| starts.iter().map(move |s| (path, s)));
                paths.any(|(path, start)| path.starts_with(start))
            };
            match name.as_str() {
                "description" | "qemu:commandline" => true,
                "os" => has(&["cmdline"]),
                "sysinfo" => has(&["oemStrings", "entry"]),
                _ => false,
            }
        };
        match &self.undo {
            Undo::Values(changes) => changes.iter().any(is_private),
            Undo::BootOrder => false,
        }
    }
}

/// The lines about one device, or one page of settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub title: String,
    /// `None` when it was removed.
    pub page: Option<Page>,
    pub lines: Vec<Line>,
}

const CPU: &[&str] = &["vcpu", "vcpus", "cpu", "cputune"];
const MEMORY: &[&str] = &[
    "memory",
    "currentMemory",
    "maxMemory",
    "memoryBacking",
    "memtune",
];
const BOOT: &[&str] = &["boot", "bootmenu"];
const FIRMWARE: &[&str] = &["@firmware", "firmware", "loader", "nvram"];

pub fn touches_boot_order(change: &Change, _: &DomainDef) -> bool {
    match &change.item {
        Item::Setting(name) => {
            name == "os" && change.values.iter().any(|value| value.is_under("boot"))
        }
        // A new or removed device says so itself.
        Item::Device {
            old: Some(_),
            new: Some(_),
        } => change.values.iter().any(|value| value.is_under("boot")),
        _ => false,
    }
}

/// Whether a page gets a dot because of `change`. The places of the devices
/// are those of the new definition.
pub fn is_on_page(change: &Change, page: &Page, definition: &DomainDef) -> bool {
    match (&change.item, page) {
        (_, Page::Boot) => {
            touches_boot_order(change, definition)
                || (change.item == Item::Setting("os".into())
                    && change.values.iter().any(|value| value.is_under("bootmenu")))
        }
        (Item::Setting(name), Page::Cpu) => CPU.contains(&name.as_str()),
        (Item::Setting(name), Page::Memory) => MEMORY.contains(&name.as_str()),
        (Item::Setting(name), Page::Overview) => {
            let has_page = CPU.contains(&name.as_str()) || MEMORY.contains(&name.as_str());
            let is_boot = name == "os" && change.only_touches(BOOT);
            !has_page && !is_boot
        }
        (Item::Metadata(_), Page::Overview) => true,
        (Item::Device { new: Some(new), .. }, Page::Device(device)) => {
            new == device && !change.only_touches(&["boot"])
        }
        _ => false,
    }
}

/// Where a device has names and paths that somebody chose, and what they are of.
/// Of a "file", the editor shows the name without the folder.
fn private_places(tag: &str) -> &'static [(&'static str, &'static str)] {
    match tag {
        "disk" => &[
            ("source@file", "file"),
            ("source@dev", "file"),
            ("source@pool", "pool"),
            ("source@volume", "file"),
            ("serial", "serial"),
        ],
        "controller" => &[("serial", "serial")],
        "interface" => &[("source@network", "net"), ("source@bridge", "bridge")],
        "audio" => &[
            ("@serverName", "host"),
            ("@runtimeDir", "path"),
            ("@path", "path"),
        ],
        "input" => &[("source@dev", "path"), ("source@evdev", "path")],
        "serial" | "parallel" | "console" | "redirdev" => &[
            ("source@path", "path"),
            ("source@host", "host"),
            ("log@file", "path"),
        ],
        "tpm" => &[
            ("backend/device@path", "path"),
            ("backend/source@path", "path"),
            ("backend/profile@source", "profile"),
        ],
        "rng" => &[("backend", "path"), ("backend/source@host", "host")],
        "filesystem" => &[("source@dir", "path"), ("target@dir", "share")],
        "channel" => &[("target@name", "channel")],
        _ => &[],
    }
}

/// The private names of a device, with their places.
fn private_names(device: &Element) -> Vec<(&'static str, PrivateName)> {
    let places = private_places(device.name()).iter();
    let mut names: Vec<_> = places
        .filter_map(|&(place, kind)| {
            let name = device.get(place).filter(|name| !name.is_empty())?;
            // These come with libvirt or a guest's tools.
            let is_known = match kind {
                "channel" => is_usual_channel(name),
                "profile" => !name.starts_with("local:"),
                "host" => name.parse::<std::net::IpAddr>().is_ok(),
                _ => false,
            };
            (!is_known).then(|| (place, (kind, name.to_owned())))
        })
        .collect();
    if device.name() == "graphics"
        && let Some(address) = Graphics(device).address()
        && address.parse::<std::net::IpAddr>().is_err()
    {
        names.push(("listen", ("host", address.into())));
    }
    names
}

/// Those that the text shows. It has files without their folder.
fn shown(names: impl IntoIterator<Item = PrivateName>, texts: [&str; 2]) -> Vec<PrivateName> {
    let mut result: Vec<PrivateName> = Vec::new();
    for (kind, name) in names {
        let short = match kind {
            "file" => name.rsplit('/').next().unwrap_or_default(),
            _ => &name,
        };
        let is_shown = texts.iter().any(|text| text.contains(short));
        if is_shown && !result.contains(&(kind, name.clone())) {
            result.push((kind, name));
        }
    }
    result
}

/// Nobody knows what the value of a setting without a rule is.
fn unknown(value: Option<&str>) -> Option<PrivateName> {
    let value = value.filter(|value| !is_plain(value))?;
    let kind = if value.starts_with('/') {
        "path"
    } else {
        "text"
    };
    Some((kind, value.into()))
}

/// Values that belong together, so that they get one line. When its text stays
/// the same, the line would not say what changed, so the values go on to the
/// next rules.
struct Rule {
    label: String,
    paths: &'static [&'static str],
    /// `None` if the label has to be enough.
    show: Option<fn(&Element) -> String>,
}

impl Rule {
    fn new(label: String, paths: &'static [&'static str], show: fn(&Element) -> String) -> Self {
        Self {
            label,
            paths,
            show: Some(show),
        }
    }

    fn only_label(label: String, paths: &'static [&'static str]) -> Self {
        Self {
            label,
            paths,
            show: None,
        }
    }
}

/// `changes` are those from `running` to `wanted`.
pub fn groups(running: &DomainDef, wanted: &DomainDef, changes: &[Change]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut add = |title: String, page: Option<Page>, lines: Vec<Line>| {
        if lines.is_empty() {
            return;
        }
        // Every removed device has its own title and no page.
        match groups
            .iter_mut()
            .find(|group| page.is_some() && group.page == page)
        {
            Some(group) => group.lines.extend(lines),
            None => groups.push(Group { title, page, lines }),
        }
    };

    // The settings that have a line together.
    let mut summed: Vec<&str> = Vec::new();
    for (names, title, page, label, show) in [
        (
            &["vcpu", "vcpus"][..],
            gettext("Processor"),
            Page::Cpu,
            gettext("vCPUs"),
            vcpus as fn(&DomainDef) -> String,
        ),
        (
            &["memory", "currentMemory", "maxMemory"],
            gettext("Memory"),
            Page::Memory,
            gettext("Size"),
            |domain| devices::memory(domain).map_or_else(String::new, |memory| memory.summary),
        ),
    ] {
        let parts: Vec<_> = changes
            .iter()
            .filter(|change| matches!(&change.item, Item::Setting(name) if names.contains(&name.as_str())))
            .cloned()
            .collect();
        let (old, new) = (show(running), show(wanted));
        // Something else changed about them, such as `cpuset`.
        if !parts.is_empty() && old != new {
            summed.extend(names);
            let mut undo: Vec<_> = parts.into_iter().map(|change| (change, None)).collect();
            if page == Page::Cpu {
                // The topology has to fit the count.
                undo.extend(changes.iter().filter_map(|change| {
                    let has = change.item == Item::Setting("cpu".into())
                        && change.values.iter().any(|value| value.is_under("topology"));
                    has.then(|| (change.clone(), Some(vec!["topology".into()])))
                }));
            }
            if page == Page::Memory {
                // libvirt only looks at the cell.
                undo.extend(changes.iter().filter_map(|change| {
                    let paths = only_cell_memory(running, wanted, change);
                    (!paths.is_empty()).then(|| (change.clone(), Some(paths)))
                }));
            }
            let line = Line {
                label,
                old,
                new,
                names: Vec::new(),
                undo: Undo::Values(undo),
            };
            add(title, Some(page), vec![line]);
        }
    }

    let came_along = changes_with_displays(running, wanted, changes);
    for change in changes {
        let is_with_display = |(_, parts): &(DeviceRef, Vec<Part>)| {
            let mut parts = parts.iter();
            parts.any(|(other, paths)| other.item == change.item && paths.is_none())
        };
        if came_along.iter().any(is_with_display) {
            continue;
        }
        match &change.item {
            Item::Setting(name) => match name.as_str() {
                name if summed.contains(&name) => {}
                "os" => os_lines(running, wanted, change, &mut add),
                "features" => {
                    // It comes and goes with Secure Boot.
                    let rules = [Rule::new(
                        gettext("Protected memory (SMM)"),
                        &["smm"],
                        |features| on_off(features.get("smm@state")),
                    )];
                    let lines = lines(
                        change,
                        &rules,
                        running.element().find(name),
                        wanted.element().find(name),
                        name,
                    );
                    add(gettext("Overview"), Some(Page::Overview), lines);
                }
                name => {
                    let page = [Page::Cpu, Page::Memory]
                        .into_iter()
                        .find(|page| is_on_page(change, page, wanted))
                        .unwrap_or(Page::Overview);
                    let title = match page {
                        Page::Cpu => gettext("Processor"),
                        Page::Memory => gettext("Memory"),
                        _ => gettext("Overview"),
                    };
                    let mut lines = lines(
                        change,
                        &setting_rules(name),
                        running.element().find(name),
                        wanted.element().find(name),
                        name,
                    );
                    // Its line is the one with the size.
                    if summed.contains(&"memory") {
                        let cell = only_cell_memory(running, wanted, change);
                        lines
                            .retain(|line| !cell.iter().any(|path| line.is_only_about(name, path)));
                    }
                    // Its line is the one with the vCPUs.
                    let has_count = summed.contains(&"vcpu");
                    if name == "cpu" && has_count {
                        lines.retain(|line| !line.is_only_about(name, "topology"));
                        // Cells that lost vCPUs get them back with the count.
                        if wanted.has_numa_cells_of(running) {
                            lines.retain(|line| {
                                !line.is_only_about(name, "numa/cell")
                                    || !line.label.ends_with("@cpus")
                            });
                        }
                    }
                    add(title, Some(page), lines);
                }
            },
            Item::Metadata(namespace) => {
                let line = Line {
                    label: namespace.clone(),
                    old: String::new(),
                    new: String::new(),
                    names: Vec::new(),
                    undo: Undo::Values(vec![(change.clone(), None)]),
                };
                add(gettext("Overview"), Some(Page::Overview), vec![line]);
            }
            Item::Device { old, new } => {
                let display = old.as_ref().or(new.as_ref()).cloned();
                let old = old.as_ref().and_then(|old| running.device(old));
                let new_device = new.as_ref().and_then(|new| wanted.device(new));
                let Some(device) = new_device.or(old) else {
                    continue;
                };
                // The line of the main controller stands for its parts.
                if Controller(device).is_companion() {
                    continue;
                }
                let description = devices::describe(device);
                let (title, summary) = description.map_or_else(
                    || (device.name().to_owned(), String::new()),
                    |description| (description.title, description.summary),
                );
                let page = new.clone().map(Page::Device);
                let names = private_names(device).into_iter().map(|(_, name)| name);
                let names = shown(names, [&summary, ""]);
                let whole = |label, old, new| Line {
                    label,
                    old,
                    new,
                    names: names.clone(),
                    undo: Undo::Values(vec![(change.clone(), None)]),
                };
                let mut lines = match (old, new_device) {
                    // Nothing of the old one stays with another type.
                    (Some(old), Some(new)) if is_other_display(old, new) => {
                        let name = |device| {
                            let kind = Graphics(device).kind();
                            kind.map_or_else(String::new, |kind| devices::graphics_name(&kind))
                        };
                        let names = Vec::new();
                        let line = whole(gettext("Console type"), name(old), name(new));
                        vec![Line { names, ..line }]
                    }
                    (Some(_), Some(_)) => {
                        let rules = device_rules(device);
                        lines(change, &rules, old, new_device, "")
                    }
                    (None, _) => vec![whole(gettext("Added"), String::new(), summary)],
                    (_, None) => vec![whole(gettext("Removed"), summary, String::new())],
                };
                let with_this = came_along
                    .iter()
                    .find(|(place, _)| Some(place) == display.as_ref());
                if let Some((_, parts)) = with_this {
                    for line in &mut lines {
                        if let Undo::Values(undo) = &mut line.undo {
                            undo.extend(parts.iter().cloned());
                        }
                    }
                }
                lines.retain(|line| {
                    let Undo::Values(undo) = &line.undo else {
                        return true;
                    };
                    let mut all = came_along.iter().flat_map(|(_, parts)| parts);
                    !all.any(|part| undo.as_slice() == std::slice::from_ref(part))
                });
                if Controller(device).is_usb() {
                    let parts = usb_parts(running, wanted, changes, Controller(device).index());
                    for line in &mut lines {
                        if let Undo::Values(undo) = &mut line.undo {
                            undo.extend(parts.iter().map(|part| (part.clone(), None)));
                        }
                    }
                }
                add(title, page, lines);
            }
        }
    }

    if changes
        .iter()
        .any(|change| touches_boot_order(change, wanted))
    {
        let (old, new) = (boot_order(running), boot_order(wanted));
        let devices = [running, wanted].into_iter().flat_map(|domain| {
            let order = domain.boot_order();
            let devices = order.iter().filter_map(|device| domain.device(device));
            devices.flat_map(private_names).collect::<Vec<_>>()
        });
        let line = Line {
            label: gettext("Order"),
            names: shown(devices.map(|(_, name)| name), [&old, &new]),
            old,
            new,
            undo: Undo::BootOrder,
        };
        // Adding a disk in front of the others changes their numbers, but
        // what the user sees may be the same.
        if line.old != line.new {
            add(gettext("Boot Order"), Some(Page::Boot), vec![line]);
        }
    }
    groups
}

/// The values in `change` about the memory of the only NUMA cell, which
/// `set_memory` changes together with the size.
fn only_cell_memory(running: &DomainDef, wanted: &DomainDef, change: &Change) -> Vec<String> {
    let has_one = |domain: &DomainDef| domain.numa_cells().count() == 1;
    if change.item != Item::Setting("cpu".into()) || !has_one(running) || !has_one(wanted) {
        return Vec::new();
    }
    let values = change.values.iter();
    let values = values.filter(|value| {
        value.is_under("numa/cell")
            && (value.path.ends_with("]@memory") || value.path.ends_with("]@unit"))
    });
    values.map(|value| value.path.clone()).collect()
}

type Part = (Change, Option<Vec<String>>);

fn is_other_display(old: &Element, new: &Element) -> bool {
    old.name() == "graphics" && old.attribute("type") != new.attribute("type")
}

/// What had to change together with a display, because a VM does not start
/// without the right one. Each display has its place in `running`, or in
/// `wanted` if it is new. This also has what a running VM can get right away,
/// so that all of it goes back together.
fn changes_with_displays(
    running: &DomainDef,
    wanted: &DomainDef,
    changes: &[Change],
) -> Vec<(DeviceRef, Vec<Part>)> {
    let sides = |change: &Change| {
        let Item::Device { old, new } = &change.item else {
            return None;
        };
        let old = old.as_ref().and_then(|old| running.device(old));
        let new = new.as_ref().and_then(|new| wanted.device(new));
        Some((old, new))
    };
    let kind = |device: Option<&Element>| {
        let kind = device.and_then(|device| device.attribute("type"));
        kind.unwrap_or_default().to_owned()
    };
    let has_gl = |device: Option<&Element>| {
        device.map(Graphics).is_some_and(|graphics| {
            graphics.gl() == Some(true) || graphics.kind() == Some(GraphicsType::EglHeadless)
        })
    };
    let displays: Vec<_> = changes
        .iter()
        .filter(|change| change.device_tag() == Some("graphics"))
        .filter_map(|change| {
            let (old, new) = sides(change)?;
            let Item::Device { old: from, new: to } = &change.item else {
                return None;
            };
            let place = from.clone().or_else(|| to.clone())?;
            (kind(old) != kind(new)).then(|| {
                let gl = has_gl(old) != has_gl(new);
                (place, kind(old), kind(new), gl)
            })
        })
        .collect();
    if displays.is_empty() {
        return Vec::new();
    }
    // The kind of display that a device needs.
    let needs = |device: Option<&Element>| {
        let device = device?;
        match (device.name(), device.attribute("type")?) {
            ("audio", kind @ ("spice" | "dbus")) => Some(kind.to_owned()),
            ("channel" | "redirdev" | "smartcard", "spicevmc" | "spiceport") => {
                Some("spice".to_owned())
            }
            _ => None,
        }
    };
    let has = |domain: &DomainDef, kind: &str| domain.graphics_types().contains(&kind);
    let mut result: Vec<(DeviceRef, Vec<Part>)> = Vec::new();
    for change in pending_changes(running, wanted) {
        let Some((old, new)) = sides(&change) else {
            continue;
        };
        let device = new.or(old).map(Element::name);
        let accel = "model/acceleration";
        let is_accel = device == Some("video")
            && running.has_gl() != wanted.has_gl()
            && change.values.iter().any(|value| value.is_under(accel))
            // The line of the model has it already.
            && !change.values.iter().any(|value| value.path == "model@type");
        // Another choice for the sound is the user's own.
        let is_own = device == Some("audio")
            && !matches!(
                new.and_then(|new| new.attribute("type")),
                None | Some("spice" | "dbus" | "none")
            );
        let lost = needs(old).filter(|kind| !is_own && !has(wanted, kind));
        let gained = needs(new).filter(|kind| !has(running, kind));
        let causes = displays.iter().filter(|(_, from, to, gl)| {
            (is_accel && *gl) || lost.as_ref() == Some(from) || gained.as_ref() == Some(to)
        });
        let paths = is_accel.then(|| vec![format!("{accel}@accel3d")]);
        for (place, ..) in causes {
            let part = (change.clone(), paths.clone());
            match result.iter_mut().find(|(other, _)| other == place) {
                Some((_, parts)) => parts.push(part),
                None => result.push((place.clone(), vec![part])),
            }
        }
    }
    // A new device goes to the end and a removed one moves those behind it.
    for (_, parts) in &mut result {
        parts.sort_by_key(|(change, _)| match &change.item {
            Item::Device { old: None, new } => {
                (2, std::cmp::Reverse(new.as_ref().map(|new| new.index)))
            }
            Item::Device { new: None, .. } => (1, std::cmp::Reverse(None)),
            _ => (0, std::cmp::Reverse(None)),
        });
    }
    result
}

/// The changes to the parts of a USB 2 controller.
fn usb_parts(
    running: &DomainDef,
    wanted: &DomainDef,
    changes: &[Change],
    index: Option<u32>,
) -> Vec<Change> {
    let is_part = |change: &&Change| {
        let Item::Device { old, new } = &change.item else {
            return false;
        };
        let old = old.as_ref().and_then(|old| running.device(old));
        let new = new.as_ref().and_then(|new| wanted.device(new));
        new.or(old)
            .map(Controller)
            .is_some_and(|controller| controller.is_companion() && controller.index() == index)
    };
    changes.iter().filter(is_part).cloned().collect()
}

impl Line {
    fn is_only_about(&self, name: &str, path: &str) -> bool {
        match &self.undo {
            Undo::Values(parts) => parts.iter().all(|(change, paths)| {
                change.item == Item::Setting(name.into())
                    && paths
                        .as_ref()
                        .is_some_and(|paths| paths.iter().all(|other| other.starts_with(path)))
            }),
            Undo::BootOrder => false,
        }
    }
}

fn vcpus(domain: &DomainDef) -> String {
    let (count, max) = (domain.vcpus(), domain.max_vcpus());
    if max > count {
        gettext("{n}, up to {max}")
            .replace("{n}", &count.to_string())
            .replace("{max}", &max.to_string())
    } else {
        count.to_string()
    }
}

fn boot_order(domain: &DomainDef) -> String {
    let order = domain.boot_order();
    let names: Vec<_> = order
        .iter()
        .filter_map(|device| domain.device(device).and_then(devices::describe))
        .map(|device| {
            let name = device.summary.split(" · ").next().unwrap_or_default();
            format!("{} ({name})", device.title)
        })
        .collect();
    names.join(", ")
}

fn os_lines(
    running: &DomainDef,
    wanted: &DomainDef,
    change: &Change,
    add: &mut impl FnMut(String, Option<Page>, Vec<Line>),
) {
    let boot_menu = Rule::new(gettext("Boot menu"), &["bootmenu"], |os| {
        on_off(os.get("bootmenu@enable"))
    });
    let machine = Rule::new(gettext("Machine type"), &["type@machine"], |os| {
        text(os, "type@machine")
    });
    let ignored = Rule::only_label(String::new(), &["boot"]);
    let (old, new) = (running.element().find("os"), wanted.element().find("os"));
    let mut settings = Vec::new();
    let is_firmware = |value: &&virtual_commando_xml::ValueChange| {
        FIRMWARE.iter().any(|path| value.is_under(path))
    };
    let mut has_firmware_line = false;
    if change.values.iter().any(|value| is_firmware(&value)) {
        let name = |domain: &DomainDef| {
            domain
                .firmware()
                .map_or_else(String::new, devices::firmware_name)
        };
        let nvram = |domain: &DomainDef| domain.nvram().unwrap_or_default().to_owned();
        let same = running.firmware() == wanted.firmware();
        // Otherwise it is about something else, such as the template.
        has_firmware_line = !same || nvram(running) != nvram(wanted);
        let line = Line {
            label: if same {
                gettext("UEFI settings file")
            } else {
                gettext("Firmware")
            },
            old: if same { nvram(running) } else { name(running) },
            new: if same { nvram(wanted) } else { name(wanted) },
            names: if same {
                let files = [nvram(running), nvram(wanted)].into_iter();
                let files = files.filter(|file| !file.is_empty());
                files.map(|file| ("path", file)).collect()
            } else {
                Vec::new()
            },
            undo: Undo::Values(vec![(
                change.clone(),
                Some(FIRMWARE.iter().map(|&path| path.into()).collect()),
            )]),
        };
        settings.extend(has_firmware_line.then_some(line));
    }
    let rest = Change {
        item: change.item.clone(),
        values: change
            .values
            .iter()
            .filter(|value| !has_firmware_line || !is_firmware(value))
            .cloned()
            .collect(),
    };
    let (boot, others): (Vec<_>, Vec<_>) =
        lines(&rest, &[boot_menu, machine, ignored], old, new, "os")
            .into_iter()
            .filter(|line| !line.label.is_empty())
            .partition(|line| line.is_only_about("os", "bootmenu"));
    settings.extend(others);
    add(gettext("Overview"), Some(Page::Overview), settings);
    add(gettext("Boot Order"), Some(Page::Boot), boot);
}

/// One line for each rule that matches, and one for each other value.
fn lines(
    change: &Change,
    rules: &[Rule],
    old: Option<&Element>,
    new: Option<&Element>,
    prefix: &str,
) -> Vec<Line> {
    let empty = Element::new("empty");
    let (old, new) = (old.unwrap_or(&empty), new.unwrap_or(&empty));
    let mut left: Vec<_> = change.values.iter().collect();
    let mut result = Vec::new();
    for rule in rules {
        let (old_text, new_text) = rule
            .show
            .map_or_else(Default::default, |show| (show(old), show(new)));
        if rule.show.is_some() && old_text == new_text {
            continue;
        }
        let before = left.len();
        left.retain(|value| !rule.paths.iter().any(|path| value.is_under(path)));
        if left.len() < before {
            let paths = rule.paths.iter().map(|&path| path.into()).collect();
            let is_title = change.item == Item::Setting("title".into());
            let names: Vec<_> = if is_title {
                let titles = [&old_text, &new_text].into_iter();
                let titles = titles.filter(|title| !title.is_empty());
                titles.map(|title| ("vm", title.clone())).collect()
            } else {
                let names = [old, new].into_iter().flat_map(private_names);
                let names = names.filter(|(place, _)| {
                    let is_in = |path: &&str| {
                        let rest = place.strip_prefix(*path);
                        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '@']))
                    };
                    rule.paths.iter().any(is_in)
                });
                shown(names.map(|(_, name)| name), [&old_text, &new_text])
            };
            result.push(Line {
                label: rule.label.clone(),
                old: old_text,
                new: new_text,
                names,
                undo: Undo::Values(vec![(change.clone(), Some(paths))]),
            });
        }
    }
    let text = |value: &Option<String>| match value.as_deref() {
        // Such as <readonly/>.
        Some("") => gettext("On"),
        Some(text) => text.to_owned(),
        None => String::new(),
    };
    result.extend(left.into_iter().map(|value| {
        Line {
            label: format!("{prefix} {}", value.path).trim().to_owned(),
            old: text(&value.old),
            new: text(&value.new),
            names: [&value.old, &value.new]
                .into_iter()
                .filter_map(|value| unknown(value.as_deref()))
                .collect(),
            undo: Undo::Values(vec![(change.clone(), Some(vec![value.path.clone()]))]),
        }
    }));
    result
}

fn on_off(value: Option<&str>) -> String {
    if matches!(value, Some("yes" | "on")) {
        gettext("On")
    } else {
        gettext("Off")
    }
}

fn kib(size: Option<u64>) -> String {
    size.map_or_else(String::new, |size| crate::format::bytes(size * 1024))
}

fn text(element: &Element, path: &str) -> String {
    element.get(path).unwrap_or_default().to_owned()
}

fn setting_rules(name: &str) -> Vec<Rule> {
    let rule = Rule::new;
    let whole: &[&str] = &[""];
    let own_text = |label| rule(label, whole, |element| element.text().trim().to_owned());
    match name {
        "title" => vec![own_text(gettext("Title"))],
        "description" => vec![own_text(gettext("Description"))],
        "uuid" => vec![own_text("UUID".into())],
        "cpu" => vec![
            rule(
                gettext("Model"),
                &[
                    "@mode",
                    "@match",
                    "@check",
                    "@migratable",
                    "model",
                    "vendor",
                    "feature",
                    "cache",
                ],
                |cpu| {
                    let model = cpu.get("model").or(cpu.get("@mode"));
                    model.unwrap_or_default().to_owned()
                },
            ),
            rule(gettext("Topology"), &["topology"], |cpu| {
                let count = |name: &str| {
                    cpu.get(&format!("topology@{name}"))
                        .unwrap_or("1")
                        .to_owned()
                };
                if cpu.find("topology").is_none() {
                    return String::new();
                }
                // Translators: the counts of each, such as "sockets: 1, cores: 4, threads: 2"
                gettext("sockets: {sockets}, cores: {cores}, threads: {threads}")
                    .replace("{sockets}", &count("sockets"))
                    .replace("{cores}", &count("cores"))
                    .replace("{threads}", &count("threads"))
            }),
        ],
        "memoryBacking" => vec![rule(
            gettext("Shared with the host"),
            &["source@type", "access@mode"],
            |backing| {
                let shared = backing.get("access@mode") == Some("shared");
                on_off(shared.then_some("on"))
            },
        )],
        _ => Vec::new(),
    }
}

fn device_rules(device: &Element) -> Vec<Rule> {
    let rule = Rule::new;
    let mut rules = match device.name() {
        "disk" => vec![
            rule(
                gettext("Image"),
                &["@type", "source", "backingStore"],
                |disk| {
                    let source = Disk(disk).source();
                    source.map_or_else(|| gettext("Empty"), |source| devices::source_name(&source))
                },
            ),
            // In another folder, but with the same name.
            rule(gettext("Image"), &["source@file"], |disk| {
                text(disk, "source@file")
            }),
            // They can have a password.
            Rule::only_label("source/cookies".into(), &["source/cookies"]),
            rule(
                gettext("Bus"),
                &["target@bus", "target@dev", "@model"],
                |disk| {
                    Disk(disk)
                        .bus()
                        .map_or_else(String::new, |bus| devices::bus_name(&bus))
                },
            ),
            rule(gettext("Cache"), &["driver@cache"], |disk| {
                text(disk, "driver@cache")
            }),
            rule(gettext("I/O mode"), &["driver@io"], |disk| {
                text(disk, "driver@io")
            }),
            rule(gettext("Discard"), &["driver@discard"], |disk| {
                text(disk, "driver@discard")
            }),
            rule(gettext("Format"), &["driver@type"], |disk| {
                text(disk, "driver@type")
            }),
            rule(gettext("Serial number"), &["serial"], |disk| {
                text(disk, "serial")
            }),
        ],
        "interface" => vec![
            rule(
                gettext("Connection"),
                &[
                    "@type",
                    "source",
                    "backend",
                    "virtualport",
                    "ip",
                    "portForward",
                    "target@managed",
                    "coalesce",
                    "port",
                    "vlan",
                    "script",
                    "downscript",
                    "driver@queues",
                    "mtu",
                ],
                |nic| devices::network_name(&Interface(nic).source()),
            ),
            rule(gettext("Model"), &["model@type"], |nic| {
                text(nic, "model@type")
            }),
            rule(gettext("MAC address"), &["mac"], |nic| {
                text(nic, "mac@address")
            }),
            rule(gettext("Cable connected"), &["link"], |nic| {
                on_off(Interface(nic).link_up().then_some("on"))
            }),
        ],
        "controller" => vec![
            rule(gettext("Model"), &["@model", "@ports"], |controller| {
                let controller = Controller(controller);
                let model = if controller.is_usb() {
                    devices::usb_model_name(controller.model())
                } else {
                    controller
                        .model()
                        .map_or_else(String::new, devices::controller_model)
                };
                let ports = controller.ports().map(|ports| {
                    let text = ngettext("{n} port", "{n} ports", ports);
                    text.replace("{n}", &ports.to_string())
                });
                devices::join(vec![Some(model), ports])
            }),
            rule(gettext("Queues"), &["driver@queues"], |controller| {
                text(controller, "driver@queues")
            }),
            rule(gettext("Serial number"), &["serial"], |controller| {
                text(controller, "serial")
            }),
        ],
        "graphics" => vec![
            // Never the password itself.
            rule(
                gettext("Password"),
                &["@passwd"],
                |graphics| match Graphics(graphics).password() {
                    Some(_) => gettext("Set"),
                    None => gettext("None"),
                },
            ),
            Rule::only_label(gettext("Password"), &["@passwd"]),
            rule(
                gettext("Address"),
                &["@listen", "listen", "@port", "@tlsPort", "@autoport"],
                |graphics| {
                    let graphics = Graphics(graphics);
                    match graphics.listen_kind() {
                        "address" => {}
                        "none" => return gettext("None"),
                        other => return other.to_owned(),
                    }
                    let address = graphics
                        .address()
                        .map_or_else(|| gettext("Hypervisor default"), str::to_owned);
                    let port = graphics.fixed_port();
                    let port =
                        port.map_or_else(|| gettext("automatic port"), |port| port.to_string());
                    devices::join(vec![Some(address), Some(port)])
                },
            ),
            rule("OpenGL".into(), &["gl"], |graphics| {
                on_off(graphics.get("gl@enable"))
            }),
            rule(
                gettext("Host's graphics card"),
                &["gl@rendernode"],
                |graphics| {
                    let node = graphics.get("gl@rendernode");
                    node.map_or_else(|| gettext("Automatic"), str::to_owned)
                },
            ),
        ],
        "video" => vec![
            // Nothing of the old one stays with another model.
            rule(gettext("Model"), &["model", "driver"], |video| {
                Video(video)
                    .model()
                    .map_or_else(String::new, |model| devices::video_name(&model))
            }),
            rule(gettext("Screens"), &["model@heads"], |video| {
                text(video, "model@heads")
            }),
            rule(
                gettext("Resolution at the start"),
                &["model/resolution"],
                |video| {
                    let size = Video(video).resolution();
                    size.map_or_else(
                        || gettext("Default"),
                        |(width, height)| format!("{width} × {height}"),
                    )
                },
            ),
            rule(gettext("Video memory"), &["model@vram"], |video| {
                kib(Video(video).vram())
            }),
            rule(gettext("Memory for drawing"), &["model@ram"], |video| {
                kib(Video(video).ram())
            }),
            rule(
                gettext("Memory without a driver"),
                &["model@vgamem"],
                |video| kib(Video(video).vga_memory()),
            ),
            rule(gettext("Main graphics card"), &["model@primary"], |video| {
                on_off(video.get("model@primary"))
            }),
            rule(
                gettext("3D acceleration"),
                &["model/acceleration@accel3d"],
                |video| on_off(video.get("model/acceleration@accel3d")),
            ),
            rule(
                gettext("Share the picture with the host"),
                &["model@blob"],
                |video| on_off(video.get("model@blob")),
            ),
        ],
        "sound" => vec![
            rule(gettext("Model"), &["@model"], |sound| {
                let model = Sound(sound).model();
                model.map_or_else(String::new, |model| devices::sound_name(&model))
            }),
            rule(gettext("Connections"), &["codec"], |sound| {
                text(sound, "codec@type")
            }),
            rule(gettext("Surround sound"), &["@multichannel"], |sound| {
                on_off(sound.get("@multichannel"))
            }),
            rule(gettext("Streams"), &["@streams"], |sound| {
                text(sound, "@streams")
            }),
            rule(gettext("Sound output"), &["audio"], |sound| {
                text(sound, "audio@id")
            }),
        ],
        "audio" => vec![
            rule(gettext("Plays through"), &["@type"], |audio| {
                let kind = Audio(audio).kind();
                kind.map_or_else(String::new, |kind| devices::audio_name(&kind))
            }),
            rule(gettext("Server"), &["@serverName"], |audio| {
                text(audio, "@serverName")
            }),
            rule(gettext("Folder"), &["@runtimeDir"], |audio| {
                text(audio, "@runtimeDir")
            }),
            rule(gettext("File"), &["@path"], |audio| text(audio, "@path")),
            Rule::only_label(gettext("Playing"), &["output"]),
            Rule::only_label(gettext("Recording"), &["input"]),
        ],
        "input" => vec![
            rule(gettext("Type"), &["@type"], |input| {
                let kind = Input(input).kind();
                kind.map_or_else(String::new, |kind| devices::input_name(&kind))
            }),
            rule(gettext("Connection"), &["@bus"], |input| {
                let bus = Input(input).bus();
                bus.map_or_else(String::new, |bus| devices::input_bus(&bus))
            }),
            rule(
                gettext("Device of the host"),
                &["source@dev", "source@evdev"],
                |input| Input(input).device().unwrap_or_default().to_owned(),
            ),
            rule(gettext("Keys to switch"), &["source@grabToggle"], |input| {
                text(input, "source@grabToggle")
            }),
            rule(gettext("Switch all together"), &["source@grab"], |input| {
                on_off(Input(input).grab().map(|_| "on"))
            }),
            rule(gettext("Repeat keys"), &["source@repeat"], |input| {
                on_off(input.get("source@repeat"))
            }),
        ],
        "serial" | "parallel" | "console" | "redirdev" => vec![
            rule(
                gettext("Connected to"),
                &["@type", "source", "protocol"],
                |device| {
                    let port = CharDevice(device);
                    let to = port.host().zip(port.service());
                    let to = to.map(|(host, service)| format!("{host}:{service}"));
                    devices::join(vec![
                        port.kind().map(|kind| devices::char_name(&kind)),
                        port.path().map(str::to_owned),
                        to,
                    ])
                },
            ),
            rule(gettext("Connection"), &["source@mode"], |device| {
                let device = CharDevice(device);
                device.mode().map_or_else(String::new, character::mode_name)
            }),
            rule(
                gettext("Keep the old contents"),
                &["source@append"],
                |device| on_off(device.get("source@append")),
            ),
            rule("Telnet".into(), &["protocol"], |device| {
                let is_telnet = CharDevice(device).protocol() == Some("telnet");
                on_off(is_telnet.then_some("on"))
            }),
            rule(
                gettext("Model"),
                // Only one of them has the I/O port.
                &["target@type", "target/model", "address@iobase"],
                |device| {
                    let model = CharDevice(device).serial_model();
                    model.map_or_else(String::new, |model| devices::serial_name(&model))
                },
            ),
            rule(
                gettext("Address in the guest"),
                &["address@iobase"],
                |device| text(device, "address@iobase"),
            ),
            rule(gettext("Log file"), &["log"], |device| {
                text(device, "log@file")
            }),
            rule(
                gettext("Keep the old contents"),
                &["log@append"],
                // The default of virtlogd.
                |device| on_off(device.get("log@append").or(Some("on"))),
            ),
        ],
        "watchdog" => vec![
            rule(gettext("Model"), &["@model"], |watchdog| {
                let model = Watchdog(watchdog).model();
                model.map_or_else(String::new, |model| devices::watchdog_name(&model))
            }),
            rule(gettext("When the guest hangs"), &["@action"], |watchdog| {
                let action = Watchdog(watchdog).action();
                action.map_or_else(String::new, |action| devices::watchdog_action(&action))
            }),
        ],
        "memballoon" => vec![
            rule(gettext("Model"), &["@model"], |balloon| {
                let model = MemoryBalloon(balloon).model();
                model.map_or_else(String::new, |model| devices::balloon_name(&model))
            }),
            rule(
                gettext("Return unused memory"),
                &["@freePageReporting"],
                |balloon| on_off(balloon.get("@freePageReporting")),
            ),
            rule(
                gettext("Help when memory runs out"),
                &["@autodeflate"],
                |balloon| on_off(balloon.get("@autodeflate")),
            ),
            rule(
                gettext("Ask for memory use (seconds)"),
                &["stats"],
                |balloon| text(balloon, "stats@period"),
            ),
        ],
        "tpm" => vec![
            // Nothing of the old one stays with another type.
            rule(gettext("Type"), &["backend"], |tpm| {
                other::tpm_kind(&Tpm(tpm).backend())
            }),
            rule(gettext("Version"), &["backend@version"], |tpm| {
                text(tpm, "backend@version")
            }),
            rule(gettext("Device"), &["backend/device"], |tpm| {
                text(tpm, "backend/device@path")
            }),
            match Tpm(device).backend() {
                TpmBackend::External(_) => rule(gettext("Socket"), &["backend/source"], |tpm| {
                    text(tpm, "backend/source@path")
                }),
                _ => rule(
                    gettext("Store the data in"),
                    &["backend/source"],
                    |tpm| match Tpm(tpm).storage() {
                        Some(TpmStorage::File(path) | TpmStorage::Folder(path)) => path,
                        None => gettext("libvirt's folder"),
                    },
                ),
            },
            rule(
                gettext("Keep the data"),
                &["backend@persistent_state"],
                |tpm| on_off(tpm.get("backend@persistent_state")),
            ),
            rule(gettext("Profile"), &["backend/profile"], |tpm| {
                text(tpm, "backend/profile@source")
            }),
            rule(
                gettext("Algorithms that the host has turned off"),
                &["backend/profile@removeDisabled"],
                |tpm| text(tpm, "backend/profile@removeDisabled"),
            ),
            rule(gettext("PCR banks"), &["backend/active_pcr_banks"], |tpm| {
                let banks = PCR_BANKS.iter().filter(|bank| Tpm(tpm).has_pcr_bank(bank));
                let banks: Vec<_> = banks.map(|bank| bank.replace("sha", "SHA-")).collect();
                banks.join(", ")
            }),
            rule(gettext("Details in the log"), &["backend@debug"], |tpm| {
                text(tpm, "backend@debug")
            }),
            rule(gettext("Model"), &["@model"], |tpm| text(tpm, "@model")),
        ],
        "rng" => vec![
            rule(gettext("Source"), &["backend"], |rng| {
                devices::describe(Rng(rng).element())
                    .map_or_else(String::new, |description| description.summary)
            }),
            rule(gettext("Model"), &["@model"], |rng| {
                Rng(rng)
                    .model()
                    .map_or_else(String::new, devices::controller_model)
            }),
        ],
        "filesystem" => vec![
            rule(gettext("Folder"), &["source"], |folder| {
                text(folder, "source@dir")
            }),
            rule(gettext("Name in the guest"), &["target"], |folder| {
                text(folder, "target@dir")
            }),
            rule(
                gettext("Method"),
                &[
                    "driver@type",
                    "@accessmode",
                    "@fmode",
                    "@dmode",
                    "@multidevs",
                    "binary",
                ],
                |folder| match Filesystem(folder).driver() {
                    virtual_commando_xml::FilesystemDriver::Path => "9p".into(),
                    driver => driver.to_string(),
                },
            ),
            rule(
                gettext("Permissions"),
                &["@accessmode", "@fmode", "@dmode"],
                |folder| text(folder, "@accessmode"),
            ),
        ],
        "hostdev" => vec![rule(gettext("Device"), &["source"], |device| {
            HostDevice(device)
                .usb()
                .map_or_else(String::new, |usb| devices::usb_name(&usb))
        })],
        _ => Vec::new(),
    };
    // It is on the page with the boot order.
    rules.push(Rule::only_label(String::new(), &["boot"]));
    rules
}

/// The list behind "Review".
pub fn popover(editor: &VcHardwareEditor, vm: &str, groups: &[Group]) -> gtk::Popover {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    let popover = gtk::Popover::new();
    let title = gettext("Applied after {vm} shuts down").replace("{vm}", vm);
    content.append(&label(&title, &["heading"]));
    for group in groups {
        let header = gtk::Box::builder().spacing(6).margin_top(6).build();
        let title = label(&group.title, &["caption-heading", "dimmed"]);
        title.set_hexpand(true);
        header.append(&title);
        if let Some(page) = group.page.clone() {
            let go = gtk::Button::builder()
                .icon_name("go-next-symbolic")
                .tooltip_text(gettext("Go to {device}").replace("{device}", &group.title))
                .css_classes(["flat", "circular"])
                .build();
            go.connect_clicked(glib::clone!(
                #[weak]
                editor,
                #[weak]
                popover,
                move |_| {
                    popover.popdown();
                    editor.show_page(page.clone());
                }
            ));
            header.append(&go);
        }
        content.append(&header);
        for line in &group.lines {
            content.append(&line_widget(editor, line));
        }
    }
    let undo_all = gtk::Button::builder()
        .label(gettext("_Undo All"))
        .use_underline(true)
        .halign(gtk::Align::End)
        .margin_top(6)
        .build();
    undo_all.connect_clicked(glib::clone!(
        #[weak]
        editor,
        #[weak]
        popover,
        move |_| {
            popover.popdown();
            editor.undo_all();
        }
    ));
    content.append(&undo_all);
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(460)
        .width_request(340)
        .child(&content)
        .build();
    popover.set_child(Some(&scrolled));
    popover
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(40)
        .css_classes(classes)
        .build()
}

/// The label over "old → new", with a button that takes it back.
fn line_widget(editor: &VcHardwareEditor, line: &Line) -> gtk::Box {
    let row = gtk::Box::builder().spacing(6).build();
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .build();
    texts.append(&label(&line.label, &[]));
    let or_none = |text: &str| {
        if text.is_empty() {
            gettext("Not set")
        } else {
            text.to_owned()
        }
    };
    let values = match (line.old.as_str(), line.new.as_str()) {
        ("", "") => String::new(),
        (old, new) if line.is_whole_device() => format!("{old}{new}"),
        (old, new) => format!("{} → {}", or_none(old), or_none(new)),
    };
    if !values.is_empty() {
        texts.append(&label(&values, &["caption", "dimmed"]));
    }
    row.append(&texts);
    let undo = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(gettext("Undo “{change}”").replace("{change}", &line.label))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .build();
    let what = line.undo.clone();
    undo.connect_clicked(glib::clone!(
        #[weak]
        editor,
        move |_| editor.undo(&what)
    ));
    row.append(&undo);
    row
}

impl Line {
    fn is_whole_device(&self) -> bool {
        matches!(&self.undo, Undo::Values(parts) if parts.iter().any(|(change, _)| {
            change.is_added_device() || change.is_removed_device()
        }))
    }
}

#[cfg(test)]
mod tests {
    use virtual_commando_xml::{
        AccessMode, CpuModel, FilesystemDriver, NicSource, UserBackend, diff, undo,
    };

    use super::*;

    /// Everything here with a form, and some things without one.
    const VM: &str = "<domain type='kvm'><name>web</name><title>Web</title>
        <memory unit='KiB'>2097152</memory>
        <maxMemory slots='16' unit='KiB'>4194304</maxMemory>
        <currentMemory unit='KiB'>1048576</currentMemory>
        <memoryBacking><source type='memfd'/><access mode='shared'/></memoryBacking>
        <vcpu placement='static' cpuset='1' current='2'>4</vcpu>
        <os firmware='efi'>
          <type arch='x86_64' machine='q35'>hvm</type>
          <firmware><feature enabled='no' name='secure-boot'/></firmware>
          <loader readonly='yes' type='pflash'>/usr/share/OVMF.fd</loader>
          <nvram template='/usr/share/VARS.fd'>/data/vars.fd</nvram>
          <bootmenu enable='yes' timeout='3000'/>
        </os>
        <features><acpi/><smm state='on'><tseg unit='MiB'>48</tseg></smm></features>
        <cpu mode='custom' match='exact' check='partial'>
          <model fallback='allow'>Nehalem</model>
          <topology sockets='1' dies='1' cores='4' threads='1'/>
          <feature policy='require' name='vmx'/>
        </cpu>
        <devices>
        <disk type='file' device='disk' model='virtio'>
          <driver name='qemu' type='qcow2' cache='none' io='native' discard='unmap'/>
          <source file='/data/web.qcow2' startupPolicy='optional'/>
          <backingStore type='file'><format type='raw'/><source file='/data/base.img'/></backingStore>
          <target dev='vda' bus='virtio'/><serial>abc</serial><boot order='1'/></disk>
        <disk type='block' device='disk'><source dev='/dev/sdx'/><target dev='vdb' bus='virtio'/></disk>
        <disk type='volume' device='disk'><source pool='a' volume='b'/><target dev='vdc' bus='virtio'/></disk>
        <disk type='network' device='disk'>
          <source protocol='nbd' name='x'><host name='example.org' port='10809'/></source>
          <target dev='vdd' bus='virtio'/></disk>
        <controller type='usb' index='0' model='qemu-xhci' ports='15'/>
        <controller type='scsi' index='0' model='virtio-scsi'><driver queues='4' iothread='1'/></controller>
        <filesystem type='mount' accessmode='mapped'><driver type='path' wrpolicy='immediate'/>
          <binary path='/usr/bin/virtiofsd'/><source dir='/data/share'/><target dir='share'/></filesystem>
        <interface type='network'><mac address='52:54:00:11:22:33' type='static'/>
          <source network='default' portgroup='lab'/><model type='virtio'/><link state='down'/></interface>
        <interface type='direct'><source dev='eth0' mode='bridge'/><model type='virtio'/></interface>
        <interface type='user'><backend type='passt' logFile='/tmp/passt.log'/>
          <portForward proto='tcp'><range start='2222' to='22'/></portForward></interface>
        <serial type='file'><source path='/tmp/a' append='off'/>
          <target type='isa-serial' port='0'><model name='isa-serial'/></target>
          <log file='/tmp/b' append='on'/></serial>
        <parallel type='unix'><source mode='bind' path='/tmp/c'/><target port='0'/></parallel>
        <console type='tcp'><source mode='bind' host='127.0.0.1' service='4555' tls='no'/>
          <protocol type='raw'/><target type='virtio' port='1'/></console>
        <redirdev bus='usb' type='tcp'><source mode='connect' host='127.0.0.1' service='4556'/></redirdev>
        <channel type='unix'><source mode='bind' path='/tmp/d'/><target type='virtio' name='org.a'/></channel>
        <input type='tablet' bus='usb'/>
        <input type='evdev'><source dev='/dev/input/event1' grab='all' grabToggle='ctrl-ctrl' repeat='on'/></input>
        <tpm model='tpm-crb'><backend type='emulator' version='2.0' persistent_state='yes' debug='3'>
          <source type='dir' path='/data/tpm'/><encryption secret='6695eb01'/>
          <active_pcr_banks><sha256/></active_pcr_banks>
          <profile source='custom' name='custom:a' removeDisabled='check'/></backend></tpm>
        <tpm model='tpm-tis'><backend type='passthrough'><device path='/dev/tpm3'/></backend></tpm>
        <tpm model='tpm-crb'><backend type='external'><source type='unix' mode='connect' path='/run/a.sock'/></backend></tpm>
        <graphics type='vnc' port='5901' autoport='no' listen='127.0.0.1' passwd='secret' keymap='de'>
          <listen type='address' address='127.0.0.1'/></graphics>
        <graphics type='spice' port='5902' tlsPort='5903' autoport='no'>
          <listen type='none'/><gl enable='yes' rendernode='/dev/dri/renderD128'/></graphics>
        <sound model='ich9' multichannel='yes' streams='2'><codec type='micro'/><codec type='duplex'/><audio id='1'/></sound>
        <audio id='1' type='pulseaudio' serverName='a' runtimeDir='/run/a' timerPeriod='10'>
          <input mixingEngine='yes' latency='1'/><output mixingEngine='yes'/></audio>
        <audio id='2' type='file' path='/tmp/a.wav'/>
        <video><model type='qxl' ram='65536' vram='65536' vgamem='16384' heads='2' primary='yes' blob='on'>
          <acceleration accel3d='yes' accel2d='yes'/><resolution x='800' y='600'/></model><driver name='qemu'/></video>
        <hostdev mode='subsystem' type='usb' managed='yes'>
          <source startupPolicy='optional'><vendor id='0x046d'/><product id='0xc52b'/></source></hostdev>
        <hostdev mode='subsystem' type='pci' managed='yes'>
          <source><address domain='0x0000' bus='0x01' slot='0x00' function='0x0'/></source></hostdev>
        <watchdog model='itco' action='reset'/>
        <memballoon model='virtio' autodeflate='on' freePageReporting='on'><stats period='5'/></memballoon>
        <rng model='virtio'><rate bytes='1024' period='2000'/>
          <backend model='egd' type='tcp'><source mode='connect' host='10.0.0.1' service='708'/></backend></rng>
        <rng model='virtio'><backend model='random'>/dev/random</backend></rng>
        <panic model='isa'/><vsock model='virtio'><cid auto='no' address='3'/></vsock>
        </devices></domain>";

    fn lines_between(old: &str, new: &str) -> Vec<Line> {
        let parse = |xml| DomainDef::parse(xml).unwrap();
        let (old, new) = (parse(old), parse(new));
        let groups = groups(&old, &new, &diff(&old, &new));
        groups.into_iter().flat_map(|group| group.lines).collect()
    }

    /// Changes every value of the VM, one at a time.
    #[test]
    fn no_change_shows_the_same_value_twice() {
        // These never say more.
        let only_label = [
            gettext("Password"),
            gettext("Playing"),
            gettext("Recording"),
        ];
        let mut wrong = Vec::new();
        let mut check = |new: &str, what: &str| {
            for line in lines_between(VM, new) {
                // Another type can make it another device.
                if line.is_whole_device() {
                    continue;
                }
                let is_enough = line.new.is_empty() && only_label.contains(&line.label);
                // The boot order has a page of its own.
                let is_boot = what.starts_with("<boot order");
                if line.old == line.new && !is_enough && !is_boot {
                    wrong.push(format!("{what}: {} {:?}", line.label, line.old));
                }
                if what.contains("passwd=") {
                    assert!(!line.old.contains("secret") && !line.new.contains("secret"));
                }
            }
        };
        // Attributes are in quotes, and texts between tags.
        for (start, end) in [('\'', '\''), ('>', '<')] {
            let mut at = 0;
            while let Some(from) = VM[at..].find(start).map(|found| at + found + 1) {
                let to = from + VM[from..].find(end).unwrap_or(VM.len() - from);
                at = to + usize::from(start == end);
                let value = &VM[from..to];
                if value.trim().is_empty() {
                    continue;
                }
                let tag = VM[..from].rfind('<').unwrap();
                let what = &VM[tag..to];
                let other = match value {
                    "yes" => "no".to_owned(),
                    "no" => "yes".to_owned(),
                    "on" => "off".to_owned(),
                    "off" => "on".to_owned(),
                    _ if value.parse::<u64>().is_ok() => format!("{value}1"),
                    _ if value.starts_with('/') => format!("/other{value}"),
                    _ => format!("{value}1"),
                };
                check(&format!("{}{other}{}", &VM[..from], &VM[to..]), what);
                if start == '\'' {
                    // Without the whole attribute.
                    let name = VM[..from].rfind(char::is_whitespace).unwrap();
                    check(&format!("{}{}", &VM[..name], &VM[to + 1..]), what);
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_setting_of_a_form_is_named_like_its_row() {
        for (old, new, expected) in [
            (
                "/run/a.sock",
                "/run/b.sock",
                ["Socket", "/run/a.sock", "/run/b.sock"],
            ),
            (
                "/dev/tpm3",
                "/dev/tpm4",
                ["Device", "/dev/tpm3", "/dev/tpm4"],
            ),
            (
                "/data/tpm",
                "/data/tpm2",
                ["Store the data in", "/data/tpm", "/data/tpm2"],
            ),
            ("version='2.0'", "version='1.2'", ["Version", "2.0", "1.2"]),
            (
                "removeDisabled='check'",
                "removeDisabled='fips-host'",
                [
                    "Algorithms that the host has turned off",
                    "check",
                    "fips-host",
                ],
            ),
            (
                "/data/web.qcow2",
                "/new/web.qcow2",
                ["Image", "/data/web.qcow2", "/new/web.qcow2"],
            ),
            ("'mapped'", "'squash'", ["Permissions", "mapped", "squash"]),
            (
                "mode='bind' path='/tmp/c'",
                "mode='connect' path='/tmp/c'",
                ["Connection", "Wait for one", "Make one"],
            ),
            (
                "append='off'",
                "append='on'",
                ["Keep the old contents", "Off", "On"],
            ),
            (
                "/tmp/b' append='on'",
                "/tmp/b' append='off'",
                ["Keep the old contents", "On", "Off"],
            ),
            (
                "'raw'/><target",
                "'telnet'/><target",
                ["Telnet", "Off", "On"],
            ),
            (
                "renderD128",
                "renderD129",
                [
                    "Host's graphics card",
                    "/dev/dri/renderD128",
                    "/dev/dri/renderD129",
                ],
            ),
            ("'secret'", "'other'", ["Password", "", ""]),
            ("cpuset='1'", "cpuset='2'", ["vcpu @cpuset", "1", "2"]),
        ] {
            assert_eq!(VM.matches(old).count(), 1, "{old}");
            let lines = lines_between(VM, &VM.replace(old, new));
            let shown: Vec<_> = lines
                .iter()
                .map(|line| [line.label.as_str(), &line.old, &line.new])
                .collect();
            assert_eq!(shown, [expected]);
        }
    }

    /// A balloon changes the memory of the running VM, which is no change here.
    #[test]
    fn what_is_no_change_has_no_line() {
        let parse = |xml: &str| DomainDef::parse(xml).unwrap();
        let other = VM.replace(">1048576<", ">524288<");
        assert_eq!(groups(&parse(&other), &parse(VM), &[]), []);
    }

    #[test]
    fn a_cookie_of_a_disk_is_never_shown() {
        let cookie = |value| {
            let new =
                format!("<cookies><cookie name='a'>{value}</cookie></cookies><host name='example");
            VM.replace("<host name='example", &new)
        };
        let lines = lines_between(&cookie("hush"), &cookie("hush2"));
        let [line] = lines.as_slice() else {
            panic!("{lines:#?}");
        };
        assert_eq!((line.old.as_str(), line.new.as_str()), ("", ""));
    }

    #[test]
    fn the_log_does_not_have_what_the_guest_gets() {
        let vm = |os: &str, more: &str| {
            format!("<domain><os><type>hvm</type>{os}</os>{more}<devices/></domain>")
        };
        let line = |old: &str, new: &str| {
            let lines = lines_between(old, new);
            assert_eq!(lines.len(), 1, "{lines:#?}");
            lines[0].is_private()
        };
        let cmdline = |text| vm(&format!("<cmdline>{text}</cmdline>"), "");
        assert!(line(&cmdline("a=1"), &cmdline("password=hush")));
        let oem = |text| {
            let strings = format!("<oemStrings><entry>{text}</entry></oemStrings>");
            vm("", &format!("<sysinfo type='smbios'>{strings}</sysinfo>"))
        };
        assert!(line(&oem("a"), &oem("hush")));
        let kernel = |path| vm(&format!("<kernel>{path}</kernel>"), "");
        assert!(!line(&kernel("/a"), &kernel("/b")));
    }

    #[test]
    fn the_log_knows_the_names_in_a_changed_path() {
        for (old, new, kind) in [
            ("/run/a.sock", "/run/b.sock", "path"),
            ("/data/tpm", "/data/other", "path"),
            ("/data/web.qcow2", "/new/web.qcow2", "file"),
        ] {
            let lines = lines_between(VM, &VM.replace(old, new));
            let names = [(kind, old.to_owned()), (kind, new.to_owned())];
            assert_eq!(lines[0].names, names);
        }
    }

    #[test]
    fn what_belongs_to_a_model_goes_back_with_it() {
        let serial = |target: &str| format!("<serial type='pty'>{target}</serial>");
        for (old, new, texts) in [
            (
                serial("<target type='isa-serial' port='0'><model name='isa-serial'/></target>"),
                serial("<target type='pci-serial' port='0'><model name='pci-serial'/></target>"),
                ["ISA", "PCI"],
            ),
            (
                serial(
                    "<target type='isa-debug' port='0'><model name='isa-debugcon'/></target>\
                     <address type='isa' iobase='0x402'/>",
                ),
                serial("<target type='isa-serial' port='0'><model name='isa-serial'/></target>"),
                ["Firmware messages", "ISA"],
            ),
            (
                "<video><model type='vga' heads='1'/></video>".to_owned(),
                "<video><model type='virtio' heads='2' blob='on'>\
                 <acceleration accel3d='yes'/></model></video>"
                    .to_owned(),
                ["VGA", "VirtIO"],
            ),
        ] {
            let vm = |device: &str| format!("<domain><devices>{device}</devices></domain>");
            let [old, mut new] = [old, new].map(|device| DomainDef::parse(vm(&device)).unwrap());
            let groups = groups(&old, &new, &pending_changes(&old, &new));
            let lines: Vec<_> = groups.into_iter().flat_map(|group| group.lines).collect();
            let [line] = lines.as_slice() else {
                panic!("{lines:#?}");
            };
            assert_eq!(
                [&*line.label, &*line.old, &*line.new],
                ["Model", texts[0], texts[1]]
            );
            let Undo::Values(parts) = &line.undo else {
                panic!("{line:#?}");
            };
            for (change, paths) in parts {
                let paths: Vec<_> = paths.iter().flatten().map(String::as_str).collect();
                undo(&old, &mut new, change, Some(&paths));
            }
            assert_eq!(pending_changes(&old, &new), []);
        }
    }

    #[test]
    fn the_only_numa_cell_goes_back_with_the_memory() {
        let old = DomainDef::parse(
            "<domain><memory unit='KiB'>2097152</memory>\
             <currentMemory unit='KiB'>2097152</currentMemory><vcpu>1</vcpu>\
             <cpu mode='host-model'><numa><cell id='0' cpus='0' memory='2' unit='GiB'/></numa></cpu>\
             <devices/></domain>",
        )
        .unwrap();
        let mut new = old.clone();
        new.set_memory(1 << 30, 1 << 30);
        new.set_cpu(&CpuModel::Maximum);
        let groups = groups(&old, &new, &diff(&old, &new));
        let lines: Vec<_> = groups.into_iter().flat_map(|group| group.lines).collect();
        let labels: Vec<_> = lines.iter().map(|line| line.label.as_str()).collect();
        assert_eq!(labels, ["Size", "Model"]);
        let Undo::Values(parts) = &lines[0].undo else {
            panic!("{lines:#?}");
        };
        for (change, paths) in parts {
            let paths = paths.as_ref();
            let paths = paths.map(|it| it.iter().map(String::as_str).collect::<Vec<_>>());
            undo(&old, &mut new, change, paths.as_deref());
        }
        // The other change of the processor stays.
        let mut expected = old.clone();
        expected.set_cpu(&CpuModel::Maximum);
        assert_eq!(diff(&expected, &new), []);
    }

    #[test]
    fn everything_goes_back_with_the_console_type() {
        use GraphicsType::{DBus, Spice, Vnc};
        let place = DeviceRef::new("graphics", 0);
        let vm = "<domain><devices>\
             <channel type='unix'><target type='virtio' name='org.a'/></channel>\
             <channel type='spicevmc'><target type='virtio' name='com.redhat.spice.0'/></channel>\
             <redirdev bus='usb' type='spicevmc'/><redirdev bus='usb' type='spicevmc'/>\
             <graphics type='spice' port='5907' autoport='no' passwd='x'>\
             <listen type='address' address='127.0.0.1'/></graphics>\
             <sound model='ich9'><audio id='1'/></sound><audio id='1' type='spice'/>\
             <video><model type='virtio'/></video></devices></domain>";
        let gl = vm
            .replace(" port='5907' autoport='no' passwd='x'", "")
            .replace(
                "<listen type='address' address='127.0.0.1'/>",
                "<listen type='none'/><gl enable='yes'/>",
            )
            .replace(
                "<model type='virtio'/>",
                "<model type='virtio'><acceleration accel3d='yes'/></model>",
            );
        for (xml, kind) in [(vm, DBus), (vm, Vnc), (&gl, DBus), (&gl, Vnc)] {
            let old = DomainDef::parse(xml).unwrap();
            let mut new = old.clone();
            new.set_graphics_kind(&place, &kind);
            let lines: Vec<_> = groups(&old, &new, &pending_changes(&old, &new))
                .into_iter()
                .flat_map(|group| group.lines)
                .collect();
            let [line] = lines.as_slice() else {
                panic!("{lines:#?}");
            };
            let name = |kind| devices::graphics_name(&kind);
            assert_eq!(
                [&line.label, &line.old, &line.new],
                ["Console type", &name(Spice), &name(kind)]
            );
            let Undo::Values(parts) = &line.undo else {
                panic!("{line:#?}");
            };
            for (change, paths) in parts {
                let paths = paths.as_ref();
                let paths = paths.map(|it| it.iter().map(String::as_str).collect::<Vec<_>>());
                undo(&old, &mut new, change, paths.as_deref());
            }
            assert_eq!(diff(&old, &new), []);
        }

        // Another output is the user's own choice, and stays.
        let old = DomainDef::parse(vm).unwrap();
        let mut new = old.clone();
        new.set_graphics_kind(&place, &DBus);
        let audio = new.device_mut(&DeviceRef::new("audio", 0)).unwrap();
        audio.set("@type", Some("pipewire"));
        let groups = groups(&old, &new, &pending_changes(&old, &new));
        assert_eq!(groups.len(), 2, "{groups:#?}");
    }

    /// So that undoing it brings back everything.
    #[test]
    fn options_that_go_away_with_a_choice_are_part_of_its_change() {
        let mut new = DomainDef::parse(
            "<domain><cpu mode='host-passthrough'><cache mode='passthrough'/></cpu><devices>\
             <filesystem type='mount' accessmode='mapped' fmode='0644' multidevs='remap'>\
             <target dir='a'/></filesystem>\
             <filesystem type='mount' accessmode='mapped' dmode='0755'>\
             <target dir='b'/></filesystem>\
             <interface type='bridge'><mac address='52:54:00:11:22:33'/><source bridge='br0'/>\
             <vlan><tag id='4'/></vlan><mtu size='1400'/></interface></devices></domain>",
        )
        .unwrap();
        let old = new.xml();
        new.set_cpu(&CpuModel::HostModel);
        let device = |tag, index| DeviceRef::new(tag, index);
        Filesystem(new.device_mut(&device("filesystem", 0)).unwrap())
            .set_driver(&FilesystemDriver::Virtiofs);
        Filesystem(new.device_mut(&device("filesystem", 1)).unwrap())
            .set_access_mode(Some(AccessMode::Squash));
        Interface(new.device_mut(&device("interface", 0)).unwrap())
            .set_source(&NicSource::User(UserBackend::Slirp));
        let lines = lines_between(&old, &new.xml());
        let mut labels: Vec<_> = lines.iter().map(|line| line.label.as_str()).collect();
        labels.sort_unstable();
        assert_eq!(labels, ["Connection", "Method", "Model", "Permissions"]);
    }

    #[test]
    fn another_type_of_tpm_is_one_change() {
        let tpm = |backend: &str| {
            format!("<domain><devices><tpm model='tpm-crb'>{backend}</tpm></devices></domain>")
        };
        let emulated = "<backend type='emulator' version='2.0'><profile source='null'/></backend>";
        let external = "<backend type='external'><source type='unix' path='/run/a'/></backend>";
        let lines = lines_between(&tpm(emulated), &tpm(external));
        let [line] = lines.as_slice() else {
            panic!("{lines:#?}");
        };
        assert_eq!(
            [&line.label, &line.old, &line.new],
            ["Type", "Emulated", "Another program"]
        );
    }
}
