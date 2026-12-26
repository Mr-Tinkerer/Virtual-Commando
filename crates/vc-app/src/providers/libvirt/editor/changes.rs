// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the running VM only gets after it shuts down, in plain language.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;
use virtual_commando_xml::{
    Audio, Change, CharDevice, Controller, Disk, DomainDef, Element, Filesystem, Graphics,
    HostDevice, Input, Interface, Item, MemoryBalloon, PCR_BANKS, Rng, Sound, Tpm, Video, Watchdog,
};

use super::super::devices;
use super::{Page, VcHardwareEditor};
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
    /// the user, like the notes.
    pub fn is_private(&self) -> bool {
        let is_description = |change: &Change| change.item == Item::Setting("description".into());
        match &self.undo {
            Undo::Values(changes) => changes.iter().any(|(change, _)| is_description(change)),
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
                "channel" => name.starts_with("org.") || name.starts_with("com."),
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

/// Values that belong together, so that they get one line.
struct Rule {
    label: String,
    paths: &'static [&'static str],
    show: fn(&Element) -> String,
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
        if !parts.is_empty() {
            let mut undo: Vec<_> = parts.into_iter().map(|change| (change, None)).collect();
            if page == Page::Cpu {
                // The topology has to fit the count.
                undo.extend(changes.iter().filter_map(|change| {
                    let has = change.item == Item::Setting("cpu".into())
                        && change.values.iter().any(|value| value.is_under("topology"));
                    has.then(|| (change.clone(), Some(vec!["topology".into()])))
                }));
            }
            let line = Line {
                label,
                old: show(running),
                new: show(wanted),
                names: Vec::new(),
                undo: Undo::Values(undo),
            };
            add(title, Some(page), vec![line]);
        }
    }

    for change in changes {
        match &change.item {
            Item::Setting(name) => match name.as_str() {
                "vcpu" | "vcpus" | "memory" | "currentMemory" | "maxMemory" => {}
                "os" => os_lines(running, wanted, change, &mut add),
                "features" => {
                    // It comes and goes with Secure Boot.
                    let rules = [Rule {
                        label: gettext("Protected memory (SMM)"),
                        paths: &["smm"],
                        show: |features| on_off(features.get("smm@state")),
                    }];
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
                    // Its line is the one with the vCPUs.
                    let has_count = changes
                        .iter()
                        .any(|change| change.item == Item::Setting("vcpu".into()));
                    if name == "cpu" && has_count {
                        lines.retain(|line| !line.is_only_about(name, "topology"));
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
                    (Some(_), Some(_)) => {
                        let rules = device_rules(device.name());
                        lines(change, &rules, old, new_device, "")
                    }
                    (None, _) => vec![whole(gettext("Added"), String::new(), summary)],
                    (_, None) => vec![whole(gettext("Removed"), summary, String::new())],
                };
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
    let boot_menu = Rule {
        label: gettext("Boot menu"),
        paths: &["bootmenu"],
        show: |os| on_off(os.get("bootmenu@enable")),
    };
    let machine = Rule {
        label: gettext("Machine type"),
        paths: &["type@machine"],
        show: |os| os.get("type@machine").unwrap_or_default().into(),
    };
    let ignored = Rule {
        label: String::new(),
        paths: &["boot"],
        show: |_| String::new(),
    };
    let (old, new) = (running.element().find("os"), wanted.element().find("os"));
    let mut settings = Vec::new();
    let is_firmware = |value: &&virtual_commando_xml::ValueChange| {
        FIRMWARE.iter().any(|path| value.is_under(path))
    };
    if change.values.iter().any(|value| is_firmware(&value)) {
        let name = |domain: &DomainDef| {
            domain
                .firmware()
                .map_or_else(String::new, devices::firmware_name)
        };
        let nvram = |domain: &DomainDef| domain.nvram().unwrap_or_default().to_owned();
        let same = running.firmware() == wanted.firmware();
        settings.push(Line {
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
        });
    }
    let rest = Change {
        item: change.item.clone(),
        values: change
            .values
            .iter()
            .filter(|value| !is_firmware(value))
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
        let before = left.len();
        left.retain(|value| !rule.paths.iter().any(|path| value.is_under(path)));
        if left.len() < before {
            let paths = rule.paths.iter().map(|&path| path.into()).collect();
            let (old_text, new_text) = ((rule.show)(old), (rule.show)(new));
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
    let rule = |label, paths, show| Rule { label, paths, show };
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

fn device_rules(tag: &str) -> Vec<Rule> {
    let rule = |label, paths, show| Rule { label, paths, show };
    // It is on the page with the boot order.
    let mut rules = vec![];
    rules.extend(match tag {
        "disk" => vec![
            rule(
                gettext("Image"),
                &["@type", "source", "backingStore"],
                |disk| {
                    let source = Disk(disk).source();
                    source.map_or_else(|| gettext("Empty"), |source| devices::source_name(&source))
                },
            ),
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
            rule(gettext("Console type"), &["@type"], |graphics| {
                let kind = Graphics(graphics).kind();
                kind.map_or_else(String::new, |kind| devices::graphics_name(&kind))
            }),
            // Never the password itself.
            rule(
                gettext("Password"),
                &["@passwd"],
                |graphics| match Graphics(graphics).password() {
                    Some(_) => gettext("Set"),
                    None => gettext("None"),
                },
            ),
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
            rule(gettext("Model"), &["model@type"], |video| {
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
            rule(gettext("Playing"), &["output"], |_| String::new()),
            rule(gettext("Recording"), &["input"], |_| String::new()),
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
            rule(gettext("Model"), &["target@type"], |device| {
                let model = CharDevice(device).serial_model();
                model.map_or_else(String::new, |model| devices::serial_name(&model))
            }),
            rule(gettext("Log file"), &["log"], |device| {
                text(device, "log@file")
            }),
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
            rule(
                gettext("Keep the data"),
                &["backend@persistent_state"],
                |tpm| on_off(tpm.get("backend@persistent_state")),
            ),
            rule(gettext("Profile"), &["backend/profile"], |tpm| {
                text(tpm, "backend/profile@source")
            }),
            rule(gettext("PCR banks"), &["backend/active_pcr_banks"], |tpm| {
                let banks = PCR_BANKS.iter().filter(|bank| Tpm(tpm).has_pcr_bank(bank));
                let banks: Vec<_> = banks.map(|bank| bank.replace("sha", "SHA-")).collect();
                banks.join(", ")
            }),
            rule(gettext("Details in the log"), &["backend@debug"], |tpm| {
                text(tpm, "backend@debug")
            }),
            rule(gettext("Type"), &["backend"], |tpm| {
                devices::describe(Tpm(tpm).element())
                    .map_or_else(String::new, |description| description.summary)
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
                &["driver@type", "@accessmode", "binary"],
                |folder| match Filesystem(folder).driver() {
                    virtual_commando_xml::FilesystemDriver::Path => "9p".into(),
                    driver => driver.to_string(),
                },
            ),
        ],
        "hostdev" => vec![rule(gettext("Device"), &["source"], |device| {
            HostDevice(device)
                .usb()
                .map_or_else(String::new, |usb| devices::usb_name(&usb))
        })],
        _ => Vec::new(),
    });
    rules.push(rule(String::new(), &["boot"], |_| String::new()));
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
