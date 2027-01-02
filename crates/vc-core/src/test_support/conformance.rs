// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Checks that every provider keeps the promises of the contract, so that the
//! app does not need to know which one it is talking to.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_channel::Receiver;

use super::{TIMEOUT, block_on, recv_within};
use crate::job::{JobHandle, JobUpdate};
use crate::{
    AppMetadata, AuthBroker, Autostart, Connection, ConsoleKind, ErrorKind, ModelUpdate, NewName,
    NewSnapshot, PowerAction, Provider, Snapshot, SnapshotKind, SnapshotOps, Time, Uri, VmId,
    VmState, VmSummary, internal_name,
};

/// Runs every check. It starts, stops and pauses the VM called `vm_name`, and
/// leaves the others alone. That VM must exist and have no saved state.
///
/// # Panics
///
/// When the provider breaks the contract.
pub fn check(provider: &dyn Provider, uri: &Uri, vm_name: &str) {
    assert!(
        provider.schemes().contains(&uri.scheme()),
        "the provider does not list its own scheme"
    );
    let connection =
        block_on(provider.connect(uri, AuthBroker::unattended())).expect("could not connect");
    assert_eq!(connection.provider(), provider.id());
    assert_eq!(connection.uri(), uri);

    let mut model = Model::new(&connection);
    model.sync();
    let vm = model
        .vms
        .values()
        .find(|vm| vm.name == vm_name)
        .expect("the test VM is not in the list")
        .id
        .clone();

    check_power(&connection, &mut model, &vm);
    check_settings(&connection, &mut model, &vm);
    check_rename(&connection, &mut model, &vm);
    check_snapshots(&connection, &mut model, &vm);
    check_unsupported(&connection, &vm);
    check_missing_vm(&connection);

    // A reconnect must not announce VMs again that are already known, which
    // `Model` checks.
    let before: Vec<_> = model.vms.keys().cloned().collect();
    block_on(connection.reconnect()).expect("could not reconnect");
    model.sync();
    assert_eq!(before, model.vms.keys().cloned().collect::<Vec<_>>());
}

/// Follows the update stream the way the app does, and checks that it makes
/// sense on the way.
pub struct Model {
    updates: Receiver<ModelUpdate>,
    pub vms: BTreeMap<VmId, VmSummary>,
}

impl Model {
    pub fn new(connection: &Arc<dyn Connection>) -> Self {
        Self {
            updates: connection.updates(),
            vms: BTreeMap::new(),
        }
    }

    /// Reads updates until one makes `done` true.
    pub fn wait_for(&mut self, what: &str, mut done: impl FnMut(&Self, &ModelUpdate) -> bool) {
        loop {
            let update = recv_within(&self.updates, TIMEOUT)
                .unwrap_or_else(|| panic!("no update for: {what}"));
            self.apply(&update);
            if done(self, &update) {
                return;
            }
        }
    }

    pub fn sync(&mut self) {
        self.wait_for("the full list", |_, update| {
            matches!(update, ModelUpdate::Synced)
        });
    }

    pub fn wait_for_state(&mut self, id: &VmId, state: VmState) {
        if self.vms[id].state != state {
            self.wait_for(&format!("{id} becoming {state:?}"), |model, _| {
                model.vms.get(id).is_some_and(|vm| vm.state == state)
            });
        }
    }

    fn apply(&mut self, update: &ModelUpdate) {
        match update {
            ModelUpdate::Added(vm) => {
                assert!(!vm.name.is_empty(), "{} has no name", vm.id);
                let old = self.vms.insert(vm.id.clone(), vm.clone());
                assert!(old.is_none(), "{} was added twice", vm.id);
            }
            ModelUpdate::Changed(vm) => {
                let old = self.vms.insert(vm.id.clone(), vm.clone());
                assert!(old.is_some(), "{} changed before it was added", vm.id);
            }
            ModelUpdate::Removed(id) => {
                assert!(self.vms.remove(id).is_some(), "{id} was never added");
            }
            ModelUpdate::Rebooted(id) => {
                assert!(self.vms.contains_key(id), "{id} was never added");
            }
            ModelUpdate::ConnectionLost(error) => {
                panic!("the connection was lost: {}", error.full_text())
            }
            ModelUpdate::ObjectsChanged(_) | ModelUpdate::Synced => {}
        }
    }
}

