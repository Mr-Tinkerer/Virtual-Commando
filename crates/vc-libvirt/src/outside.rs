// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Tells what another program changed only in a running VM from what waits
//! until it shuts down.
//!
//! Both are a difference between the running VM and its stored definition, and
//! libvirt does not say which side is the new one. What was there before does.

use virtual_commando_xml::{
    Change, DeviceRef, DomainDef, Element, Item, ValueChange, diff, match_devices, merge, undo_all,
};

use crate::domain::DomainState;
use crate::past::Past;

/// What is known about a VM from before.
pub enum Before<'a> {
    /// How it was. If it started again since then, without the app, this is
    /// still right: a difference that waited is gone then.
    Known(&'a Past),
    /// It has just started, so everything that is different waits.
    Started,
    /// The app sees it for the first time.
    Unknown,
}

/// Moves what was changed outside from `pending` to `outside`. `pending` has
/// every difference.
pub fn sort_out(state: &mut DomainState, before: &Before) {
    let (Some(running), Some(inactive)) = (&state.running, &state.inactive) else {
        return;
    };
    let all = std::mem::take(&mut state.pending);
    let waited = match before {
        Before::Known(past) => waited(past, running, inactive),
        _ => Vec::new(),
    };
    let is_outside = |change: &Change, value: &ValueChange| match before {
        Before::Started => false,
        Before::Unknown => changes_while_running(running, change, value),
        Before::Known(_) => !waited
            .iter()
            .any(|other| is_same_item(&other.item, &change.item) && touches(other, value)),
    };
    for Change { item, values } in all {
        let change = Change {
            item: item.clone(),
            values: Vec::new(),
        };
        let (outside, pending): (Vec<_>, Vec<_>) = values
            .into_iter()
            .partition(|value| is_outside(&change, value));
        for (list, values) in [(&mut state.outside, outside), (&mut state.pending, pending)] {
            if !values.is_empty() {
                let item = item.clone();
                list.push(Change { item, values });
            }
        }
    }
}

/// What waited before, and what changed in the stored definition since then.
/// The places of the devices are those of now, in `running` and `inactive`.
fn waited(past: &Past, running: &DomainDef, inactive: &DomainDef) -> Vec<Change> {
    let (old_running, old_inactive) = (&past.running, &past.inactive);
    let in_running = match_devices(old_running, running);
    let in_inactive = match_devices(old_inactive, inactive);
    let mut waited = past.pending.clone();
    for change in &mut waited {
        if let Item::Device { old, new } = &mut change.item {
            *old = old.as_ref().and_then(|old| partner(&in_running, old));
            *new = new.as_ref().and_then(|new| partner(&in_inactive, new));
        }
    }
    let from_saved = match_devices(old_inactive, running);
    let saved = diff(old_inactive, inactive).into_iter().map(|mut change| {
        if let Item::Device { old, .. } = &mut change.item {
            *old = old.as_ref().and_then(|old| partner(&from_saved, old));
        }
        change
    });
    waited.extend(saved);
    waited
}

fn partner(
    pairs: &[(Option<DeviceRef>, Option<DeviceRef>)],
    device: &DeviceRef,
) -> Option<DeviceRef> {
    let pair = pairs.iter().find(|(from, _)| from.as_ref() == Some(device));
    pair.and_then(|(_, to)| to.clone())
}

fn is_same_item(one: &Item, other: &Item) -> bool {
    match (one, other) {
        (Item::Device { old: a, new: b }, Item::Device { old: c, new: d }) => {
            (a.is_some() && a == c) || (b.is_some() && b == d)
        }
        _ => one == other,
    }
}

/// Whether `change` is about the same as `value`, or a whole device.
fn touches(change: &Change, value: &ValueChange) -> bool {
    let is_whole =
        matches!(&change.item, Item::Device { old, new } if old.is_none() || new.is_none());
    let mut values = change.values.iter();
    is_whole || values.any(|other| part(&other.path) == part(&value.path))
}

