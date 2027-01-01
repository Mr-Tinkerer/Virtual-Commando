// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds what is different between two definitions of the same VM.

use std::collections::{BTreeSet, HashMap};

use crate::device::{Controller, DEVICE_ORDER};
use crate::domain::{DOMAIN_ORDER, DeviceRef, DomainDef};
use crate::tree::Element;
use crate::value::read_size;

/// The part of a definition that a change is in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    /// A part that is not a device, such as `memory` or `os`. An attribute of
    /// the definition itself starts with `@`.
    Setting(String),
    /// The part of `<metadata>` with this namespace.
    Metadata(String),
    /// Without `old`, it was added. Without `new`, it was removed.
    Device {
        old: Option<DeviceRef>,
        new: Option<DeviceRef>,
    },
}

/// One value that is different. `None` means that it is not there. An element
/// that is only there or not, such as `<readonly/>`, has the value "".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueChange {
    /// Relative to the item, as in `Element::get`. Where there are more
    /// elements of the same name, the path says which: `feature[acpi]@policy`.
    pub path: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

impl ValueChange {
    /// Whether this is about `path` or something inside it.
    pub fn is_under(&self, path: &str) -> bool {
        is_under(&self.path, path)
    }
}

/// Everything that is different about one item. Sizes are always in KiB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub item: Item,
    pub values: Vec<ValueChange>,
}

impl Change {
    /// The device tag, such as `disk`, when this is about a device.
    pub fn device_tag(&self) -> Option<&str> {
        match &self.item {
            Item::Device { old, new } => old.as_ref().or(new.as_ref()).map(|d| d.tag.as_str()),
            _ => None,
        }
    }

    pub fn is_added_device(&self) -> bool {
        matches!(self.item, Item::Device { old: None, .. })
    }

    pub fn is_removed_device(&self) -> bool {
        matches!(self.item, Item::Device { new: None, .. })
    }

    /// Whether every changed path starts with one of `paths`.
    pub fn only_touches(&self, paths: &[&str]) -> bool {
        self.values
            .iter()
            .all(|value| paths.iter().any(|path| is_under(&value.path, path)))
    }
}

/// Whether `path` is `parent` or something inside it.
fn is_under(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '@', '[']))
}

/// What changes from `old` to `new`. Comments, whitespace and the order of
/// elements do not count.
pub fn diff(old: &DomainDef, new: &DomainDef) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut add = |item, values: Vec<ValueChange>| {
        if !values.is_empty() {
            changes.push(Change { item, values });
        }
    };
    for name in setting_names(old, new) {
        let values = compare(&setting_values(old, &name), &setting_values(new, &name));
        add(Item::Setting(name), values);
    }
    let namespaces: BTreeSet<_> = [old, new]
        .into_iter()
        .flat_map(DomainDef::metadata_namespaces)
        .collect();
    for namespace in namespaces {
        let values = |domain: &DomainDef| domain.metadata(namespace).map_or(vec![], flatten);
        let values = compare(&values(old), &values(new));
        add(Item::Metadata(namespace.into()), values);
    }
    for (old_device, new_device) in match_devices(old, new) {
        let values = |domain: &DomainDef, device: &Option<DeviceRef>| {
            let element = device.as_ref().and_then(|device| domain.device(device));
            element.map_or(vec![], flatten)
        };
        let values = compare(&values(old, &old_device), &values(new, &new_device));
        let item = Item::Device {
            old: old_device,
            new: new_device,
        };
        add(item, values);
    }
    changes
}

/// The settings of a running VM that will be different when it next starts.
///
/// `live` and `inactive` are what libvirt returns for them, after
/// `forget_host_choices` for `live`. What libvirt only fills in while the VM
/// runs does not count.
pub fn pending_changes(live: &DomainDef, inactive: &DomainDef) -> Vec<Change> {
    let running = live;
    let mut changes = diff(live, inactive);
    changes.retain_mut(|change| {
        match &change.item {
            Item::Setting(name) => {
                change
                    .values
                    .retain(|value| !is_runtime_setting(name, value));
            }
            Item::Metadata(_) => {}
            Item::Device { old, new } => {
                let device = |domain: &DomainDef, device: &Option<DeviceRef>| {
                    device
                        .as_ref()
                        .and_then(|device| domain.device(device))
                        .cloned()
                };
                let (live, inactive) = (device(live, old), device(inactive, new));
                let either = live.as_ref().or(inactive.as_ref());
                // libvirt adds the PCI ports that it needs.
                if either.is_some_and(|device| {
                    device.name() == "controller" && device.attribute("type") == Some("pci")
                }) {
                    return false;
                }
                if let (Some(device), Some(inactive)) = (&live, &inactive) {
                    change
                        .values
                        .retain(|value| !is_runtime_value(device, value));
                    if inactive.find("idmap").is_none() && has_automatic_idmap(running, device) {
                        change.values.retain(|value| !value.is_under("idmap"));
                    }
                }
            }
        }
        !change.values.is_empty()
    });
    changes
}