fn check_power(connection: &Arc<dyn Connection>, model: &mut Model, vm: &VmId) {
    let can = |action| connection.capabilities().can(action);
    let power = |action| block_on(connection.power(vm, action));

    if can(PowerAction::ForceOff) && model.vms[vm].state.is_active() {
        power(PowerAction::ForceOff).expect("could not force off");
        model.wait_for_state(vm, VmState::Off);
    }
    if !can(PowerAction::Start) || model.vms[vm].state.is_active() {
        return;
    }
    if can(PowerAction::Pause) {
        let error = power(PowerAction::Pause).expect_err("paused a VM that is off");
        assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
    }
    power(PowerAction::Start).expect("could not start");
    model.wait_for_state(vm, VmState::Running);
    let error = power(PowerAction::Start).expect_err("started a running VM");
    assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");

    if can(PowerAction::Pause) && can(PowerAction::Resume) {
        power(PowerAction::Pause).expect("could not pause");
        model.wait_for_state(vm, VmState::Paused);
        power(PowerAction::Resume).expect("could not resume");
        model.wait_for_state(vm, VmState::Running);
    }
    if can(PowerAction::Save) && can(PowerAction::DiscardSavedState) {
        power(PowerAction::Save).expect("could not save");
        model.wait_for("the saved state", |model, _| {
            let vm = &model.vms[vm];
            vm.state == VmState::Off && vm.has_saved_state
        });
        power(PowerAction::DiscardSavedState).expect("could not discard the saved state");
        model.wait_for("the saved state going away", |model, _| {
            !model.vms[vm].has_saved_state
        });
        power(PowerAction::Start).expect("could not start again");
        model.wait_for_state(vm, VmState::Running);
    }
    // Whether the guest reacts is up to the guest.
    for action in [
        PowerAction::ForceReset,
        PowerAction::Reboot,
        PowerAction::ShutDown,
    ] {
        if can(action)
            && let Err(error) = power(action)
        {
            assert_ne!(
                error.kind(),
                ErrorKind::Unsupported,
                "{action:?}: {error:?}"
            );
        }
    }
}

fn check_settings(connection: &Arc<dyn Connection>, model: &mut Model, vm: &VmId) {
    let capabilities = connection.capabilities();
    let old = model.vms[vm].clone();
    for (autostart, is_supported) in [
        (Autostart::Always, capabilities.autostart),
        (
            Autostart::Once,
            capabilities.autostart && capabilities.autostart_once,
        ),
        (old.autostart, capabilities.autostart),
    ] {
        let result = block_on(connection.set_autostart(vm, autostart));
        if !is_supported {
            let error = result.expect_err("not in capabilities");
            assert_eq!(error.kind(), ErrorKind::Unsupported, "{autostart:?}");
            continue;
        }
        result.expect("could not set autostart");
        if model.vms[vm].autostart != autostart {
            model.wait_for("autostart", |model, _| model.vms[vm].autostart == autostart);
        }
    }

    for folder in [Some("Conformance & <tests>".to_owned()), old.folder] {
        let change = AppMetadata::Folder(folder.clone());
        block_on(connection.set_app_metadata(vm, change)).expect("could not move it");
        if model.vms[vm].folder != folder {
            model.wait_for("the folder", |model, _| model.vms[vm].folder == folder);
        }
    }
}

/// The result of a job.
pub fn finish(job: &JobHandle) -> Result<(), crate::VcError> {
    let updates = job.updates();
    loop {
        if let JobUpdate::Finished(result) = recv_within(&updates, TIMEOUT).expect("no result") {
            return result;
        }
    }
}