/// Values of the same part only make sense together, such as the image of a
/// disk and its format.
fn part(path: &str) -> &str {
    let end = path.char_indices().skip(1);
    let mut end = end.filter(|(_, c)| matches!(c, '/' | '@' | '['));
    match end.next().map_or(path, |(end, _)| &path[..end]) {
        _ if path == "driver@type" => "source",
        "@type" | "backingStore" | "virtualport" => "source",
        name => name,
    }
}

/// Whether other programs usually only change this in the running VM: the
/// cable of a network card, and what is in a drive.
fn changes_while_running(running: &DomainDef, change: &Change, value: &ValueChange) -> bool {
    let Item::Device {
        old: Some(old),
        new: Some(_),
    } = &change.item
    else {
        return false;
    };
    let is_drive = |device: &Element| matches!(device.get("@device"), Some("cdrom" | "floppy"));
    match running.device(old) {
        Some(device) if device.name() == "interface" => value.is_under("link"),
        Some(device) if device.name() == "disk" => {
            is_drive(device) && part(&value.path) == "source"
        }
        _ => false,
    }
}

/// The parts of `changes` that are also in `known`. Both start from the same
/// definition. A part that is only half the same is left out.
pub fn same_parts(changes: Vec<Change>, known: &[Change]) -> Vec<Change> {
    split(changes, known).0
}

/// The parts of `changes` that are not in `known`.
pub fn other_parts(changes: Vec<Change>, known: &[Change]) -> Vec<Change> {
    split(changes, known).1
}

fn split(changes: Vec<Change>, known: &[Change]) -> (Vec<Change>, Vec<Change>) {
    let (mut same, mut others) = (Vec::new(), Vec::new());
    for change in changes {
        let find = || {
            known
                .iter()
                .find(|known| match (&known.item, &change.item) {
                    (Item::Device { old: a, new: b }, Item::Device { old: c, new: d }) => {
                        // Places in the other definition can move.
                        a == c
                            && b.is_some() == d.is_some()
                            && known.device_tag() == change.device_tag()
                            && (a.is_some() || known.values == change.values)
                    }
                    (a, b) => a == b,
                })
        };
        let Some(known) = find() else {
            others.push(change);
            continue;
        };
        let in_part = |values: &[ValueChange], name: &str| -> Vec<ValueChange> {
            let values = values.iter().filter(|value| part(&value.path) == name);
            values.cloned().collect()
        };
        let is_same = |value: &ValueChange| {
            let name = part(&value.path);
            in_part(&change.values, name) == in_part(&known.values, name)
        };
        let (values, rest): (Vec<_>, Vec<_>) = change.values.iter().cloned().partition(is_same);
        for (list, values) in [(&mut same, values), (&mut others, rest)] {
            if !values.is_empty() {
                let item = change.item.clone();
                list.push(Change { item, values });
            }
        }
    }
    (same, others)
}

/// Those of `known` that do not have any part in `changes` any more. Whole
/// devices are left out.
pub fn missing_parts(known: &[Change], changes: &[Change]) -> Vec<Change> {
    // The places of the new devices are those of two definitions.
    let is_same = |one: &Item, other: &Item| match (one, other) {
        (Item::Device { old: a, .. }, Item::Device { old: b, .. }) => a == b,
        _ => one == other,
    };
    let is_missing = |item: &Item, value: &ValueChange| {
        !changes
            .iter()
            .any(|change| is_same(&change.item, item) && touches(change, value))
    };
    let known = known.iter().filter(|change| {
        !matches!(&change.item, Item::Device { old, new } if old.is_none() || new.is_none())
    });
    known
        .filter_map(|change| {
            let item = change.item.clone();
            let values = change.values.iter();
            let values: Vec<_> = values
                .filter(|value| is_missing(&item, value))
                .cloned()
                .collect();
            (!values.is_empty()).then_some(Change { item, values })
        })
        .collect()
}

/// What changed from `known` to `inactive`, both of them stored definitions of
/// the same VM. Leaves out what libvirt does by itself, and what other parts
/// of the app show.
pub fn saved_changes(known: &DomainDef, inactive: &DomainDef) -> Vec<Change> {
    let is_pci = |change: &Change| match &change.item {
        Item::Device { old, new } => {
            let old = old.as_ref().and_then(|old| known.device(old));
            let device = old.or_else(|| inactive.device(new.as_ref()?));
            device.is_some_and(|device| {
                device.name() == "controller" && device.attribute("type") == Some("pci")
            })
        }
        _ => false,
    };
    let mut changes = diff(known, inactive);
    changes.retain_mut(|change| {
        if matches!(change.item, Item::Metadata(_)) || is_pci(change) {
            return false;
        }
        if change.device_tag().is_some() {
            change.values.retain(|value| !value.is_under("address"));
        }
        !change.values.is_empty()
    });
    changes
}