/// Takes out of a running VM what comes from the settings of the host or of a
/// virtual network: the address that a display listens on, and the connection,
/// VLAN and port profile of a network card. The values do not tell whether the user
/// chose them, but `original` does, which is the form for migration.
pub fn forget_host_choices(live: &mut DomainDef, original: &DomainDef) {
    for pair in match_devices(live, original) {
        let (Some(place), Some(place_in_original)) = pair else {
            continue;
        };
        let (Some(device), Some(original)) =
            (live.device_mut(&place), original.device(&place_in_original))
        else {
            continue;
        };
        match device.name() {
            "graphics" => {
                for path in ["@listen", "listen@address"] {
                    if original.get(path).is_none() {
                        device.set(path, None);
                    }
                }
            }
            "interface" if original.attribute("type") == Some("network") => {
                // With a bridge or a card of the host behind it, libvirt gives
                // it the type of that connection.
                if device.attribute("type") != Some("network") {
                    device.set("@type", Some("network"));
                    device.remove("source");
                    if let Some(own) = original.find("source") {
                        device.push(own.clone());
                    }
                }
                for name in ["vlan", "virtualport"] {
                    device.remove(name);
                    if let Some(own) = original.find(name) {
                        device.push(own.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_runtime_setting(name: &str, value: &ValueChange) -> bool {
    match name {
        // What the guest has at the moment. It changes right away.
        "@id" | "currentMemory" => true,
        // libvirt lists the vCPUs one by one after plugging one in.
        "resource" | "seclabel" | "iothreadids" | "vcpus" => value.new.is_none(),
        _ => false,
    }
}

fn is_runtime_value(live: &Element, value: &ValueChange) -> bool {
    let path = value.path.as_str();
    // Hot-plugging picks the address separately from the definition. libvirt
    // never picks an I/O port.
    if is_under(path, "address") && path != "address@iobase" {
        return true;
    }
    if path == "alias@name" {
        let ours = |name: &Option<String>| name.as_ref().is_some_and(|n| n.starts_with("ua-"));
        return !ours(&value.old) && !ours(&value.new);
    }
    let auto_port = live.attribute("autoport") == Some("yes") || value.new.as_deref() == Some("-1");
    if live.name() == "graphics" && matches!(path, "@port" | "@tlsPort" | "@websocket") {
        return auto_port;
    }
    // For what is connected to the network. It stands for the default.
    if path == "source@tls" && value.old.as_deref() == Some("no") {
        return value.new.is_none();
    }
    // The rest is about values that only the running VM has.
    if value.new.is_some() {
        // libvirt leaves the format out for an empty drive.
        return live.name() == "disk" && path == "driver@type" && live.find("source").is_none();
    }
    // The user can set these too, but what libvirt picks looks different.
    let old = value.old.as_deref().unwrap_or_default();
    let is_of_libvirt = |path: &str| path.contains("/libvirt/qemu/");
    match (live.name(), path) {
        // libvirt does not store names like these. The name of a vhost-user
        // card comes from Open vSwitch.
        ("interface", "target@dev") => {
            return live.attribute("type") == Some("vhostuser")
                || ["vnet", "macvtap", "macvlan"]
                    .iter()
                    .any(|prefix| old.starts_with(prefix));
        }
        ("channel", "source@path" | "source@mode") => {
            return live.attribute("type") == Some("pty")
                || live.get("source@path").is_none_or(is_of_libvirt);
        }
        ("graphics", "@socket" | "listen@socket") => return is_of_libvirt(old),
        // The address of the virtual network that the display listens on.
        ("graphics", "@listen" | "listen@address") => {
            return live.get("listen@type") == Some("network");
        }
        // The packages of distributions have it in different places. Only what
        // is certainly not from a package is the user's.
        ("filesystem", "binary@path") => {
            return old.ends_with("/virtiofsd")
                && !["/usr/local/", "/opt/", "/home/", "/root/"]
                    .iter()
                    .any(|folder| old.starts_with(folder));
        }
        // The app turns it on for its graphs, and only until the VM shuts down.
        ("memballoon", "stats@period") => return true,
        _ => {}
    }
    let paths: &[&str] = match live.name() {
        "disk" => &["source@index", "backingStore", "mirror", "target@tray"],
        "interface" => match live.attribute("type") {
            Some("network") => &[
                "source@portid",
                "source@bridge",
                "source@dev",
                "source@mode",
            ],
            _ => &[],
        },
        // Everywhere else, the user has chosen the path.
        "serial" | "parallel" | "console" if live.attribute("type") == Some("pty") => {
            &["@tty", "source@path"]
        }
        "channel" => &["target@state"],
        "tpm" => &["backend/profile@name"],
        // What virtio-mem and virtio-pmem have right now, and where. An address
        // of the user is in the definition too.
        "memory" => &["target/current", "target/address"],
        // Without the IDs, the address is what the user has chosen.
        "hostdev"
            if live.attribute("type") == Some("usb") && live.get("source/vendor@id").is_some() =>
        {
            &["source/address"]
        }
        _ => &[],
    };
    paths.iter().any(|runtime| is_under(path, runtime))
}

/// Whether libvirt may have added the `<idmap>` of a virtiofs folder itself.
///
/// It does so when a VM without one starts and libvirt does not run as root.
/// The first ID in the VM is then the user, and the others are the subordinate
/// IDs of the user, if there are any. A user can write the same by hand, and
/// nothing in the XML tells who did it.
fn has_automatic_idmap(domain: &DomainDef, device: &Element) -> bool {
    let root = domain.element();
    // Only libvirt as root gives a VM a user of its own.
    let runs_as_root = root
        .all("seclabel")
        .any(|label| label.attribute("model") == Some("dac"));
    let Some(idmap) = device.find("idmap") else {
        return false;
    };
    let is_automatic = |name| {
        let mut entries = idmap.all(name);
        let user = entries.next().is_some_and(|entry| {
            entry.attribute("start") == Some("0") && entry.attribute("count") == Some("1")
        });
        let others = entries
            .next()
            .is_none_or(|entry| entry.attribute("start") == Some("1"));
        user && others && entries.next().is_none()
    };
    device.name() == "filesystem"
        && root.attribute("id").is_some()
        && !runs_as_root
        && is_automatic("uid")
        && is_automatic("gid")
}

/// Two people changed the same thing. Has what the other one changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict(pub Vec<Change>);

/// Makes the changes from `base` to `edited` in `current`, which may have
/// changed since `base` was read.
pub fn merge(
    base: &DomainDef,
    edited: &DomainDef,
    current: &DomainDef,
) -> Result<DomainDef, Conflict> {
    let theirs = diff(base, current);
    if theirs.is_empty() {
        return Ok(edited.clone());
    }
    let ours = diff(base, edited);
    let added = |changes: &[Change], domain: &DomainDef| -> Vec<Option<String>> {
        changes
            .iter()
            .filter_map(|change| match &change.item {
                Item::Device {
                    old: None,
                    new: Some(device),
                } => domain.device(device).map(device_key),
                _ => None,
            })
            .collect()
    };
    let our_keys = added(&ours, edited);
    let conflicts: Vec<_> = theirs
        .iter()
        .filter(|change| match &change.item {
            Item::Device {
                old: None,
                new: Some(device),
            } => {
                let key = current.device(device).and_then(device_key);
                key.is_some() && our_keys.contains(&key)
            }
            Item::Device { old, .. } => ours
                .iter()
                .any(|ours| matches!(&ours.item, Item::Device { old: other, .. } if other == old)),
            item => ours.iter().any(|ours| ours.item == *item),
        })
        .cloned()
        .collect();
    if !conflicts.is_empty() {
        return Err(Conflict(conflicts));
    }

    let mut result = current.clone();
    let places: HashMap<DeviceRef, DeviceRef> = match_devices(base, current)
        .into_iter()
        .filter_map(|(base, current)| Some((base?, current?)))
        .collect();
    let mut removed = Vec::new();
    let mut new_devices = Vec::new();
    for change in &ours {
        match &change.item {
            Item::Setting(name) => copy_setting(edited, &mut result, name),
            Item::Metadata(namespace) => {
                result.set_metadata(namespace, edited.metadata(namespace).cloned());
            }
            Item::Device { old, new } => {
                let place = old.as_ref().and_then(|old| places.get(old));
                let new = new.as_ref().and_then(|new| edited.device(new)).cloned();
                match (place, new) {
                    (Some(place), Some(new)) => {
                        if let Some(element) = result.device_mut(place) {
                            *element = new;
                        }
                    }
                    (Some(place), None) => removed.push(place.clone()),
                    (None, Some(new)) => new_devices.push(new),
                    (None, None) => {}
                }
            }
        }
    }
    // From the end, so that the other places stay right.
    removed.sort_by_key(|device| std::cmp::Reverse(device.index));
    for device in &removed {
        result.remove_device(device);
    }
    for device in new_devices {
        result.add_device(device);
    }
    Ok(result)
}

/// Gives a part of `current` the values that it has in `old` again.
///
/// `change` is one of the changes from `old` to `current`. With `paths`, only
/// the values at or under those go back.
pub fn undo(old: &DomainDef, current: &mut DomainDef, change: &Change, paths: Option<&[&str]>) {
    let values: Vec<_> = change
        .values
        .iter()
        .filter(|value| {
            paths.is_none_or(|paths| paths.iter().any(|path| is_under(&value.path, path)))
        })
        .collect();
    match &change.item {
        Item::Setting(name) => {
            let simple = values.iter().all(|value| !value.path.contains('['));
            if (paths.is_some() || simple) && has_parts(old, current, name) {
                let empty = Element::new(name);
                let old = old.element().find(name);
                let root = current.element_mut();
                let is_new = root.find(name).is_none();
                if is_new {
                    root.insert_in_order(empty.clone(), DOMAIN_ORDER);
                }
                let element = root.find_or_add(name);
                for value in &values {
                    match old {
                        Some(old) if !is_new => put_back(old, element, value),
                        // Half of a `vcpupin` would not be valid.
                        _ => put_back_child(old.unwrap_or(&empty), element, &value.path),
                    }
                }
                if old.is_none() && element.is_empty() {
                    root.remove(name);
                }
            } else {
                copy_setting(old, current, name);
            }
        }
        Item::Metadata(namespace) => {
            current.set_metadata(namespace, old.metadata(namespace).cloned());
        }
        Item::Device {
            old: None,
            new: Some(new),
        } => {
            current.remove_device(new);
        }
        Item::Device {
            old: Some(device),
            new: None,
        } => {
            if let Some(device) = old.device(device) {
                let mut wanted = without_runtime_parts(device);
                if has_automatic_idmap(old, device) {
                    wanted.remove("idmap");
                }
                current.add_device(wanted);
            }
        }
        Item::Device {
            old: Some(old_device),
            new: Some(new),
        } => {
            if let (Some(old), Some(element)) = (old.device(old_device), current.device_mut(new)) {
                if values
                    .iter()
                    .any(|value| needs_other_address(old, element, &value.path))
                {
                    // libvirt picks a new one.
                    element.remove("address");
                }
                values
                    .iter()
                    .for_each(|value| put_back(old, element, value));
                let is_usb = Controller(&*element).is_usb();
                if is_usb
                    && values
                        .iter()
                        .any(|v| v.path == "@model" || v.path == "@ports")
                {
                    current.free_usb_ports(new);
                }
            }
        }
        Item::Device {
            old: None,
            new: None,
        } => {}
    }
}

/// For going back to an old choice. `old` is from before another choice was
/// made, and `after` from right after that. The result is `old` with what
/// changed from `after` to `now`, as far as it still fits to the old choice:
/// `plain` is `now` with the old choice, but without what the other one lost.
pub fn go_back(
    old: &DomainDef,
    after: &DomainDef,
    now: &DomainDef,
    plain: &DomainDef,
) -> DomainDef {
    let mut result = old.clone();
    let ours = diff(after, now);
    if ours.is_empty() {
        return result;
    }
    let (in_result, in_plain) = (places(after, old), places(now, plain));
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for change in &ours {
        // Values that the old choice cannot have are not in `plain`.
        let fits = |values: &Values| -> Vec<ValueChange> {
            let find = |path: &str| values.iter().find(|(other, _)| other == path);
            change
                .values
                .iter()
                .filter(|value| find(&value.path).map(|(_, value)| value) == value.new.as_ref())
                // `undo` looks from the other side.
                .map(|value| ValueChange {
                    path: value.path.clone(),
                    old: value.new.clone(),
                    new: value.old.clone(),
                })
                .collect()
        };
        let (item, values) = match &change.item {
            Item::Setting(name) => (change.item.clone(), fits(&setting_values(plain, name))),
            Item::Metadata(_) => (change.item.clone(), change.values.clone()),
            Item::Device {
                old: Some(before),
                new: None,
            } => {
                removed.extend(in_result.get(before).cloned());
                continue;
            }
            Item::Device {
                old: None,
                new: Some(new),
            } => {
                let device = now.device(new).filter(|_| in_plain.contains_key(new));
                added.extend(device.cloned());
                continue;
            }
            Item::Device {
                old: Some(before),
                new: Some(new),
            } => {
                let (Some(place), Some(device)) = (
                    in_result.get(before),
                    in_plain.get(new).and_then(|place| plain.device(place)),
                ) else {
                    continue;
                };
                let item = Item::Device {
                    old: Some(new.clone()),
                    new: Some(place.clone()),
                };
                (item, fits(&flatten(device)))
            }
            Item::Device {
                old: None,
                new: None,
            } => continue,
        };
        if values.is_empty() {
            continue;
        }
        let paths: Vec<_> = values.iter().map(|value| value.path.clone()).collect();
        let paths: Vec<_> = paths.iter().map(String::as_str).collect();
        undo(now, &mut result, &Change { item, values }, Some(&paths));
    }
    // From the end, so that the other places stay right.
    removed.sort_by_key(|device| std::cmp::Reverse(device.index));
    for device in &removed {
        result.remove_device(device);
    }
    for device in added {
        result.add_device(device);
    }
    result.keep_what_others_need(plain);
    result
}

/// Where the devices of `from` are in `to`, which is the same VM with another
/// choice for one device. That one can look like another device.
fn places(from: &DomainDef, to: &DomainDef) -> HashMap<DeviceRef, DeviceRef> {
    let pairs = match_devices(from, to);
    let is_new = |place: &DeviceRef| {
        let mut pairs = pairs.iter();
        pairs.any(|(old, new)| old.is_none() && new.as_ref() == Some(place))
    };
    let pairs = pairs.iter().filter_map(|(old, new)| {
        let old = old.clone()?;
        let new = new.clone().or_else(|| Some(old.clone()).filter(is_new))?;
        Some((old, new))
    });
    pairs.collect()
}

/// Undoes everything that `changes` finds, which is called again after each
/// step, because the places of the devices can move.
pub fn undo_all(
    old: &DomainDef,
    current: &mut DomainDef,
    changes: impl Fn(&DomainDef) -> Vec<Change>,
) {
    let mut skip = 0;
    let mut found = changes(current);
    while let Some(change) = found.get(skip) {
        undo(old, current, change, None);
        let left = changes(current);
        // Such as an address, which libvirt picks.
        if left.len() >= found.len() {
            skip += 1;
        }
        found = left;
    }
}

/// Whether the address of `current` may be wrong once the value at `path` is
/// that of `old` again. An ISA serial port cannot have a PCI address, and most
/// sound cards cannot be on a USB bus. The forms forget the address with the
/// same values.
fn needs_other_address(old: &Element, current: &Element, path: &str) -> bool {
    match path {
        "@model" | "target@bus" | "target@type" => true,
        // Another place would give the network card a new name in the guest.
        "model@type" if old.name() == "interface" => {
            old.get("address@type") != current.get("address@type")
        }
        "model@type" => true,
        _ => false,
    }
}

/// Whether single values of a setting can go back. If one side does not have
/// it, that only works for an element that just holds others, such as
/// `features`. Others need their attributes or text to be valid.
fn has_parts(old: &DomainDef, current: &DomainDef, name: &str) -> bool {
    let list = |domain: &DomainDef| domain.element().all(name).cloned().collect::<Vec<_>>();
    match (list(old).as_slice(), list(current).as_slice()) {
        ([_], [_]) => true,
        ([only], []) | ([], [only]) => {
            only.attributes().next().is_none() && only.text().trim().is_empty()
        }
        _ => false,
    }
}

fn put_back(old: &Element, current: &mut Element, value: &ValueChange) {
    let path = value.path.as_str();
    if put_back_by_key(old, current, path) {
        return;
    }
    let is_text = !path.is_empty() && !path.contains('@');
    // Elements that come in numbers or have no value go back as a whole.
    if path.contains('[') || (is_text && current.get(path).or(old.get(path)).is_none()) {
        put_back_child(old, current, path);
    } else if matches!(old.name(), "memory" | "currentMemory" | "maxMemory") && path.is_empty() {
        // The text only makes sense with its unit.
        current.put(old.clone());
    } else {
        if path == "address@iobase" && value.old.is_some() {
            // The rest of the address may be gone or for another bus.
            current.set("address@type", old.get("address@type"));
        }
        current.set(path, value.old.as_deref());
    }
}

/// Puts back everything in the direct children that `path` starts with.
fn put_back_child(old: &Element, current: &mut Element, path: &str) {
    let name = &path[..path.find(['/', '@', '[']).unwrap_or(path.len())];
    current.remove_all(|child| child.name() == name);
    for child in old.all(name) {
        current.push(child.clone());
    }
}

/// Puts back the one element that a path such as `feature[acpi]@policy` is
/// about, and leaves the others of its name alone. Returns whether the path has
/// a key like that.
fn put_back_by_key(old: &Element, current: &mut Element, path: &str) -> bool {
    let Some((start, (key, _))) = path
        .split_once('[')
        .and_then(|(start, rest)| Some((start, rest.split_once(']')?)))
    else {
        return false;
    };
    let (parent, name) = start.rsplit_once('/').unwrap_or(("", start));
    let is_it = |child: &Element| child.name() == name && element_key(child) == Some(key);
    let old_parent = old.find(parent);
    let wanted: Vec<_> = old_parent
        .into_iter()
        .flat_map(Element::elements)
        .filter(|child| is_it(child))
        .cloned()
        .collect();
    let is_there = |parent: &Element| parent.elements().any(is_it);
    if wanted.is_empty() && !current.find(parent).is_some_and(is_there) {
        // Already gone, or the number of an element without a key.
        return matches!(name, "feature" | "timer");
    }
    let element = current.find_or_add(parent);
    element.remove_all(is_it);
    for child in wanted {
        element.push(child);
    }
    if old_parent.is_none() && element.is_empty() {
        current.remove_options([parent]);
    }
    true
}

/// The values of a device, each as if it was only in the running VM.
fn as_removed(device: &Element) -> impl Iterator<Item = ValueChange> {
    flatten(device)
        .into_iter()
        .map(|(path, value)| ValueChange {
            path,
            old: Some(value),
            new: None,
        })
}

/// The values of a device that do not come from libvirt while the VM runs.
/// They are the same in the running VM and in its definition.
fn lasting_values(device: &Element) -> Vec<ValueChange> {
    as_removed(device)
        .filter(|value| !is_runtime_value(device, value))
        .collect()
}

/// What to define so that a running VM gets this device again.
fn without_runtime_parts(device: &Element) -> Element {
    let mut result = device.clone();
    let values: Vec<_> = as_removed(device)
        .filter(|value| is_runtime_value(device, value) && !is_under(&value.path, "address"))
        .collect();
    for value in &values {
        let end = value.path.find('[').unwrap_or(value.path.len());
        if value.path.contains(['@', '[']) {
            result.set(&value.path[..end], None);
        } else {
            result.remove_options([value.path.as_str()]);
        }
    }
    for name in ["alias", "backingStore", "mirror"] {
        if values.iter().any(|value| is_under(&value.path, name)) {
            result.remove(name);
        }
    }
    result
}

fn copy_setting(from: &DomainDef, to: &mut DomainDef, name: &str) {
    if let Some(attribute) = name.strip_prefix('@') {
        let value = from.element().attribute(attribute).map(str::to_owned);
        to.element_mut().set(name, value.as_deref());
        return;
    }
    let new: Vec<_> = from.element().all(name).cloned().collect();
    let root = to.element_mut();
    if let ([new], 1) = (new.as_slice(), root.all(name).count()) {
        root.replace(name, new.clone(), DOMAIN_ORDER);
        return;
    }
    root.remove_all(|child| child.name() == name);
    for element in new {
        root.insert_in_order(element, DOMAIN_ORDER);
    }
}

/// In the order of the definitions.
fn setting_names(old: &DomainDef, new: &DomainDef) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for domain in [old, new] {
        let root = domain.element();
        let attributes = root.attributes().map(|(name, _)| format!("@{name}"));
        let elements = root
            .elements()
            .map(|child| child.name().to_owned())
            .filter(|name| name != "devices" && name != "metadata");
        for name in attributes.chain(elements) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

type Values = Vec<(String, String)>;

fn setting_values(domain: &DomainDef, name: &str) -> Values {
    let root = domain.element();
    if let Some(attribute) = name.strip_prefix('@') {
        return root
            .attribute(attribute)
            .map(|value| (String::new(), value.to_owned()))
            .into_iter()
            .collect();
    }
    let mut values = Values::new();
    for (index, element) in root.all(name).enumerate() {
        let mut path = String::new();
        if index > 0 {
            path = format!("[{}]", index + 1);
        }
        flatten_into(element, &path, &mut values);
    }
    values
}

fn compare(old: &Values, new: &Values) -> Vec<ValueChange> {
    let find = |values: &Values, path: &str| {
        let found = values.iter().find(|(other, _)| other == path);
        found.map(|(_, value)| value.clone())
    };
    let removed_or_changed = old.iter().map(|(path, value)| ValueChange {
        path: path.clone(),
        old: Some(value.clone()),
        new: find(new, path),
    });
    let added = new
        .iter()
        .filter(|(path, _)| find(old, path).is_none())
        .map(|(path, value)| ValueChange {
            path: path.clone(),
            old: None,
            new: Some(value.clone()),
        });
    removed_or_changed
        .chain(added)
        .filter(|value| value.old != value.new)
        .collect()
}

/// Every attribute and text with its path.
fn flatten(element: &Element) -> Values {
    let mut values = Values::new();
    flatten_into(element, "", &mut values);
    values
}

/// What tells an element from others of the same name.
fn element_key(element: &Element) -> Option<&str> {
    match element.name() {
        "feature" | "timer" => element.attribute("name"),
        "cell" => element.attribute("id"),
        _ => None,
    }
}

fn flatten_into(element: &Element, path: &str, values: &mut Values) {
    let before = values.len();
    let size = matches!(element.name(), "memory" | "currentMemory" | "maxMemory")
        .then(|| read_size(element, "KiB"))
        .flatten();
    for (name, value) in element.attributes() {
        if size.is_none() || name != "unit" {
            values.push((format!("{path}@{name}"), value.into()));
        }
    }
    if let Some(size) = size {
        values.push((path.into(), format!("{} KiB", size.div_ceil(1024))));
    } else if !element.text().trim().is_empty() {
        values.push((path.into(), element.text().into()));
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for child in element.elements() {
        let mut step = child.name().to_owned();
        if let Some(key) = element_key(child) {
            step += &format!("[{key}]");
        }
        let count = counts.entry(step.clone()).or_insert(0);
        *count += 1;
        if *count > 1 {
            step += &format!("[{count}]");
        }
        let separator = if path.is_empty() || path.ends_with('/') {
            ""
        } else {
            "/"
        };
        flatten_into(child, &format!("{path}{separator}{step}"), values);
    }
    if values.len() == before {
        values.push((path.into(), String::new()));
    }
}

/// The same device in two definitions. One side is missing when it is only in
/// the other.
pub type Pair = (Option<DeviceRef>, Option<DeviceRef>);

/// Finds out which device in `new` is which in `old`.
pub fn match_devices(old: &DomainDef, new: &DomainDef) -> Vec<Pair> {
    let mut tags: Vec<&str> = DEVICE_ORDER.to_vec();
    for device in old.devices().chain(new.devices()) {
        if !tags.contains(&device.name()) {
            tags.push(device.name());
        }
    }
    tags.into_iter()
        .flat_map(|tag| match_tag(old, new, tag))
        .collect()
}

fn match_tag(old: &DomainDef, new: &DomainDef, tag: &str) -> Vec<Pair> {
    let list = |domain: &DomainDef| -> Vec<Element> {
        let devices = domain.devices().filter(|device| device.name() == tag);
        devices.cloned().collect()
    };
    let (old, new) = (list(old), list(new));
    let mut matches: Vec<Option<usize>> = vec![None; old.len()];
    let mut taken = vec![false; new.len()];
    // From the surest sign to the weakest.
    let signs: [fn(&Element) -> Option<String>; 6] = [
        // Several devices can have the same key.
        |device| {
            let place = device.get("source/address@device")?;
            let bus = device.get("source/address@bus")?;
            Some(format!("{} {bus} {place}", device_key(device)?))
        },
        |device| {
            let address = device.find("address").map(flatten);
            let values = lasting_values(device);
            Some(format!("{} {address:?} {values:?}", device_key(device)?))
        },
        device_key,
        second_key,
        |device| Some(format!("{:?}", flatten(device))),
        |device| Some(format!("{:?}", lasting_values(device))),
    ];
    for sign in signs {
        for (old, place) in old.iter().zip(&mut matches) {
            let (None, Some(key)) = (&place, sign(old)) else {
                continue;
            };
            let same = new
                .iter()
                .enumerate()
                .find(|(index, new)| !taken[*index] && sign(new).as_ref() == Some(&key));
            if let Some((index, _)) = same {
                *place = Some(index);
                taken[index] = true;
            }
        }
    }
    // Most VMs have one graphics card. A different one is a change to it.
    let mut left_old = matches.iter_mut().filter(|place| place.is_none());
    let mut left_new = (0..new.len()).filter(|index| !taken[*index]);
    if let (Some(place), None, Some(index), None) = (
        left_old.next(),
        left_old.next(),
        left_new.next(),
        left_new.next(),
    ) && !comes_in_numbers(tag)
    {
        *place = Some(index);
        taken[index] = true;
    }
    let device = |index| DeviceRef::new(tag, index);
    let mut pairs: Vec<Pair> = matches
        .iter()
        .enumerate()
        .map(|(old, new)| (Some(device(old)), new.map(device)))
        .collect();
    pairs.extend(
        (0..new.len())
            .filter(|index| !taken[*index])
            .map(|index| (None, Some(device(index)))),
    );
    pairs
}

/// Whether two different ones are two devices, and not a change to one.
fn comes_in_numbers(tag: &str) -> bool {
    matches!(
        tag,
        "disk"
            | "controller"
            | "interface"
            | "filesystem"
            | "channel"
            | "hostdev"
            | "redirdev"
            | "input"
            | "serial"
            | "parallel"
            | "shmem"
            | "memory"
    )
}

/// What identifies a device in its VM, if anything does.
fn device_key(device: &Element) -> Option<String> {
    let get = |path| device.get(path).map(str::to_owned);
    match device.name() {
        "disk" => get("target@dev"),
        "interface" => get("mac@address").map(|mac| mac.to_ascii_lowercase()),
        "filesystem" => get("target@dir"),
        "channel" => get("target@name"),
        "graphics" => get("@type"),
        "controller" => {
            // The parts of a USB 2 controller share its index.
            let part = get("master@startport").unwrap_or_default();
            Some(format!("{} {} {part}", get("@type")?, get("@index")?))
        }
        "serial" | "parallel" | "console" => get("target@port"),
        // It has no bus, and a VM often has a keyboard and a mouse of this type.
        "input" if device.attribute("type") == Some("evdev") => {
            Some(format!("evdev {}", get("source@dev")?))
        }
        "input" if device.attribute("type") == Some("passthrough") => {
            Some(format!("passthrough {}", get("source@evdev")?))
        }
        "input" => Some(format!("{} {}", get("@type")?, get("@bus")?)),
        "hostdev" => {
            let source = device.find("source")?;
            if let (Some(vendor), Some(product)) =
                (source.get("vendor@id"), source.get("product@id"))
            {
                return Some(format!("{vendor} {product}"));
            }
            Some(source.find("address")?.to_string())
        }
        _ => None,
    }
}

fn second_key(device: &Element) -> Option<String> {
    match device.name() {
        "disk" => {
            let source = device.find("source")?;
            let names = ["file", "dev", "volume", "name"];
            names
                .iter()
                .find_map(|name| source.attribute(name))
                .map(str::to_owned)
        }
        "hostdev" | "controller" | "filesystem" | "channel" => None,
        _ => {
            let address = flatten(device.find("address")?);
            Some(format!("{address:?}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{DiskBus, DiskSource, NicSource};
    use crate::{AppData, Interface, NicModel};

    const LIVE: &str = include_str!("../tests/golden/virsh-devices-live.xml");
    const INACTIVE: &str = include_str!("../tests/golden/virsh-devices-inactive.xml");

    fn inactive() -> DomainDef {
        DomainDef::parse(INACTIVE).unwrap()
    }

    /// Two forms of a VM that runs since a moment ago, as the provider
    /// compares them. The form for migration is like the saved one there.
    fn running(live: &str, inactive: &str) -> [DomainDef; 2] {
        let [mut live, inactive] = [live, inactive].map(|xml| DomainDef::parse(xml).unwrap());
        forget_host_choices(&mut live, &inactive);
        [live, inactive]
    }

    /// `item: path old → new` for every value.
    fn describe(changes: &[Change]) -> Vec<String> {
        changes
            .iter()
            .flat_map(|change| {
                let item = match &change.item {
                    Item::Setting(name) => name.clone(),
                    Item::Metadata(_) => "metadata".into(),
                    Item::Device { old, new } => {
                        let device = old.as_ref().or(new.as_ref()).unwrap();
                        format!("{} {}", device.tag, device.index)
                    }
                };
                change.values.iter().map(move |value| {
                    let text = |value: &Option<String>| value.clone().unwrap_or("-".into());
                    let (old, new) = (text(&value.old), text(&value.new));
                    format!("{item}: {} {old} → {new}", value.path)
                })
            })
            .collect()
    }

    #[test]
    fn values_are_compared_and_not_text() {
        let old = "<domain type='kvm'><memory unit='GiB'>1</memory><!-- x -->\
                   <features><acpi/></features><cpu><feature name='a' policy='require'/>\
                   <feature name='b' policy='require'/></cpu></domain>";
        let new = "<domain type=\"kvm\">\n <cpu><feature policy='require' name='b'/>\n</cpu>\
                   <features><acpi/><apic/></features><memory>1048576</memory></domain>";
        let [old, new] = [old, new].map(|xml| DomainDef::parse(xml).unwrap());
        assert_eq!(
            describe(&diff(&old, &new)),
            [
                "features: apic - → ",
                "cpu: feature[a]@name a → -",
                "cpu: feature[a]@policy require → -",
            ]
        );
    }

    #[test]
    fn changes_are_grouped_by_device() {
        let old = inactive();
        let mut new = old.clone();
        new.set_vcpus(2, 4);
        new.interfaces_mut().next().unwrap().set_link_up(false);
        let cdrom = DeviceRef::new("disk", 1);
        new.set_disk_bus(&cdrom, DiskBus::Scsi);
        new.remove_device(&DeviceRef::new("watchdog", 0));
        let mut disks = new.disks_mut();
        disks
            .next()
            .unwrap()
            .set_source(Some(&DiskSource::File("/new.qcow2".into())));
        drop(disks);
        new.set_app_data(&AppData {
            favourite: true,
            ..AppData::default()
        });
        let changes = diff(&old, &new);
        let text = describe(&changes);
        for expected in [
            "vcpu: @current 1 → 2",
            "disk 0: source@file /var/lib/libvirt/images/data.qcow2 → /new.qcow2",
            "disk 1: target@bus sata → scsi",
            "interface 0: link@state - → down",
            "metadata: vc:favourite - → ",
            "watchdog 0: @model i6300esb → -",
        ] {
            assert!(
                text.iter().any(|line| line == expected),
                "{expected}: {text:#?}"
            );
        }
        assert_eq!(changes.len(), 6, "{text:#?}");
        assert!(changes.iter().any(Change::is_removed_device));
    }

    #[test]
    fn a_new_mac_address_is_not_a_new_card() {
        let old = inactive();
        let mut new = old.clone();
        let mut nics = new.interfaces_mut();
        nics.next().unwrap().set_mac(Some("52:54:00:00:00:01"));
        drop(nics);
        let changes = diff(&old, &new);
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].is_added_device() && !changes[0].is_removed_device());
    }

    #[test]
    fn a_vm_that_just_started_has_nothing_pending() {
        let pairs = [
            (LIVE, INACTIVE),
            (
                include_str!("../tests/golden/virsh-linux-live.xml"),
                include_str!("../tests/golden/virsh-linux-inactive.xml"),
            ),
            (
                include_str!("../tests/golden/virsh-windows-live.xml"),
                include_str!("../tests/golden/virsh-windows-inactive.xml"),
            ),
        ];
        for (live, inactive) in pairs {
            let [live, inactive] = running(live, inactive);
            let mut changes = pending_changes(&live, &inactive);
            // The provider asks libvirt for the processor in another way.
            changes.retain(|change| change.item != Item::Setting("cpu".into()));
            assert!(changes.is_empty(), "{:#?}", describe(&changes));
        }
    }

    #[test]
    fn real_changes_are_pending() {
        let [live, mut inactive] = running(LIVE, INACTIVE);
        inactive.set_cpu(&crate::CpuModel::HostPassthrough);
        let nic = Interface::new(&NicSource::Bridge("br0".into()), NicModel::Virtio);
        inactive.add_device(nic.0);
        inactive.set_title(Some("New"));
        inactive.videos_mut().next().unwrap().set_heads(Some(4));
        let changes = pending_changes(&live, &inactive);
        let items: Vec<_> = changes
            .iter()
            .map(|change| match &change.item {
                Item::Setting(name) => name.as_str(),
                _ => change.device_tag().unwrap(),
            })
            .collect();
        assert_eq!(items, ["cpu", "title", "interface", "video"]);
    }

    #[test]
    fn the_default_encryption_of_a_port_is_not_pending() {
        let serial = |tls: &str| {
            let xml = format!(
                "<domain><devices><serial type='tcp'>\
                 <source mode='bind' host='127.0.0.1' service='4555'{tls}/>\
                 <target port='0'/></serial></devices></domain>"
            );
            DomainDef::parse(&xml).unwrap()
        };
        let (none, off, on) = (serial(""), serial(" tls='no'"), serial(" tls='yes'"));
        assert_eq!(pending_changes(&off, &none), []);
        assert_eq!(pending_changes(&on, &none).len(), 1);
        assert_eq!(pending_changes(&off, &on).len(), 1);
    }

    /// The definition of `devices`, and what a VM that runs with them has.
    fn started(devices: &[&str]) -> [DomainDef; 2] {
        let running = devices.iter().enumerate().map(|(index, device)| {
            let end = device.rfind("</").unwrap();
            let (start, end) = device.split_at(end);
            format!("{start}<alias name='x{index}'/>{end}")
        });
        [running.collect(), devices.concat()].map(|devices: String| {
            DomainDef::parse(format!("<domain><devices>{devices}</devices></domain>")).unwrap()
        })
    }

    #[test]
    fn devices_without_a_key_find_their_partner() {
        let evdev = |name: &str| {
            format!("<input type='evdev'><source dev='/dev/input/by-id/{name}'/></input>")
        };
        let forward = |ip: &str| {
            format!(
                "<channel type='null'><target type='guestfwd' address='{ip}' port='4600'/></channel>"
            )
        };
        let iscsi = |lun: u8| {
            format!(
                "<hostdev mode='subsystem' type='scsi'><source protocol='iscsi' name='iqn/{lun}'>\
                 <host name='example.org' port='3260'/></source></hostdev>"
            )
        };
        let epc = "<memory model='sgx-epc'><target><size unit='KiB'>16384</size></target></memory>";
        let pairs = [
            [evdev("keyboard"), evdev("mouse")],
            [forward("10.0.2.1"), forward("10.0.2.5")],
            [iscsi(1), iscsi(2)],
            [epc.into(), epc.into()],
            ["sb16", "pcspk"].map(|model| format!("<sound model='{model}'></sound>")),
        ];
        for [first, second] in &pairs {
            let [live, inactive] = started(&[first, second]);
            assert_eq!(describe(&pending_changes(&live, &inactive)), [""; 0]);
            // Only the one that is gone waits.
            let [_, inactive] = started(&[second]);
            let changes = pending_changes(&live, &inactive);
            assert_eq!(changes.len(), 1, "{:#?}", describe(&changes));
            assert!(changes[0].is_removed_device());
        }

        // The running VM also knows where the memory is.
        let dimm = |slot: u8, base: &str| {
            format!(
                "<memory model='dimm'><target><size unit='KiB'>131072</size></target>\
                 <address type='dimm' slot='{slot}'{base}/></memory>"
            )
        };
        let (first, second) = (dimm(0, " base='0x1'"), dimm(1, " base='0x2'"));
        let [live, _] = started(&[&first, &second]);
        let [_, inactive] = started(&[&dimm(0, ""), &dimm(1, "")]);
        assert_eq!(describe(&pending_changes(&live, &inactive)), [""; 0]);

        // A socket of libvirt's own.
        let [live, _] = started(&["<channel type='unix'><source mode='bind' \
                                   path='/run/libvirt/qemu/channel/1-vm/x'/>\
                                   <target type='virtio' state='disconnected'/></channel>"]);
        let [_, inactive] = started(&["<channel type='unix'><target type='virtio'/></channel>"]);
        assert_eq!(describe(&pending_changes(&live, &inactive)), [""; 0]);
    }

    #[test]
    fn a_change_to_a_host_input_device_is_not_a_new_one() {
        let evdev = |name: &str, more: &str| {
            format!("<input type='evdev'><source dev='/dev/input/{name}'{more}/></input>")
        };
        let [live, _] = started(&[&evdev("event1", ""), &evdev("event2", "")]);
        let [_, inactive] = started(&[&evdev("event1", ""), &evdev("event2", " grab='all'")]);
        assert_eq!(
            describe(&pending_changes(&live, &inactive)),
            ["input 1: source@grab - → all"]
        );
        let [_, inactive] = started(&[&evdev("event1", ""), &evdev("event3", "")]);
        let changes = pending_changes(&live, &inactive);
        assert_eq!(changes.len(), 2, "{:#?}", describe(&changes));
        assert!(changes[0].is_removed_device() && changes[1].is_added_device());
    }

    #[test]
    fn removing_one_of_two_similar_devices_removes_that_one() {
        let input = |name: &str| {
            format!(
                "<input type='passthrough' bus='virtio'><source evdev='/dev/input/{name}'/></input>"
            )
        };
        let usb = |source: &str, more: &str| {
            format!(
                "<hostdev mode='subsystem' type='usb'><source><vendor id='0x1234'/>\
                 <product id='0x5678'/>{source}</source>{more}</hostdev>"
            )
        };
        let at = |device: u8| format!("<address bus='1' device='{device}'/>");
        let tablet = |port: u8| {
            format!(
                "<input type='tablet' bus='usb'><address type='usb' bus='0' port='{port}'/></input>"
            )
        };
        let pairs = [
            [input("event1"), input("event2")],
            [usb(&at(2), ""), usb(&at(3), "")],
            [tablet(1), tablet(2)],
        ];
        for [first, second] in &pairs {
            let [live, both] = started(&[first, second]);
            assert_eq!(describe(&pending_changes(&live, &both)), [""; 0]);
            for (gone, stays) in [(0, second), (1, first)] {
                let [_, inactive] = started(&[stays]);
                for changes in [diff(&both, &inactive), pending_changes(&live, &inactive)] {
                    assert_eq!(changes.len(), 1, "{:#?}", describe(&changes));
                    assert!(changes[0].is_removed_device());
                    let Item::Device { old: Some(old), .. } = &changes[0].item else {
                        panic!("{changes:?}");
                    };
                    assert_eq!(old.index, gone);
                }
            }
        }

        // The one that stays can change at the same time.
        let [live, _] = started(&[&usb(&at(2), ""), &usb(&at(3), "")]);
        let [_, inactive] = started(&[&usb(&at(3), "<boot order='1'/>")]);
        assert_eq!(
            match_devices(&live, &inactive)[0].1,
            None,
            "the first one is gone"
        );

        // libvirt adds the address to a device that is saved without it.
        let [live, _] = started(&[&usb(&at(2), "")]);
        let [_, inactive] = started(&[&usb("", "")]);
        assert_eq!(describe(&pending_changes(&live, &inactive)), [""; 0]);
    }

    /// A VM with a virtiofs folder. It runs if it has `root`.
    fn with_folder(root: &str, idmap: &str) -> DomainDef {
        let id = if root.is_empty() { "" } else { " id='1'" };
        DomainDef::parse(format!(
            "<domain{id}><devices><filesystem type='mount'><driver type='virtiofs'/>\
             <source dir='/srv'/>{idmap}<target dir='share'/></filesystem></devices>{root}</domain>"
        ))
        .unwrap()
    }

    /// From libvirt 12.0, as a normal user and as root.
    const AS_USER: &str = "<!-- no label -->";
    const AS_ROOT: &str = "<seclabel type='dynamic' model='dac' relabel='yes'/>";
    const IDMAP: &str = "<idmap><uid start='0' target='1000' count='1'/>\
                         <uid start='1' target='100000' count='65536'/>\
                         <gid start='0' target='1000' count='1'/>\
                         <gid start='1' target='100000' count='65536'/></idmap>";

    #[test]
    fn the_idmap_that_libvirt_adds_is_not_pending() {
        let saved = with_folder("", "");
        let alone = "<idmap><uid start='0' target='1000' count='1'/>\
                     <gid start='0' target='1000' count='1'/></idmap>";
        for idmap in [IDMAP, alone] {
            let live = with_folder(AS_USER, idmap);
            assert_eq!(describe(&pending_changes(&live, &saved)), [""; 0]);

            // Undoing the removal of the folder does not store it either.
            let mut edited = saved.clone();
            edited.remove_device(&DeviceRef::new("filesystem", 0));
            undo_all(&live, &mut edited, |edited| pending_changes(&live, edited));
            assert_eq!(describe(&diff(&saved, &edited)), [""; 0]);
        }
        // Other changes to the folder still count.
        let live = with_folder(AS_USER, IDMAP);
        let mut edited = saved.clone();
        let folder = edited.device_mut(&DeviceRef::new("filesystem", 0)).unwrap();
        folder.set("source@dir", Some("/new"));
        assert_eq!(
            describe(&pending_changes(&live, &edited)),
            ["filesystem 0: source@dir /srv → /new"]
        );
    }

    #[test]
    fn an_idmap_of_the_user_is_pending() {
        let saved = with_folder("", "");
        // libvirt adds none as root, and never one like the second.
        let own = "<idmap><uid start='0' target='100000' count='65536'/>\
                   <gid start='0' target='100000' count='65536'/></idmap>";
        for live in [with_folder(AS_ROOT, IDMAP), with_folder(AS_USER, own)] {
            let changes = pending_changes(&live, &saved);
            assert!(!changes.is_empty());
            assert!(changes[0].only_touches(&["idmap"]));
        }

        let live = with_folder(AS_USER, IDMAP);
        assert_eq!(
            pending_changes(&live, &with_folder("", IDMAP)),
            [],
            "the user has set the same"
        );
        let mut edited = with_folder("", &IDMAP.replace("target='1000'", "target='1001'"));
        assert_eq!(
            describe(&pending_changes(&live, &edited)),
            [
                "filesystem 0: idmap/uid@target 1000 → 1001",
                "filesystem 0: idmap/gid@target 1000 → 1001",
            ]
        );
        undo_all(&live, &mut edited, |edited| pending_changes(&live, edited));
        assert_eq!(diff(&with_folder("", IDMAP), &edited), []);

        // The second range is gone.
        let edited = with_folder("", own);
        assert!(!pending_changes(&live, &edited).is_empty());

        // The saved settings are not a running VM. Undoing gives all back.
        let old = with_folder("", IDMAP);
        let mut edited = old.clone();
        edited.remove_device(&DeviceRef::new("filesystem", 0));
        undo_all(&old, &mut edited, |edited| diff(&old, edited));
        assert_eq!(diff(&old, &edited), []);
    }

    #[test]
    fn undoing_gives_the_old_values_back() {
        let old = inactive();
        let mut new = old.clone();
        new.set_vcpus(2, 4);
        new.set_memory(3 << 30, 5 << 30);
        new.set_cpu(&crate::CpuModel::Custom("Nehalem".into()));
        new.set_title(Some("New"));
        new.set_firmware(crate::Firmware::Uefi { secure_boot: true });
        new.set_app_data(&AppData {
            favourite: true,
            ..AppData::default()
        });
        let mut disks = new.disks_mut();
        let mut disk = disks.next().unwrap();
        disk.set_cache(Some(crate::CacheMode::Unsafe));
        disk.set_shareable(true);
        disk.set_serial(Some("1"));
        drop(disks);
        new.set_disk_bus(&DeviceRef::new("disk", 1), DiskBus::Scsi);
        new.videos_mut()
            .next()
            .unwrap()
            .set_model(&crate::VideoModel::Vga);
        new.remove_device(&DeviceRef::new("watchdog", 0));
        let nic = Interface::new(&NicSource::Bridge("br0".into()), NicModel::Virtio);
        new.add_device(nic.0);

        // One part of a device.
        let is_disk = |change: &&Change| match &change.item {
            Item::Device { old: Some(old), .. } => *old == DeviceRef::new("disk", 0),
            _ => false,
        };
        let changes = diff(&old, &new);
        let disk = changes.iter().find(is_disk).unwrap();
        undo(&old, &mut new, disk, Some(&["driver@cache"]));
        let disk = new.disks().next().unwrap();
        assert_eq!(disk.cache(), old.disks().next().unwrap().cache());
        assert!(disk.shareable());

        undo_all(&old, &mut new, |new| diff(&old, new));
        let mut left = diff(&old, &new);
        left.retain(|change| !is_address(&change.values));
        assert_eq!(describe(&left), [""; 0]);
        assert_eq!(old.disks().count(), new.disks().count());
    }

    /// Undoes only `paths` of the setting `name`, and returns what is left.
    fn undo_part(old: &str, new: &str, name: &str, paths: &[&str]) -> Vec<String> {
        let vm = |content| DomainDef::parse(format!("<domain>{content}</domain>")).unwrap();
        let (old, mut new) = (vm(old), vm(new));
        let changes = diff(&old, &new);
        let is_it = |change: &&Change| change.item == Item::Setting(name.into());
        let change = changes.iter().find(is_it).unwrap();
        undo(&old, &mut new, change, Some(paths));
        // Libvirt would see an empty element that is left over.
        assert!(!new.to_string().contains("<firmware/>"), "{new}");
        describe(&diff(&old, &new))
    }

    #[test]
    fn undoing_the_firmware_leaves_the_rest_of_os_alone() {
        let bios = "<os><type machine='q35'>hvm</type><boot dev='hd'/></os>";
        let uefi = "<os firmware='efi'><type machine='pc'>hvm</type>\
                    <firmware><feature enabled='yes' name='enrolled-keys'/>\
                    <feature enabled='yes' name='secure-boot'/></firmware>\
                    <loader secure='yes'/><bootmenu enable='yes'/></os>";
        let paths = ["@firmware", "firmware", "loader", "nvram"];
        assert_eq!(
            undo_part(bios, uefi, "os", &paths),
            [
                "os: type@machine q35 → pc",
                "os: boot@dev hd → -",
                "os: bootmenu@enable - → yes",
            ]
        );
        assert_eq!(
            undo_part(uefi, bios, "os", &paths),
            [
                "os: type@machine pc → q35",
                "os: bootmenu@enable yes → -",
                "os: boot@dev - → hd",
            ]
        );
    }

    #[test]
    fn undoing_one_feature_leaves_the_others_alone() {
        let old = "<cpu mode='custom'><model>Nehalem</model>\
                   <feature policy='require' name='a'/><feature policy='require' name='b'/></cpu>";
        let new = "<cpu mode='custom'><model>Haswell</model>\
                   <feature policy='disable' name='a'/><feature policy='require' name='c'/></cpu>";
        let all = [
            "cpu: model Nehalem → Haswell",
            "cpu: feature[a]@policy require → disable",
            "cpu: feature[b]@policy require → -",
            "cpu: feature[b]@name b → -",
            "cpu: feature[c]@policy - → require",
            "cpu: feature[c]@name - → c",
        ];
        for (path, gone) in [
            ("feature[a]@policy", 1..2),
            ("feature[b]@policy", 2..4),
            ("feature[c]@name", 4..6),
        ] {
            let mut left = all.to_vec();
            left.drain(gone);
            assert_eq!(undo_part(old, new, "cpu", &[path]), left, "{path}");
        }
        let left = undo_part(old, new, "cpu", &["feature"]);
        assert_eq!(left, ["cpu: model Nehalem → Haswell"]);

        let cells = |first: u8, second: u8| {
            format!(
                "<cpu><numa><cell id='0' memory='{first}'/>\
                 <cell id='1' memory='{second}'/></numa></cpu>"
            )
        };
        assert_eq!(
            undo_part(&cells(1, 2), &cells(3, 4), "cpu", &["numa/cell[1]@memory"]),
            ["cpu: numa/cell[0]@memory 1 → 3"]
        );
    }

    #[test]
    fn a_part_of_a_new_setting_can_be_undone() {
        let features = "<features><acpi/><smm state='on'/></features>";
        let left = undo_part("", features, "features", &["smm"]);
        assert_eq!(left, ["features: acpi - → "]);
        let left = undo_part(features, "", "features", &["smm"]);
        assert_eq!(left, ["features: acpi  → -"]);
        let smm = "<features><smm state='on'/></features>";
        assert_eq!(undo_part("", smm, "features", &["smm"]), [""; 0]);
        // Libvirt refuses a pin without its CPUs.
        let tune = "<cputune><shares>9</shares><vcpupin vcpu='0' cpuset='1'/></cputune>";
        for (old, new, left) in [("", tune, "- → 9"), (tune, "", "9 → -")] {
            assert_eq!(
                undo_part(old, new, "cputune", &["vcpupin@cpuset"]),
                [format!("cputune: shares {left}")]
            );
        }
        // Without its type, libvirt would refuse the rest.
        let sysinfo = "<sysinfo type='smbios'><oemStrings><entry>a</entry></oemStrings></sysinfo>";
        for (old, new) in [("", sysinfo), (sysinfo, "")] {
            assert_eq!(undo_part(old, new, "sysinfo", &["@type"]), [""; 0]);
        }
    }

    #[test]
    fn undoing_another_model_forgets_its_address() {
        const PCI: &str =
            "<address type='pci' domain='0x0000' bus='0x10' slot='0x01' function='0x0'/>";
        const USB: &str = "<address type='usb' bus='0' port='3'/>";
        let serial = |kind: &str, address: &str| {
            format!(
                "<serial type='pty'><target type='{kind}-serial' port='0'>\
                 <model name='{kind}-serial'/></target>{address}</serial>"
            )
        };
        let debug = "<serial type='pty'><target type='isa-debug' port='0'>\
                     <model name='isa-debugcon'/></target>\
                     <address type='isa' iobase='0x402'/></serial>";
        let nic = |model: &str, address: &str| {
            format!(
                "<interface type='user'><mac address='52:54:00:11:22:33'/>\
                 <model type='{model}'/>{address}</interface>"
            )
        };
        let kept = nic("e1000e", PCI);
        for (old, new, expected) in [
            (serial("isa", ""), serial("pci", PCI), serial("isa", "")),
            (debug.into(), serial("pci", PCI), debug.into()),
            (
                format!("<sound model='ich9'>{PCI}</sound>"),
                format!("<sound model='usb'>{USB}</sound>"),
                "<sound model='ich9'/>".into(),
            ),
            (
                format!("<watchdog model='i6300esb' action='reset'>{PCI}</watchdog>"),
                "<watchdog model='itco' action='reset'/>".into(),
                "<watchdog model='i6300esb' action='reset'/>".into(),
            ),
            (
                "<video><model type='ramfb'/></video>".into(),
                format!("<video><model type='virtio'/>{PCI}</video>"),
                "<video><model type='ramfb'/></video>".into(),
            ),
            (kept.clone(), nic("virtio", PCI), kept),
            (nic("usb-net", USB), nic("virtio", PCI), nic("usb-net", "")),
        ] {
            let parse = |device: &str| {
                let xml = format!("<domain><devices>{device}</devices></domain>");
                DomainDef::parse(&xml).unwrap()
            };
            let (old, mut current) = (parse(&old), parse(&new));
            undo_all(&old, &mut current, |new| pending_changes(&old, new));
            assert_eq!(describe(&diff(&parse(&expected), &current)), [""; 0]);
        }
    }

    #[test]
    fn undoing_more_usb_ports_frees_those_that_go_away() {
        let vm = |ports: u32, devices: &str| {
            let xml = format!(
                "<domain><devices><controller type='usb' index='0' model='qemu-xhci' \
                 ports='{ports}'/>{devices}</devices></domain>"
            );
            DomainDef::parse(&xml).unwrap()
        };
        let tablet = |port: u32| {
            format!(
                "<input type='tablet' bus='usb'>\
                 <address type='usb' bus='0' port='{port}'/></input>"
            )
        };
        let old = vm(4, "");
        for (port, expected) in [(4, &*tablet(4)), (9, "<input type='tablet' bus='usb'/>")] {
            let mut current = vm(15, &tablet(port));
            let changes = diff(&old, &current);
            let is_controller = |change: &&Change| change.device_tag() == Some("controller");
            let ports = changes.iter().find(is_controller).unwrap();
            undo(&old, &mut current, ports, None);
            assert_eq!(describe(&diff(&vm(4, expected), &current)), [""; 0]);
        }
    }

    fn is_address(values: &[ValueChange]) -> bool {
        values.iter().all(|value| is_under(&value.path, "address"))
    }

    #[test]
    fn another_port_for_firmware_messages_waits_for_the_next_start() {
        let with = |address: &str| {
            let xml = format!(
                "<domain><devices><serial type='pty'><target type='isa-debug' port='0'/>\
                 {address}</serial></devices></domain>"
            );
            DomainDef::parse(xml).unwrap()
        };
        let live = with("");
        let mut edited = with("<address type='isa' iobase='0x402'/>");
        let changes = pending_changes(&live, &edited);
        assert_eq!(
            describe(&changes),
            ["serial 0: address@iobase - → 0x402"],
            "libvirt never picks it"
        );
        undo_all(&live, &mut edited, |edited| pending_changes(&live, edited));
        assert_eq!(pending_changes(&live, &edited), []);
        assert_eq!(edited.serials().next().unwrap().iobase(), None);
    }

    #[test]
    fn undoing_the_removal_of_a_running_device() {
        let [live, mut edited] = running(LIVE, INACTIVE);
        for tag in ["disk", "interface", "graphics", "channel"] {
            edited.remove_device(&DeviceRef::new(tag, 0));
        }
        let pending = |edited: &DomainDef| {
            let mut changes = pending_changes(&live, edited);
            // The provider asks libvirt for the processor in another way.
            changes.retain(|change| change.item != Item::Setting("cpu".into()));
            changes
        };
        let changes = pending(&edited);
        assert_eq!(changes.len(), 4, "{:#?}", describe(&changes));
        for change in &changes {
            undo(&live, &mut edited, change, None);
        }
        assert_eq!(pending(&edited), []);
        let left = diff(&inactive(), &edited);
        assert!(
            left.iter().all(|change| is_address(&change.values)),
            "{:#?}",
            describe(&left)
        );
    }

    #[test]
    fn memory_modules_get_their_place_from_libvirt() {
        let vm = |address: &str, current: &str| {
            let xml = format!(
                "<domain><devices><memory model='virtio-mem'><target><size unit='KiB'>131072</size>\
                 <node>0</node><block unit='KiB'>2048</block><requested unit='KiB'>65536</requested>\
                 {current}{address}</target></memory></devices></domain>"
            );
            DomainDef::parse(xml).unwrap()
        };
        let address = "<address base='0x140000000'/>";
        let live = vm(address, "<current unit='KiB'>65536</current>");
        let saved = vm("", "");
        assert_eq!(describe(&pending_changes(&live, &saved)), [""; 0]);
        assert_eq!(describe(&pending_changes(&live, &vm(address, ""))), [""; 0]);
        let other = vm("<address base='0x180000000'/>", "");
        assert_eq!(pending_changes(&live, &other).len(), 1);

        let mut edited = saved.clone();
        edited.remove_device(&DeviceRef::new("memory", 0));
        undo_all(&live, &mut edited, |edited| pending_changes(&live, edited));
        assert_eq!(describe(&diff(&saved, &edited)), [""; 0]);
    }

    #[test]
    fn a_network_with_a_bridge_of_the_host_is_no_change() {
        let vm = |nic: &str| {
            format!(
                "<domain><devices>{nic}<mac address='52:54:00:11:22:33'/>\
                 <model type='virtio'/></interface></devices></domain>"
            )
        };
        let saved = vm("<interface type='network'><source network='lab' portgroup='a'/>");
        for live in [
            "<interface type='bridge'><source network='lab' portgroup='a' portid='1' bridge='br0'/>",
            "<interface type='direct'><source network='lab' portgroup='a' portid='1' dev='eth0' mode='bridge'/>",
        ] {
            let [live, saved] = running(&vm(live), &saved);
            assert_eq!(describe(&pending_changes(&live, &saved)), [""; 0]);
            let mut edited = saved.clone();
            edited.remove_device(&DeviceRef::new("interface", 0));
            undo_all(&live, &mut edited, |edited| pending_changes(&live, edited));
            assert_eq!(describe(&diff(&saved, &edited)), [""; 0]);
        }
        // Another network still is one.
        let live = "<interface type='bridge'><source network='lab' portid='1' bridge='br0'/>";
        let mut live = DomainDef::parse(vm(live)).unwrap();
        let started = "<interface type='network'><source network='lab'/>";
        forget_host_choices(&mut live, &DomainDef::parse(vm(started)).unwrap());
        let other = saved.replace("lab", "home").replace(" portgroup='a'", "");
        let other = DomainDef::parse(other).unwrap();
        assert_eq!(
            describe(&pending_changes(&live, &other)),
            ["interface 0: source@network lab → home"]
        );
    }

    /// The app turns them on in the running VM for its graphs.
    #[test]
    fn reports_of_the_memory_use_are_no_change() {
        let vm = |balloon: &str| {
            format!(
                "<domain><devices><memballoon model='virtio'>{balloon}</memballoon></devices></domain>"
            )
        };
        let [live, saved] = running(&vm("<stats period='2'/>"), &vm(""));
        assert_eq!(describe(&pending_changes(&live, &saved)), [""; 0]);
        // That of the user waits.
        let [live, saved] = running(&vm("<stats period='2'/>"), &vm("<stats period='5'/>"));
        assert_eq!(pending_changes(&live, &saved).len(), 1);
    }

    /// libvirt refuses a number with a unit in the text, such as "4194304 KiB".
    #[test]
    fn the_limit_for_memory_modules_comes_back() {
        let old = DomainDef::parse(
            "<domain><maxMemory slots='16' unit='KiB'>4194304</maxMemory>\
             <memory unit='KiB'>2097152</memory>\
             <currentMemory unit='KiB'>2097152</currentMemory></domain>",
        )
        .unwrap();
        let mut new = old.clone();
        new.set_memory(5 << 30, 5 << 30);
        assert_eq!(diff(&old, &new).len(), 3);
        undo_all(&old, &mut new, |new| diff(&old, new));
        assert_eq!(new.xml(), old.xml());
    }

    #[test]
    fn a_removed_usb_device_comes_back_the_way_it_was_chosen() {
        let usb = |source: &str| {
            format!(
                "<hostdev mode='subsystem' type='usb' managed='yes'>\
                 <source>{source}</source></hostdev>"
            )
        };
        let id = "<vendor id='0x1234'/><product id='0x5678'/>";
        let address = "<address bus='1' device='4'/>";
        for (saved, live) in [
            (usb(address), usb(address)),
            // libvirt adds where it found the device.
            (usb(id), usb(&format!("{id}{address}"))),
        ] {
            let [live, _] = started(&[&live]);
            let [_, saved] = started(&[&saved]);
            assert_eq!(describe(&pending_changes(&live, &saved)), [""; 0]);
            let mut edited = saved.clone();
            edited.remove_device(&DeviceRef::new("hostdev", 0));
            undo_all(&live, &mut edited, |edited| pending_changes(&live, edited));
            assert_eq!(describe(&diff(&saved, &edited)), [""; 0]);
        }
    }

    #[test]
    fn settings_of_the_user_are_not_taken_for_those_of_libvirt() {
        let nic = |kind: &str, more: &str| {
            format!(
                "<interface type='{kind}'><mac address='52:54:00:11:22:33'/>\
                 <source {kind}='x'/>{more}</interface>"
            )
        };
        let channel = |source: &str| {
            format!("<channel type='unix'>{source}<target type='virtio' name='x'/></channel>")
        };
        let folder = |binary: &str| {
            format!(
                "<filesystem type='mount'><driver type='virtiofs'/>{binary}\
                 <source dir='/srv'/><target dir='share'/></filesystem>"
            )
        };
        let display = |address: &str| {
            let listen = address.replace("address=", "listen=");
            format!(
                "<graphics type='vnc' autoport='yes'{listen}>\
                 <listen type='address'{address}/></graphics>"
            )
        };
        let socket = |path: &str| {
            format!("<graphics type='vnc'{path}><listen type='socket'{path}/></graphics>")
        };
        let tpm = |profile: &str| {
            format!("<tpm model='tpm-crb'><backend type='emulator'>{profile}</backend></tpm>")
        };
        let vlan = "<vlan><tag id='42'/></vlan>";
        let port = "<virtualport type='openvswitch'/>";
        // Without the setting, with one of the user, and with one that only
        // the running VM has.
        for (without, own, automatic) in [
            (
                nic("bridge", ""),
                nic("bridge", "<target dev='mytap'/><mtu size='9000'/>"),
                nic("bridge", "<target dev='vnet3'/>"),
            ),
            (
                nic("network", ""),
                nic("network", &format!("{vlan}{port}")),
                nic("network", &format!("<target dev='vnet3'/>{vlan}{port}")),
            ),
            (
                channel(""),
                channel("<source mode='connect' path='/tmp/x.sock'/>"),
                channel("<source mode='bind' path='/run/libvirt/qemu/channel/1-vm/x'/>"),
            ),
            (
                folder(""),
                folder("<binary path='/opt/bin/virtiofsd'/>"),
                folder("<binary path='/usr/libexec/virtiofsd'/>"),
            ),
            (
                display(""),
                display(" address='0.0.0.0'"),
                display(" address='0.0.0.0'"),
            ),
            (
                socket(""),
                socket(" socket='/tmp/vnc.sock'"),
                socket(" socket='/var/lib/libvirt/qemu/domain-1-vm/vnc.sock'"),
            ),
            (
                tpm(""),
                tpm("<profile source='local:restricted'/>"),
                tpm("<profile name='default-v1'/>"),
            ),
        ] {
            let vm = |device: &str| format!("<domain><devices>{device}</devices></domain>");
            let [without, own, automatic] = [&without, &own, &automatic].map(|xml| vm(xml));
            let removed = |live: &DomainDef| {
                let mut edited = DomainDef::parse(vm("")).unwrap();
                undo_all(live, &mut edited, |edited| pending_changes(live, edited));
                edited
            };

            let [live, _] = running(&automatic, &without);
            let without = DomainDef::parse(&without).unwrap();
            assert_eq!(describe(&pending_changes(&live, &without)), [""; 0]);
            assert_eq!(describe(&diff(&without, &removed(&live))), [""; 0]);

            let [live, saved] = running(&own, &own);
            assert_eq!(describe(&pending_changes(&live, &saved)), [""; 0]);
            assert_eq!(describe(&diff(&saved, &removed(&live))), [""; 0]);
            // Taking it away waits, and can be undone.
            let mut edited = without;
            assert_ne!(pending_changes(&live, &edited), [], "{own}");
            undo_all(&live, &mut edited, |edited| pending_changes(&live, edited));
            assert_eq!(describe(&diff(&saved, &edited)), [""; 0]);
        }
    }

    #[test]
    fn edits_apply_on_top_of_other_changes() {
        let base = inactive();
        let mut edited = base.clone();
        edited.set_vcpus(3, 4);
        edited.remove_device(&DeviceRef::new("disk", 0));
        edited.videos_mut().next().unwrap().set_heads(Some(2));
        let mut current = base.clone();
        assert_eq!(merge(&base, &edited, &current).unwrap(), edited);

        current.set_title(Some("Theirs"));
        let nic = Interface::new(&NicSource::Bridge("br0".into()), NicModel::Virtio);
        current.add_device(nic.0);
        let merged = merge(&base, &edited, &current).unwrap();
        assert_eq!(merged.title(), Some("Theirs"));
        assert_eq!(merged.interfaces().count(), 3);
        assert_eq!((merged.vcpus(), merged.disks().count()), (3, 1));
        assert_eq!(diff(&current, &merged).len(), 3);
        assert_eq!(diff(&edited, &merged).len(), 2);
    }

    #[test]
    fn changes_to_the_same_thing_conflict() {
        let base = inactive();
        let mut edited = base.clone();
        edited.set_vcpus(3, 4);
        let mut current = base.clone();
        current.set_vcpus(2, 4);
        let Conflict(changes) = merge(&base, &edited, &current).unwrap_err();
        assert_eq!(describe(&changes), ["vcpu: @current 1 → 2"]);

        let mut edited = base.clone();
        edited.remove_device(&DeviceRef::new("disk", 0));
        let mut current = base.clone();
        current.disks_mut().next().unwrap().set_serial(Some("1"));
        assert!(merge(&base, &edited, &current).is_err());
    }

    #[test]
    fn going_back_only_keeps_what_fits() {
        use crate::{CpuModel, DomainDef, GraphicsType};

        let vm = |inside: &str| DomainDef::parse(format!("<domain>{inside}</domain>")).unwrap();
        let old = vm("<vcpu>4</vcpu><cpu mode='host-model' check='partial'>\
             <topology sockets='4' cores='1' threads='1'/>\
             <feature policy='disable' name='vmx'/></cpu>");
        let mut now = old.clone();
        now.set_cpu(&CpuModel::Maximum);
        let after = now.clone();
        now.set_vcpus(2, 2);
        let mut plain = now.clone();
        plain.set_cpu(&CpuModel::HostModel);
        let result = go_back(&old, &after, &now, &plain);
        assert_eq!(result.cpu(), CpuModel::HostModel);
        assert_eq!(result.topology(), now.topology());
        assert_eq!(result.max_vcpus(), 2);
        let cpu = result.element().find("cpu").unwrap();
        assert_eq!(cpu.get("feature@name"), Some("vmx"));
        assert_eq!(cpu.attribute("check"), Some("partial"));

        // What only the other choice can have goes away with it.
        let place = DeviceRef::new("graphics", 0);
        let old = vm("<devices><graphics type='dbus' p2p='yes'/></devices>");
        let mut now = old.clone();
        now.set_graphics_kind(&place, &GraphicsType::Spice);
        let after = now.clone();
        now.device_mut(&place).unwrap().set("@passwd", Some("x"));
        now.add_device(Element::parse("<redirdev bus='usb' type='spicevmc'/>").unwrap());
        now.add_device(Element::parse("<rng model='virtio'/>").unwrap());
        let mut plain = now.clone();
        plain.set_graphics_kind(&place, &GraphicsType::DBus);
        let result = go_back(&old, &after, &now, &plain);
        let left: Vec<_> = result.devices().map(Element::name).collect();
        assert_eq!(left, ["graphics", "rng"]);
        assert_eq!(result.device(&place), old.device(&place));
    }
}
