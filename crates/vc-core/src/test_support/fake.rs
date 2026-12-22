// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::any::Any;
use std::collections::BTreeMap;
use std::future::ready;
use std::sync::{Arc, Mutex, MutexGuard};

use async_channel::{Receiver, Sender};

use crate::{
    AuthBroker, BoxFuture, Capabilities, Connection, ConsoleKind, ConsoleSource, ErrorKind,
    HostInfo, ModelUpdate, PowerAction, Provider, ProviderData, ProviderId, Uri, VcError, VmId,
    VmState, VmSummary,
};

/// A provider without a hypervisor. Tests choose what it can do and change its
/// VMs directly, as if another program did.
pub struct FakeProvider {
    connection: Arc<FakeConnection>,
}

impl FakeProvider {
    pub fn new(capabilities: Capabilities) -> Self {
        let (sender, updates) = async_channel::unbounded();
        Self {
            connection: Arc::new(FakeConnection {
                uri: Uri::parse("fake://host").expect("valid"),
                capabilities: Mutex::new(Arc::new(capabilities)),
                host: Arc::new(Host {
                    state: Mutex::default(),
                    sender,
                }),
                updates,
            }),
        }
    }

    /// Everything the generic app can show.
    pub fn full_capabilities() -> Capabilities {
        Capabilities {
            software: "Fake 1.0".into(),
            hardware_acceleration: Some(true),
            power: PowerAction::ALL.to_vec(),
            autostart: true,
            autostart_once: true,
            snapshots: Some(crate::SnapshotSupport {
                with_memory: true,
                disk_only: true,
                branches: true,
            }),
            hot_plug: crate::HotPlug {
                cpus: true,
                memory: true,
                disks: true,
                network_cards: true,
            },
            pending_changes: true,
            full_clones: true,
            linked_clones: true,
            networks: true,
            storage_pools: true,
            network_filters: true,
            secrets: true,
            host_devices: true,
            consoles: vec![ConsoleKind::Spice],
            serial_console: true,
            migration: true,
            backup: true,
            guest_agent: true,
            live_events: true,
            raw_config: true,
        }
    }

    /// The one connection every `connect` call returns.
    pub fn connection(&self) -> &Arc<FakeConnection> {
        &self.connection
    }
}

impl Provider for FakeProvider {
    fn id(&self) -> ProviderId {
        ProviderId("fake")
    }

    fn display_name(&self) -> &str {
        "Fake"
    }

    fn schemes(&self) -> &[&str] {
        &["fake"]
    }

    fn connect(
        &self,
        _uri: &Uri,
        _auth: AuthBroker,
    ) -> BoxFuture<'static, Result<Arc<dyn Connection>, VcError>> {
        self.connection.host.connect();
        Box::pin(ready(Ok(
            Arc::clone(&self.connection) as Arc<dyn Connection>
        )))
    }
}

pub struct FakeConnection {
    uri: Uri,
    capabilities: Mutex<Arc<Capabilities>>,
    host: Arc<Host>,
    updates: Receiver<ModelUpdate>,
}

#[derive(Default)]
struct HostState {
    connected: bool,
    vms: BTreeMap<VmId, VmSummary>,
    /// What the update stream has told so far.
    sent: BTreeMap<VmId, VmSummary>,
}

struct Host {
    state: Mutex<HostState>,
    sender: Sender<ModelUpdate>,
}

impl Host {
    fn lock(&self) -> MutexGuard<'_, HostState> {
        self.state.lock().unwrap()
    }

    fn send(&self, update: ModelUpdate) {
        let _ = self.sender.try_send(update);
    }

    fn connect(&self) {
        let mut state = self.lock();
        state.connected = true;
        let old = std::mem::take(&mut state.sent);
        for id in old.keys().filter(|id| !state.vms.contains_key(id)) {
            self.send(ModelUpdate::Removed(id.clone()));
        }
        for (id, vm) in &state.vms {
            self.send(match old.contains_key(id) {
                true => ModelUpdate::Changed(vm.clone()),
                false => ModelUpdate::Added(vm.clone()),
            });
        }
        state.sent = state.vms.clone();
        self.send(ModelUpdate::Synced);
    }

    fn change(&self, id: &VmId, change: impl FnOnce(&mut VmSummary)) {
        let mut state = self.lock();
        let vm = state.vms.get_mut(id).expect("no such VM");
        change(vm);
        let vm = vm.clone();
        if state.connected {
            state.sent.insert(id.clone(), vm.clone());
            self.send(ModelUpdate::Changed(vm));
        }
    }
}