/// The same change in the other direction.
fn reversed(change: &Change) -> Change {
    let item = match &change.item {
        Item::Device { old, new } => Item::Device {
            old: new.clone(),
            new: old.clone(),
        },
        item => item.clone(),
    };
    let values = change.values.iter().map(|value| ValueChange {
        path: value.path.clone(),
        old: value.new.clone(),
        new: value.old.clone(),
    });
    let values = values.collect();
    Change { item, values }
}

/// `known` with `seen`, some of the changes from `known` to `inactive`.
pub fn accept(known: &DomainDef, inactive: &DomainDef, seen: &[Change]) -> DomainDef {
    // `undo` goes the other way.
    let seen: Vec<_> = seen.iter().map(reversed).collect();
    let mut result = known.clone();
    undo_all(inactive, &mut result, |result| {
        let changes = saved_changes(result, inactive).into_iter();
        let changes = changes.map(|change| reversed(&change)).collect();
        same_parts(changes, &seen)
    });
    result
}

/// `known` with what the app changed from `before` to `after`.
pub fn accept_own(known: &DomainDef, before: &DomainDef, after: &DomainDef) -> DomainDef {
    // If both changed the same, the user has just seen it.
    merge(before, after, known).unwrap_or_else(|_| after.clone())
}

#[cfg(test)]
mod tests {
    use virtual_commando_core::{Autostart, VmId, VmState};
    use virtual_commando_xml::{DiskSource, Interface, pending_changes};

    use super::*;
    use crate::DomainEdit;
    use crate::past::Run;

    const XML: &str = r"<domain type='kvm' id='3'><name>a</name><vcpu current='1'>4</vcpu><devices>
      <disk type='file' device='cdrom'><driver name='qemu' type='raw'/><target dev='sda' bus='sata'/></disk>
      <interface type='user'><mac address='52:54:00:00:00:01'/><model type='virtio'/></interface>
      <interface type='user'><mac address='52:54:00:00:00:02'/><model type='virtio'/></interface>
    </devices></domain>";

    fn definition() -> DomainDef {
        DomainDef::parse(XML).unwrap()
    }

    fn with(change: impl FnOnce(&mut DomainDef)) -> DomainDef {
        let mut definition = definition();
        change(&mut definition);
        definition
    }

    fn unplug(domain: &mut DomainDef) {
        domain.interfaces_mut().next().unwrap().set_link_up(false);
    }

    fn insert(domain: &mut DomainDef, path: &str) {
        let mut disk = domain.disks_mut().next().unwrap();
        disk.set_source(Some(&DiskSource::File(path.into())));
    }

    fn set_model(domain: &mut DomainDef) {
        let nic = domain.device_mut(&DeviceRef::new("interface", 0)).unwrap();
        nic.set("model@type", Some("e1000e"));
    }

    fn state(running: DomainDef, inactive: DomainDef, before: &Before) -> DomainState {
        let mut state = DomainState {
            id: VmId::new("a"),
            name: "a".into(),
            state: VmState::Running,
            reason: String::new(),
            persistent: true,
            autostart: Autostart::Never,
            has_managed_save: false,
            live: Some(running.clone()),
            pending: pending_changes(&running, &inactive),
            running: Some(running),
            inactive: Some(inactive),
            outside: Vec::new(),
            known: None,
            last_run: None,
        };
        sort_out(&mut state, before);
        state
    }

    fn past(state: &DomainState) -> Past {
        Past::of(state, state.inactive.clone().unwrap(), Run::default()).unwrap()
    }

    /// How much is outside, and how much waits.
    fn counts(state: &DomainState) -> (usize, usize) {
        let count = |changes: &[Change]| changes.iter().map(|change| change.values.len()).sum();
        (count(&state.outside), count(&state.pending))
    }