/// Renames it and back. The title is its name afterwards.
fn check_rename(connection: &Arc<dyn Connection>, model: &mut Model, vm: &VmId) {
    let capabilities = connection.capabilities();
    let old = model.vms[vm].name.clone();
    let new = format!("{old} renamed");
    let real = internal_name(&new);
    let name = |name: &str| Some(NewName::new(name));
    if !capabilities.rename {
        let error =
            block_on(connection.rename(vm, &new, name(&real))).expect_err("not in capabilities");
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        return;
    }
    if model.vms[vm].state.is_active() {
        block_on(connection.rename(vm, &new, name(&real))).expect("could not rename");
        model.wait_for("the new title", |model, _| {
            let vm = &model.vms[vm];
            vm.display_name() == new && vm.pending_rename.as_ref() == Some(&real)
        });
        assert_eq!(model.vms[vm].name, old);
        // It has to wait.
        let error = finish(&connection.finish_rename(&model.vms[vm])).expect_err("it runs");
        assert_eq!(error.kind(), ErrorKind::Cancelled);
        if !capabilities.can(PowerAction::ForceOff) {
            return;
        }
        block_on(connection.power(vm, PowerAction::ForceOff)).expect("could not force off");
        model.wait_for_state(vm, VmState::Off);
        finish(&connection.finish_rename(&model.vms[vm])).expect("could not finish renaming");
        model.wait_for("the new name", |model, _| {
            let vm = &model.vms[vm];
            vm.name == real && vm.pending_rename.is_none() && vm.display_name() == new
        });
    }
    block_on(connection.rename(vm, &old, name(&old))).expect("could not rename back");
    if model.vms[vm].name != old {
        model.wait_for("the old title", |model, _| {
            model.vms[vm].pending_rename.as_ref() == Some(&old)
        });
        finish(&connection.finish_rename(&model.vms[vm])).expect("could not rename back");
        model.wait_for("the old name", |model, _| {
            let vm = &model.vms[vm];
            vm.name == old && vm.pending_rename.is_none() && vm.display_name() == old
        });
    }
}

/// Tries every kind of snapshot that the VM can have.
fn check_snapshots(connection: &Arc<dyn Connection>, model: &mut Model, vm: &VmId) {
    let can = connection.capabilities().snapshots;
    let Some(operations) = connection.snapshots() else {
        assert!(can.is_none(), "it says that it has snapshots");
        return;
    };
    let branches = can.expect("it says that it has no snapshots").branches;
    let error = block_on(operations.revert(vm, "no such snapshot")).expect_err("went back");
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    for kind in [SnapshotKind::External, SnapshotKind::Internal] {
        let choices = block_on(operations.choices(vm)).expect("no choices");
        match choices.why_not(kind) {
            Some(reason) => assert!(!reason.is_empty()),
            None => check_snapshot_tree(operations, branches, kind, connection, model, vm),
        }
    }
}