impl FakeConnection {
    pub fn add_vm(&self, name: &str, vm_state: VmState) -> VmId {
        let id = VmId::new(format!("fake-{name}"));
        let vm = VmSummary {
            id: id.clone(),
            name: name.into(),
            title: None,
            state: vm_state,
            os: None,
            persistent: true,
            autostart: false,
            has_saved_state: false,
            agent_connected: false,
            pending_changes: false,
            vcpus: Some(2),
            memory: Some(4 << 30),
            icon: None,
            folder: None,
            notes: None,
            data: ProviderData::new(Arc::new(())),
        };
        let mut state = self.host.lock();
        state.vms.insert(id.clone(), vm.clone());
        if state.connected {
            state.sent.insert(id.clone(), vm.clone());
            self.host.send(ModelUpdate::Added(vm));
        }
        id
    }

    pub fn change_vm(&self, id: &VmId, change: impl FnOnce(&mut VmSummary)) {
        self.host.change(id, change);
    }

    pub fn remove_vm(&self, id: &VmId) {
        let mut state = self.host.lock();
        state.vms.remove(id).expect("no such VM");
        if state.connected {
            state.sent.remove(id);
            self.host.send(ModelUpdate::Removed(id.clone()));
        }
    }

    /// Takes effect at once. A real provider only changes them on reconnect.
    pub fn set_capabilities(&self, capabilities: Capabilities) {
        *self.capabilities.lock().unwrap() = Arc::new(capabilities);
    }

    pub fn lose_connection(&self) {
        self.host.lock().connected = false;
        self.host
            .send(ModelUpdate::ConnectionLost(VcError::connection_lost()));
    }

    fn check_vm(&self, id: &VmId) -> Result<VmSummary, VcError> {
        let state = self.host.lock();
        if !state.connected {
            return Err(VcError::connection_lost());
        }
        state.vms.get(id).cloned().ok_or_else(VcError::vm_not_found)
    }

    fn power_now(&self, id: &VmId, action: PowerAction) -> Result<(), VcError> {
        if !self.capabilities().can(action) {
            return Err(VcError::unsupported());
        }
        let vm = self.check_vm(id)?;
        let (allowed, state, saved) = match action {
            PowerAction::Start => (!vm.state.is_active(), VmState::Running, false),
            PowerAction::ShutDown | PowerAction::ForceOff => {
                (vm.state.is_active(), VmState::Off, false)
            }
            PowerAction::Reboot | PowerAction::ForceReset => {
                (vm.state.is_active(), vm.state, false)
            }
            PowerAction::Pause => (vm.state == VmState::Running, VmState::Paused, false),
            PowerAction::Resume => (vm.state == VmState::Paused, VmState::Running, false),
            PowerAction::Save => (vm.state.is_active(), VmState::Off, true),
            PowerAction::DiscardSavedState => (vm.has_saved_state, vm.state, false),
        };
        if !allowed {
            return Err(VcError::new(ErrorKind::InvalidState, "Not in this state"));
        }
        self.host.change(id, |vm| {
            vm.state = state;
            vm.has_saved_state = saved;
        });
        Ok(())
    }
}

impl Connection for FakeConnection {
    fn provider(&self) -> ProviderId {
        ProviderId("fake")
    }

    fn uri(&self) -> &Uri {
        &self.uri
    }

    fn capabilities(&self) -> Arc<Capabilities> {
        Arc::clone(&self.capabilities.lock().unwrap())
    }

    fn updates(&self) -> Receiver<ModelUpdate> {
        self.updates.clone()
    }

    fn reconnect(&self) -> BoxFuture<'static, Result<(), VcError>> {
        self.host.connect();
        Box::pin(ready(Ok(())))
    }

    fn power(&self, vm: &VmId, action: PowerAction) -> BoxFuture<'static, Result<(), VcError>> {
        Box::pin(ready(self.power_now(vm, action)))
    }

    fn console_source(
        &self,
        vm: &VmId,
        kind: ConsoleKind,
    ) -> BoxFuture<'static, Result<ConsoleSource, VcError>> {
        let result = if self.capabilities().consoles.contains(&kind) {
            self.check_vm(vm).map(|_| ConsoleSource::Fd {
                kind,
                open: Arc::new(|| Box::pin(ready(Err(VcError::connection_lost())))),
            })
        } else {
            Err(VcError::unsupported())
        };
        Box::pin(ready(result))
    }

    fn host_info(&self) -> BoxFuture<'static, Result<HostInfo, VcError>> {
        let result = if self.host.lock().connected {
            Ok(HostInfo {
                cpu_threads: Some(8),
                network_count: Some(1),
                storage_pool_count: Some(2),
                ..HostInfo::default()
            })
        } else {
            Err(VcError::connection_lost())
        };
        Box::pin(ready(result))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