    #[test]
    fn the_side_that_changed_decides() {
        let start = state(definition(), definition(), &Before::Started);
        let start = past(&start);
        let before = Before::Known(&start);
        let live = state(with(unplug), definition(), &before);
        assert_eq!(counts(&live), (1, 0));
        // `--config`, or the app itself while it applies changes.
        let stored = state(definition(), with(unplug), &before);
        assert_eq!(counts(&stored), (0, 1));

        // Both stay what they were.
        for old in [live, stored] {
            let same = state(
                old.running.clone().unwrap(),
                old.inactive.clone().unwrap(),
                &Before::Known(&past(&old)),
            );
            assert_eq!(same, old);
        }
    }

    #[test]
    fn one_device_can_have_both() {
        let waiting = state(definition(), with(set_model), &Before::Started);
        assert_eq!(counts(&waiting), (0, 1));
        let both = state(
            with(unplug),
            with(set_model),
            &Before::Known(&past(&waiting)),
        );
        assert_eq!(counts(&both), (1, 1));
        assert!(both.outside[0].only_touches(&["link"]));
        assert!(both.pending[0].only_touches(&["model"]));
    }

    #[test]
    fn a_disc_that_waits_still_waits_after_another_one_was_inserted() {
        let stored = with(|vm| insert(vm, "/b.iso"));
        let old = state(definition(), stored.clone(), &Before::Started);
        let new = state(
            with(|vm| insert(vm, "/c.iso")),
            stored,
            &Before::Known(&past(&old)),
        );
        assert_eq!(new.outside, []);
        assert!(!new.pending.is_empty());
    }

    #[test]
    fn whole_devices_can_come_and_go() {
        let second = DeviceRef::new("interface", 1);
        let without = || {
            with(|vm| {
                vm.remove_device(&second);
            })
        };
        let same = state(definition(), definition(), &Before::Started);
        let detached = state(without(), definition(), &Before::Known(&past(&same)));
        assert_eq!((detached.outside.len(), detached.pending.len()), (1, 0));
        let removed = state(definition(), without(), &Before::Known(&past(&same)));
        assert_eq!((removed.outside.len(), removed.pending.len()), (0, 1));
        let neither = state(without(), without(), &Before::Started);
        let attached = state(definition(), without(), &Before::Known(&past(&neither)));
        assert_eq!((attached.outside.len(), attached.pending.len()), (1, 0));
    }

    #[test]
    fn without_a_past_only_cables_and_discs_are_outside() {
        let running = with(|vm| {
            unplug(vm);
            insert(vm, "/a.iso");
        });
        let new = state(running, with(set_model), &Before::Unknown);
        assert_eq!(new.outside.len(), 2);
        assert_eq!(counts(&new).1, 1);
        assert!(new.pending[0].only_touches(&["model"]));
    }

    #[test]
    fn what_was_seen_is_known() {
        let other = with(|vm| {
            unplug(vm);
            set_model(vm);
            insert(vm, "/a.iso");
            vm.remove_device(&DeviceRef::new("interface", 1));
            vm.set_description(Some("text"));
        });
        let known = definition();
        let all = saved_changes(&known, &other);
        assert_eq!(all.len(), 4);
        for change in &all {
            let known = accept(&known, &other, std::slice::from_ref(change));
            let left = saved_changes(&known, &other);
            assert_eq!(left.len(), 3, "{change:#?}\n{left:#?}");
        }
        let known = accept(&known, &other, &all);
        assert_eq!(saved_changes(&known, &other), []);
        // The other way, so that the card comes back.
        let all = saved_changes(&other, &definition());
        let known = accept(&other, &definition(), &all);
        assert_eq!(saved_changes(&known, &definition()), []);
    }

    #[test]
    fn what_the_app_changed_is_known() {
        let before = with(unplug);
        let after = with(|vm| {
            unplug(vm);
            insert(vm, "/a.iso");
        });
        let known = accept_own(&definition(), &before, &after);
        let left = saved_changes(&known, &after);
        assert_eq!(left.len(), 1);
        assert!(left[0].only_touches(&["link"]));
        // The user saw the cable in the same settings.
        let mut both = after.clone();
        set_model(&mut both);
        let known = accept_own(&definition(), &before, &both);
        assert_eq!(saved_changes(&known, &both), []);
    }