/// Makes two branches below one snapshot, and removes all of them again.
fn check_snapshot_tree(
    operations: &dyn SnapshotOps,
    branches: bool,
    kind: SnapshotKind,
    connection: &Arc<dyn Connection>,
    model: &mut Model,
    vm: &VmId,
) {
    let list = || block_on(operations.list(vm)).expect("could not list the snapshots");
    let take = |title: &str| {
        let new = NewSnapshot {
            title: title.into(),
            description: Some(format!("About <{title}>")),
            kind,
            with_memory: true,
        };
        block_on(operations.take(vm, new))
    };
    let tree = |list: &[Snapshot]| -> Vec<(String, Option<String>, bool)> {
        let entry = |it: &Snapshot| (it.name.clone(), it.parent.clone(), it.is_current);
        list.iter().map(entry).collect()
    };
    let named = |name: &str, parent: Option<&str>, is_current| {
        (name.to_owned(), parent.map(str::to_owned), is_current)
    };
    assert_eq!(list(), [], "the test VM must have no snapshots");

    let was = model.vms[vm].clone();
    let one = take("vc one").expect("could not take a snapshot");
    let first = list().remove(0);
    assert_eq!((&first.name, first.title.as_str()), (&one, "vc one"));
    assert_eq!(first.description.as_deref(), Some("About <vc one>"));
    // Hosts only tell the second, and their clock can be off.
    let age = first.created.expect("no time").0 - Time::now().0;
    assert!(age.abs() < 24 * 3600 * 1000, "{first:?}");
    assert_eq!(first.state, Some(was.state));
    assert_eq!(first.has_memory, was.state.is_active());
    assert_eq!(first.is_external, kind == SnapshotKind::External);
    let error = take("vc one").expect_err("the name is taken");
    assert_eq!(error.kind(), ErrorKind::Conflict, "{error:?}");
    let config = block_on(operations.raw_config(vm, &one)).expect("no definition");
    assert!(config.contains(&one), "{config}");

    let two = take("vc two").expect("could not take a second snapshot");
    if branches {
        // Where the VM is in the library is not a part of its state.
        let folder = Some("Conformance snapshots".to_owned());
        let change = AppMetadata::Folder(folder.clone());
        block_on(connection.set_app_metadata(vm, change)).expect("could not move it");
        block_on(operations.revert(vm, &one)).expect("could not go back");
        let three = take("vc three").expect("could not start a branch");
        let expected = [
            named(&one, None, false),
            named(&three, Some(&one), true),
            named(&two, Some(&one), false),
        ];
        let mut found = tree(&list());
        found.sort();
        assert_eq!(found, expected);
        block_on(operations.revert(vm, &two)).expect("could not switch to the other branch");
        let current = list().into_iter().find(|snapshot| snapshot.is_current);
        assert_eq!(current.expect("none is current").name, two);
        model.wait_for("staying the same", |model, _| {
            let vm = &model.vms[vm];
            vm.folder == folder && vm.state == was.state
        });
        let change = AppMetadata::Folder(was.folder.clone());
        block_on(connection.set_app_metadata(vm, change)).expect("could not move it back");
        model.wait_for("the old folder", |model, _| {
            model.vms[vm].folder == was.folder
        });
        block_on(operations.delete(vm, &three, false)).expect("could not delete a branch");
    }
    // The other one moves up.
    block_on(operations.delete(vm, &one, false)).expect("could not delete the first one");
    assert_eq!(tree(&list()), [named(&two, None, true)]);
    take("vc four").expect("could not take another one");
    let error = block_on(operations.delete(vm, &one, false)).expect_err("it is gone");
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    block_on(operations.delete(vm, &two, true)).expect("could not delete all");
    assert_eq!(list(), []);
}

/// Anything the capabilities leave out must fail with a clear error.
fn check_unsupported(connection: &Arc<dyn Connection>, vm: &VmId) {
    let capabilities = connection.capabilities();
    for action in PowerAction::ALL {
        if !capabilities.can(action) {
            let error = block_on(connection.power(vm, action)).expect_err("not in capabilities");
            assert_eq!(error.kind(), ErrorKind::Unsupported, "{action:?}");
        }
    }
    for kind in [ConsoleKind::Spice, ConsoleKind::DBus, ConsoleKind::Vnc] {
        if !capabilities.consoles.contains(&kind) {
            let error =
                block_on(connection.console_source(vm, kind)).expect_err("not in capabilities");
            assert_eq!(error.kind(), ErrorKind::Unsupported, "{kind:?}");
        }
    }
}

fn check_missing_vm(connection: &Arc<dyn Connection>) {
    let missing = VmId::new("6b0d3c2e-0000-4000-8000-000000000000");
    let capabilities = connection.capabilities();
    if let Some(&action) = capabilities.power.first() {
        let error = block_on(connection.power(&missing, action)).expect_err("no such VM");
        assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    }
    let error = block_on(connection.device_activity(&missing)).expect_err("no such VM");
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    let error = block_on(connection.screenshot(&missing)).expect_err("no such VM");
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    if let Some(operations) = connection.snapshots() {
        let error = block_on(operations.list(&missing)).expect_err("no such VM");
        assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    }
    let error = block_on(connection.save_progress(&missing)).expect_err("no such VM");
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    if let Some(&kind) = capabilities.consoles.first() {
        let error = block_on(connection.console_source(&missing, kind)).expect_err("no such VM");
        assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    }
}
