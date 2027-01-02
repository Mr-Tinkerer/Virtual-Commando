// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::any::Any;
use std::collections::BTreeMap;
use std::future::ready;
use std::sync::{Arc, Mutex, MutexGuard};

use async_channel::{Receiver, Sender};

use crate::job::{self, JobContext, JobHandle, JobSpec};
use crate::{
    AppMetadata, AuthBroker, Autostart, BoxFuture, Capabilities, Connection, ConsoleKind,
    ConsoleSource, DeletePlan, DeviceActivity, ErrorKind, GuestAddresses, HostInfo, ModelUpdate,
    NewName, NewSnapshot, OpenFd, PowerAction, Provider, ProviderData, ProviderId, RenameFile,
    Screenshot, Snapshot, SnapshotChoices, SnapshotKind, SnapshotOps, Time, Uri, VcError, VmFile,
    VmId, VmState, VmSummary, can_delete_alone, free_name, renamed_file, snapshot_name,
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
            rename: true,
            delete: true,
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
    /// What the VMs have besides their definition.
    files: BTreeMap<VmId, DeletePlan>,
    addresses: BTreeMap<VmId, GuestAddresses>,
    activity: DeviceActivity,
    save_progress: Option<f64>,
    /// Opens the displays of the VMs, if a test has any.
    display: Option<OpenFd>,
    deleted: Vec<VmFile>,
    /// Each after its parent.
    snapshots: BTreeMap<VmId, Vec<Snapshot>>,
    snapshot_choices: SnapshotChoices,
    /// What going back to a snapshot did, oldest first.
    reverts: Vec<String>,
    screenshots: BTreeMap<VmId, Screenshot>,
    /// How often somebody asked for one.
    screenshot_requests: BTreeMap<VmId, u32>,
    ignores_shut_down: bool,
    renames: Vec<Option<NewName>>,
    /// The jobs that finish a rename, while a test holds them.
    held_renames: Option<Vec<(VmId, JobContext)>>,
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
            run: vm_state.is_active().then(|| "1".into()),
            os: None,
            persistent: true,
            autostart: Autostart::Never,
            has_saved_state: false,
            agent_connected: false,
            displays: vec![ConsoleKind::Spice],
            has_nvram: false,
            pending_rename: None,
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

    pub fn set_files(&self, id: &VmId, plan: DeletePlan) {
        self.host.lock().files.insert(id.clone(), plan);
    }

    pub fn set_addresses(&self, id: &VmId, addresses: GuestAddresses) {
        self.host.lock().addresses.insert(id.clone(), addresses);
    }

    /// Of every VM.
    pub fn set_activity(&self, activity: DeviceActivity) {
        self.host.lock().activity = activity;
    }

    /// Of every VM.
    pub fn set_save_progress(&self, fraction: Option<f64>) {
        self.host.lock().save_progress = fraction;
    }

    /// What the consoles of all VMs talk to from now on.
    pub fn set_display(&self, open: OpenFd) {
        self.host.lock().display = Some(open);
    }

    /// What the screen of a VM shows from now on.
    pub fn set_screenshot(&self, id: &VmId, screenshot: Screenshot) {
        self.host.lock().screenshots.insert(id.clone(), screenshot);
    }

    pub fn screenshot_requests(&self, id: &VmId) -> u32 {
        let state = self.host.lock();
        state.screenshot_requests.get(id).copied().unwrap_or(0)
    }

    /// Replaces all of them, as if another program did.
    pub fn set_snapshots(&self, id: &VmId, snapshots: Vec<Snapshot>) {
        self.host.lock().snapshots.insert(id.clone(), snapshots);
    }

    /// For every VM.
    pub fn set_snapshot_choices(&self, choices: SnapshotChoices) {
        self.host.lock().snapshot_choices = choices;
    }

    pub fn snapshots_of(&self, id: &VmId) -> Vec<Snapshot> {
        let state = self.host.lock();
        state.snapshots.get(id).cloned().unwrap_or_default()
    }

    /// The snapshots that a VM went back to, oldest first.
    pub fn reverts(&self) -> Vec<String> {
        self.host.lock().reverts.clone()
    }

    fn change_snapshots<T>(
        &self,
        id: &VmId,
        change: impl FnOnce(&VmSummary, &mut Vec<Snapshot>) -> Result<T, VcError>,
    ) -> Result<T, VcError> {
        let vm = self.check_vm(id)?;
        let mut state = self.host.lock();
        change(&vm, state.snapshots.entry(id.clone()).or_default())
    }

    /// Every file that was deleted together with its VM.
    pub fn deleted_files(&self) -> Vec<VmFile> {
        self.host.lock().deleted.clone()
    }

    /// Changes a VM on behalf of the app.
    fn change_now(
        &self,
        id: &VmId,
        is_supported: bool,
        change: impl FnOnce(&mut VmSummary),
    ) -> BoxFuture<'static, Result<(), VcError>> {
        let result = if is_supported {
            self.check_vm(id).map(|_| self.host.change(id, change))
        } else {
            Err(VcError::unsupported())
        };
        Box::pin(ready(result))
    }

    fn finish_rename_now(&self, id: &VmId) -> Result<(), VcError> {
        let vm = self.check_vm(id)?;
        if vm.state.is_active() {
            return Err(VcError::cancelled());
        }
        let Some(name) = vm.pending_rename else {
            return Ok(());
        };
        let mut others = self.host.lock().vms.clone();
        others.remove(id);
        let taken = others.values().any(|vm| vm.name == name);
        self.host.change(id, |vm| {
            vm.pending_rename = None;
            if !taken {
                vm.name = name;
            }
        });
        match taken {
            true => Err(VcError::new(ErrorKind::Failed, "The name is taken")),
            false => Ok(()),
        }
    }

    fn delete_now(&self, id: &VmId, files: Vec<VmFile>) -> Result<(), VcError> {
        if self.check_vm(id)?.state.is_active() {
            return Err(VcError::new(ErrorKind::InvalidState, "Still running"));
        }
        self.host.lock().deleted.extend(files);
        self.remove_vm(id);
        Ok(())
    }

    /// Takes effect at once. A real provider only changes them on reconnect.
    pub fn set_capabilities(&self, capabilities: Capabilities) {
        *self.capabilities.lock().unwrap() = Arc::new(capabilities);
    }

    /// Like a guest without ACPI. It does not restart either.
    pub fn ignore_shut_down(&self, ignore: bool) {
        self.host.lock().ignores_shut_down = ignore;
    }

    /// What `rename` was called with, oldest first.
    pub fn renames(&self) -> Vec<Option<NewName>> {
        self.host.lock().renames.clone()
    }

    /// Lets the jobs that finish a rename take until `release_renames`.
    pub fn hold_renames(&self) {
        self.host.lock().held_renames = Some(Vec::new());
    }

    pub fn release_renames(&self) {
        let held = self.host.lock().held_renames.take();
        for (id, job) in held.unwrap_or_default() {
            job.finish(self.finish_rename_now(&id));
        }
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
        let is_request = matches!(action, PowerAction::ShutDown | PowerAction::Reboot);
        if is_request && self.host.lock().ignores_shut_down {
            return Ok(());
        }
        let (allowed, state, saved) = match action {
            PowerAction::Start | PowerAction::StartWithNewNvram => {
                (!vm.state.is_active(), VmState::Running, false)
            }
            PowerAction::StartPaused => (!vm.state.is_active(), VmState::Paused, false),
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
        if matches!(action, PowerAction::Reboot | PowerAction::ForceReset) {
            self.host.send(ModelUpdate::Rebooted(id.clone()));
        }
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

    fn set_autostart(
        &self,
        vm: &VmId,
        autostart: Autostart,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        let capabilities = self.capabilities();
        let is_supported =
            capabilities.autostart && (autostart != Autostart::Once || capabilities.autostart_once);
        self.change_now(vm, is_supported, |vm| vm.autostart = autostart)
    }

    fn set_app_metadata(
        &self,
        vm: &VmId,
        change: AppMetadata,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        self.change_now(vm, true, |vm| match change {
            AppMetadata::Folder(folder) => vm.folder = folder,
            AppMetadata::Icon(icon) => vm.icon = icon,
            AppMetadata::Notes(notes) => vm.notes = notes,
        })
    }

    fn rename_plan(
        &self,
        vm: &VmId,
        name: &str,
    ) -> BoxFuture<'static, Result<Vec<RenameFile>, VcError>> {
        let result = self.check_vm(vm).map(|vm| {
            let files = self.host.lock().files.get(&vm.id).cloned();
            let files = files.unwrap_or_default().files.into_iter();
            files
                .filter(|file| file.keep.is_none() && !file.path.is_empty())
                .map(|file| {
                    let (folder, old) = file.path.rsplit_once('/').unwrap_or_default();
                    let new = renamed_file(old, &vm.name, name);
                    let follows = new.is_some();
                    let new = new.unwrap_or_else(|| format!("{name}.qcow2"));
                    RenameFile {
                        to: format!("{folder}/{new}"),
                        from: file.path,
                        follows,
                    }
                })
                .collect()
        });
        Box::pin(ready(result))
    }

    fn rename(
        &self,
        vm: &VmId,
        display_name: &str,
        name: Option<NewName>,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        self.host.lock().renames.push(name.clone());
        self.change_now(vm, self.capabilities().rename, |vm| {
            vm.title = Some(display_name.into());
            vm.pending_rename = name
                .filter(|new| new.name != vm.name || !new.files.is_empty())
                .map(|new| new.name);
        })
    }

    fn finish_rename(&self, vm: &VmSummary) -> JobHandle {
        if let Some(held) = &mut self.host.lock().held_renames {
            let (handle, context) = new_job("Renaming");
            held.push((vm.id.clone(), context));
            return handle;
        }
        finished_job("Renaming", self.finish_rename_now(&vm.id))
    }

    fn delete_plan(&self, vm: &VmId) -> BoxFuture<'static, Result<DeletePlan, VcError>> {
        let result = if self.capabilities().delete {
            self.check_vm(vm)
        } else {
            Err(VcError::unsupported())
        };
        let plan = self.host.lock().files.get(vm).cloned();
        Box::pin(ready(result.map(|_| plan.unwrap_or_default())))
    }

    fn delete(&self, vm: &VmSummary, files: Vec<VmFile>) -> JobHandle {
        finished_job("Deleting", self.delete_now(&vm.id, files))
    }

    fn guest_addresses(
        &self,
        vm: &VmId,
    ) -> BoxFuture<'static, Result<Option<GuestAddresses>, VcError>> {
        let result = self.check_vm(vm);
        let addresses = self.host.lock().addresses.get(vm).cloned();
        Box::pin(ready(result.map(|_| addresses)))
    }

    fn console_source(
        &self,
        vm: &VmId,
        kind: ConsoleKind,
    ) -> BoxFuture<'static, Result<ConsoleSource, VcError>> {
        let result = if self.capabilities().consoles.contains(&kind) {
            let display = self.host.lock().display.clone();
            let nothing: OpenFd = Arc::new(|| Box::pin(ready(Err(VcError::connection_lost()))));
            self.check_vm(vm).map(|_| ConsoleSource::Fd {
                kind,
                open: display.unwrap_or(nothing),
                graphics_card: None,
            })
        } else {
            Err(VcError::unsupported())
        };
        Box::pin(ready(result))
    }

    fn screenshot(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<Screenshot>, VcError>> {
        let result = self.check_vm(vm).map(|vm| {
            let mut state = self.host.lock();
            *state.screenshot_requests.entry(vm.id.clone()).or_default() += 1;
            let screenshot = state.screenshots.get(&vm.id).cloned();
            screenshot.filter(|_| vm.state.is_active())
        });
        Box::pin(ready(result))
    }

    fn snapshots(&self) -> Option<&dyn SnapshotOps> {
        self.capabilities().snapshots.is_some().then_some(self)
    }

    fn device_activity(&self, vm: &VmId) -> BoxFuture<'static, Result<DeviceActivity, VcError>> {
        let result = self.check_vm(vm);
        let activity = self.host.lock().activity.clone();
        Box::pin(ready(result.map(|_| activity)))
    }

    fn save_progress(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<f64>, VcError>> {
        let result = self.check_vm(vm);
        let progress = self.host.lock().save_progress;
        Box::pin(ready(result.map(|_| progress)))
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

fn new_job(title: &str) -> (JobHandle, JobContext) {
    job::channel(JobSpec {
        title: title.into(),
        done: "Done".into(),
        can_cancel: false,
    })
}

fn no_snapshot() -> VcError {
    VcError::new(ErrorKind::NotFound, "No such snapshot")
}

fn make_current(snapshots: &mut [Snapshot], name: Option<&str>) {
    for snapshot in snapshots {
        snapshot.is_current = Some(snapshot.name.as_str()) == name;
    }
}

/// `name` and everything below it.
fn family(snapshots: &[Snapshot], name: &str) -> Vec<String> {
    let mut family = vec![name.to_owned()];
    // Parents come first.
    for snapshot in snapshots {
        if let Some(parent) = &snapshot.parent
            && family.contains(parent)
        {
            family.push(snapshot.name.clone());
        }
    }
    family
}

impl SnapshotOps for FakeConnection {
    fn list(&self, vm: &VmId) -> BoxFuture<'static, Result<Vec<Snapshot>, VcError>> {
        let result = self.change_snapshots(vm, |_, snapshots| Ok(snapshots.clone()));
        Box::pin(ready(result))
    }

    fn choices(&self, vm: &VmId) -> BoxFuture<'static, Result<SnapshotChoices, VcError>> {
        let result = self.check_vm(vm);
        let choices = self.host.lock().snapshot_choices.clone();
        Box::pin(ready(result.map(|_| choices)))
    }

    fn progress(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<f64>, VcError>> {
        self.save_progress(vm)
    }

    fn take(&self, vm: &VmId, new: NewSnapshot) -> BoxFuture<'static, Result<String, VcError>> {
        let choices = self.host.lock().snapshot_choices.clone();
        let result = self.change_snapshots(vm, |vm, snapshots| {
            if snapshots.iter().any(|other| other.title == new.title) {
                return Err(VcError::new(ErrorKind::Conflict, "The name is taken"));
            }
            let is_internal = new.kind == SnapshotKind::Internal;
            if let Some(reason) = choices.why_not(new.kind) {
                return Err(VcError::new(ErrorKind::InvalidState, reason));
            }
            if is_internal && vm.state.is_active() && !new.with_memory {
                return Err(VcError::new(ErrorKind::InvalidState, "It needs the memory"));
            }
            let current = snapshots.iter().find(|snapshot| snapshot.is_current);
            let parent = current.map(|snapshot| snapshot.name.clone());
            make_current(snapshots, None);
            let is_taken = |name: &str| snapshots.iter().any(|other| other.name == name);
            let name = free_name(snapshot_name(&new.title), is_taken);
            let has_memory = new.with_memory && vm.state.is_active();
            snapshots.push(Snapshot {
                name: name.clone(),
                title: new.title,
                description: new.description,
                parent,
                created: Some(Time::now()),
                // Without the memory, it starts again after that.
                state: Some(if has_memory { vm.state } else { VmState::Off }),
                has_memory,
                is_external: !is_internal,
                is_current: true,
                memory_size: None,
            });
            Ok(name)
        });
        Box::pin(ready(result))
    }

    fn revert(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<(), VcError>> {
        let result = self.change_snapshots(vm, |_, snapshots| {
            let mut all = snapshots.iter();
            let snapshot = all.find(|other| other.name == name);
            let state = snapshot.ok_or_else(no_snapshot)?.state;
            make_current(snapshots, Some(name));
            Ok(state)
        });
        let result = result.map(|state| {
            self.host.lock().reverts.push(name.into());
            self.host.change(vm, |vm| {
                vm.state = state.unwrap_or(VmState::Off);
                vm.has_saved_state = false;
            });
        });
        Box::pin(ready(result))
    }

    fn delete(
        &self,
        vm: &VmId,
        name: &str,
        with_children: bool,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        let result = self.change_snapshots(vm, |_, snapshots| {
            let mut all = snapshots.iter();
            let snapshot = all.find(|other| other.name == name);
            let parent = snapshot.ok_or_else(no_snapshot)?.parent.clone();
            if !with_children && !can_delete_alone(snapshots, name) {
                return Err(VcError::new(ErrorKind::InvalidState, "Others need it"));
            }
            let gone = match with_children {
                true => family(snapshots, name),
                false => vec![name.to_owned()],
            };
            let is_gone = |name: &String| gone.contains(name);
            let lost_current = snapshots
                .iter()
                .any(|other| other.is_current && is_gone(&other.name));
            snapshots.retain(|other| !is_gone(&other.name));
            for other in snapshots.iter_mut() {
                if other.parent.as_deref() == Some(name) {
                    other.parent.clone_from(&parent);
                }
            }
            if lost_current {
                make_current(snapshots, parent.as_deref());
            }
            Ok(())
        });
        Box::pin(ready(result))
    }

    fn raw_config(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<String, VcError>> {
        let result = self.change_snapshots(vm, |_, snapshots| {
            let found = snapshots.iter().any(|other| other.name == name);
            found
                .then(|| format!("<snapshot name='{name}'/>"))
                .ok_or_else(no_snapshot)
        });
        Box::pin(ready(result))
    }
}

fn finished_job(title: &str, result: Result<(), VcError>) -> JobHandle {
    let (handle, context) = new_job(title);
    context.finish(result);
    handle
}