    /// The app was closed while the VM was started and changed.
    #[test]
    fn a_vm_that_was_off_before_is_compared_too() {
        let mut off = state(definition(), definition(), &Before::Started);
        (off.live, off.running) = (None, None);
        let running = with(|vm| {
            unplug(vm);
            vm.remove_device(&DeviceRef::new("interface", 1));
        });
        let new = state(running, with(set_model), &Before::Known(&past(&off)));
        assert_eq!((new.outside.len(), new.pending.len()), (2, 1));
        assert!(new.pending[0].only_touches(&["model"]));
    }

    /// The edit of a VM whose cable was unplugged, that got a disc, and whose
    /// last network card is only in the running VM.
    fn edit() -> (DomainEdit, DomainState) {
        let saved = with(|vm| {
            vm.remove_device(&DeviceRef::new("interface", 1));
        });
        let start = state(saved.clone(), saved.clone(), &Before::Started);
        let running = with(|vm| {
            unplug(vm);
            insert(vm, "/a.iso");
        });
        let state = state(running, saved.clone(), &Before::Known(&past(&start)));
        assert_eq!((state.outside.len(), state.pending.len()), (3, 0));
        let mut edit = DomainEdit::new(saved);
        edit.show_outside(&state);
        (edit, state)
    }

    #[test]
    fn an_edit_shows_what_runs_and_does_not_store_it() {
        let (edit, state) = edit();
        assert!(!edit.definition.interfaces().next().unwrap().link_up());
        assert_eq!(edit.definition.interfaces().count(), 2);
        assert!(!edit.is_changed());
        assert_eq!(edit.waiting(&state), []);
        assert_eq!(edit.outside_changes().len(), 3);
        assert_eq!(diff(edit.saved(), &edit.to_store()), []);
        let live = state.live.unwrap();
        assert_eq!(diff(&live, &edit.without_taken_back(&live)), []);
    }

    #[test]
    fn other_changes_only_store_themselves() {
        let (mut edit, state) = edit();
        set_model(&mut edit.definition);
        let changes = diff(edit.saved(), &edit.to_store());
        assert_eq!(changes.len(), 1);
        assert!(changes[0].only_touches(&["model"]));
        // The other model waits, but the cable does not.
        let waiting = edit.waiting(&state);
        assert_eq!(waiting.len(), 1);
        assert!(waiting[0].only_touches(&["model"]));
    }

    #[test]
    fn taking_it_back_changes_only_the_running_vm() {
        let (mut edit, state) = edit();
        edit.definition
            .interfaces_mut()
            .next()
            .unwrap()
            .set_link_up(true);
        edit.definition.disks_mut().next().unwrap().set_source(None);
        edit.definition
            .remove_device(&DeviceRef::new("interface", 1));
        assert_eq!(edit.changes().len(), 3);
        assert_eq!(edit.waiting(&state), []);
        assert_eq!(diff(edit.saved(), &edit.to_store()), []);
        let live = edit.without_taken_back(&state.live.unwrap());
        assert!(
            live.interfaces()
                .all(|nic: Interface<&Element>| nic.link_up())
        );
        assert_eq!(live.interfaces().count(), 1);
        assert_eq!(live.disks().next().unwrap().source(), None);
    }

    #[test]
    fn a_device_that_should_stay_until_the_shutdown_stays() {
        let (mut edit, state) = edit();
        let second = DeviceRef::new("interface", 1);
        edit.keep_until_shutdown(second.clone());
        edit.definition.remove_device(&second);
        let live = state.live.unwrap();
        assert_eq!(diff(&live, &edit.without_taken_back(&live)), []);
    }

    #[test]
    fn another_disc_is_stored_as_usual() {
        let (mut edit, _) = edit();
        insert(&mut edit.definition, "/b.iso");
        let stored = edit.to_store();
        let source = stored.disks().next().unwrap().source();
        assert_eq!(source, Some(DiskSource::File("/b.iso".into())));
        assert!(stored.interfaces().next().unwrap().link_up());
    }
}
