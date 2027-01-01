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
    PowerAction, Provider, Uri, VmId, VmState, VmSummary, internal_name,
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
    // The VM is off after the one above, if the provider can do that.
    check_add_display(&connection, &mut model, &vm);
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

/// A running VM may only get it later, so that is not checked.
fn check_add_display(connection: &Arc<dyn Connection>, model: &mut Model, vm: &VmId) {
    let consoles = connection.capabilities().consoles.clone();
    let has_kind = |kind: &ConsoleKind| consoles.contains(kind);
    for kind in [ConsoleKind::Spice, ConsoleKind::DBus]
        .into_iter()
        .filter(has_kind)
    {
        let old = model.vms[vm].displays.clone();
        block_on(connection.add_display(vm, kind)).expect("could not add a display");
        // A running VM gets it later.
        if !old.contains(&kind) && !model.vms[vm].state.is_active() {
            model.wait_for("the display", |model, _| {
                model.vms[vm].displays.contains(&kind)
            });
        }
        let new = model.vms[vm].displays.clone();
        // A second time changes nothing.
        block_on(connection.add_display(vm, kind)).expect("could not add a display");
        assert_eq!(model.vms[vm].displays, new);
        assert!(old.iter().all(|old| new.contains(old)), "{old:?} {new:?}");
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
    let error = block_on(connection.disk_usage(&missing)).expect_err("no such VM");
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    let error = block_on(connection.save_progress(&missing)).expect_err("no such VM");
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    if let Some(&kind) = capabilities.consoles.first() {
        let error = block_on(connection.console_source(&missing, kind)).expect_err("no such VM");
        assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    }
}
