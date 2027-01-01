// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread;

use async_channel::Receiver;
use gettextrs::gettext;
use tracing::Span;
use virt::connect::Connect;
use virt::error::Error;
use virtual_commando_core::job::{self, JobContext, JobHandle, JobSpec};
use virtual_commando_core::{
    AppMetadata, AuthBroker, Autostart, BoxFuture, Capabilities, Connection, ConsoleKind,
    ConsoleSource, DeletePlan, DeviceActivity, ErrorKind, GuestAddresses, HostInfo, ModelUpdate,
    NewName, PowerAction, ProviderId, RenameFile, StatsRequest, Time, Uri, Usage, VcError, VmFile,
    VmId, VmStats, VmSummary,
};
use virtual_commando_xml::{Change, DiskFormat, DiskSource, DomainDef, VolumeDef};

use crate::apply::{self, ApplyReport, DomainEdit};
use crate::call::Call;
use crate::delete::source_path;
use crate::domain::{lookup, power, stored};
use crate::error::from_virt;
use crate::options::{self, DiskSize, HostOptions, PoolOption};
use crate::past::PastVms;
use crate::provider::PROVIDER_ID;
use crate::rename;
use crate::sync::{Message, Shared, Sync};
use crate::workers::{Class, WorkerPool};
use crate::{
    console, delete, host, image_format, manage, open, private_names, qemu_log, ssd, vm_stats,
};

/// An open libvirt connection. Dropping it closes it in the background.
pub struct LibvirtConnection {
    uri: Uri,
    auth: AuthBroker,
    capabilities: Arc<Mutex<Arc<Capabilities>>>,
    shared: Arc<Shared>,
    sync: Sender<Message>,
    updates: Receiver<ModelUpdate>,
    /// Held by a job. They look for files that several VMs use, and must not do
    /// that while another one is moving or deleting them.
    job: Arc<Mutex<()>>,
}

/// Tells the sync thread what the app changes in the stored definition of a VM,
/// so that everything else is known to be from another program. It reads the VM
/// again after that.
pub(crate) struct OwnChange {
    connect: Connect,
    vm: VmId,
    sync: Sender<Message>,
    before: Option<DomainDef>,
}

impl OwnChange {
    fn start(shared: &Weak<Shared>, connect: &Connect, vm: &VmId, sync: &Sender<Message>) -> Self {
        if let Some(shared) = shared.upgrade() {
            let mut changing = shared
                .changing
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *changing.entry(vm.clone()).or_default() += 1;
        }
        Self {
            connect: connect.clone(),
            vm: vm.clone(),
            sync: sync.clone(),
            before: stored(connect, vm),
        }
    }
}

impl Drop for OwnChange {
    /// Also after an error or a panic.
    fn drop(&mut self) {
        let change = self.before.take().zip(stored(&self.connect, &self.vm));
        let message = Message::Changed(self.vm.clone(), change.map(Box::new));
        let _ = self.sync.send(message);
    }
}

impl LibvirtConnection {
    /// Blocks until the host answers and the user has signed in.
    pub(crate) fn open_blocking(uri: Uri, auth: AuthBroker) -> Result<Self, VcError> {
        let (connect, capabilities) = open_and_check(&uri, &auth)?;
        let thread_error =
            |error: std::io::Error| VcError::internal(format!("could not start a thread: {error}"));

        let shared = Arc::new(Shared {
            connect: Mutex::new(None),
            names: Mutex::default(),
            workers: WorkerPool::new().map_err(thread_error)?,
            changing: Mutex::default(),
            asked_for_memory: Mutex::default(),
        });
        let (sync, inbox) = mpsc::channel();
        let (sender, updates) = async_channel::unbounded();
        let worker = Sync::new(
            Arc::clone(&shared),
            sender,
            sync.clone(),
            PastVms::load(uri.as_str()),
            uri.as_str().to_owned(),
        );
        // Before anyone else has the connection, so that calls work at once.
        *shared.connect.lock().unwrap() = Some(connect.clone());
        let _ = sync.send(Message::Attach(connect));
        thread::Builder::new()
            .name("vc-sync".into())
            .spawn(move || worker.run(&inbox))
            .map_err(thread_error)?;
        Ok(Self {
            uri,
            auth,
            capabilities: Arc::new(Mutex::new(Arc::new(capabilities))),
            shared,
            sync,
            updates,
            job: Arc::default(),
        })
    }

    /// Starts changing the settings of a VM. Pass the result to
    /// `apply_changes`.
    pub fn edit(&self, vm: &VmId) -> BoxFuture<'static, Result<DomainEdit, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::read("read settings"), vm);
        self.call(call, move |connect| DomainEdit::read(connect, &id))
    }

    /// Stores the changes, and makes as many of them as possible in the
    /// running VM. An error means that nothing changed.
    pub fn apply_changes(
        &self,
        vm: &VmId,
        edit: DomainEdit,
    ) -> BoxFuture<'static, Result<ApplyReport, VcError>> {
        self.change("apply settings", vm, move |connect, id| {
            // An error can have a name that no stored definition ever has.
            let names = private_names::private_names(&edit.definition);
            if names != private_names::private_names(edit.original()) {
                private_names::log(edit.definition.name().unwrap_or_default(), &names);
            }
            apply::apply(connect, id, &edit)
        })
    }

    /// Changes the devices of a running VM right away, and its stored
    /// definition with them. If the running VM can't do it, nothing changes.
    ///
    /// `change` gets each of the two, and for the stored one also what the VM
    /// ran with. An error of the kind `NotFound` means that a device is not
    /// there, which is fine if only the stored definition lacks it.
    pub fn change_now(
        &self,
        vm: &VmId,
        change: impl Fn(&mut DomainDef, Option<&DomainDef>) -> Result<(), VcError> + Send + 'static,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        self.change("change devices", vm, move |connect, id| {
            apply::change_now(connect, id, change)
        })
    }

    /// Reads a VM again. libvirt has no event for some changes by other
    /// programs, such as `virsh domif-setlink`.
    pub fn refresh(&self, vm: &VmId) {
        let _ = self.sync.send(Message::Refresh(vm.clone()));
    }

    /// The user has seen these changes to the stored definition by another
    /// program, as in `DomainEdit::saved_outside`.
    pub fn saw_outside(&self, vm: &VmId, changes: Vec<Change>) {
        let _ = self.sync.send(Message::Seen(vm.clone(), changes));
    }

    /// Adds the VM to what the log says about a call.
    fn about(&self, call: Call, vm: &VmId) -> Call {
        call.vm(self.shared.name_of(vm), vm.as_str())
    }

    /// Runs `work` on a worker, when nothing else changes this VM, because that
    /// reads its definition first. Reads the VM again afterwards, because not
    /// every change has an event.
    fn change<T: Send + 'static>(
        &self,
        name: &'static str,
        vm: &VmId,
        work: impl FnOnce(&Connect, &VmId) -> Result<T, VcError> + Send + 'static,
    ) -> BoxFuture<'static, Result<T, VcError>> {
        let (id, sync) = (vm.clone(), self.sync.clone());
        let call = self.about(Call::change(name), vm);
        let shared = Arc::downgrade(&self.shared);
        let result = self.shared.workers.change(vm, call, move || {
            with_connect(&shared, |connect| {
                let _own = OwnChange::start(&shared, connect, &id, &sync);
                work(connect, &id)
            })
        });
        Box::pin(result.wait())
    }

    /// The same as `change`, for work that can take long. One job runs at a
    /// time.
    fn job(
        &self,
        spec: JobSpec,
        vm: &VmId,
        work: impl FnOnce(&Connect, &VmId, &mut JobContext) -> Result<(), VcError> + Send + 'static,
    ) -> JobHandle {
        let (id, sync) = (vm.clone(), self.sync.clone());
        let turn = Arc::clone(&self.job);
        let shared = Arc::downgrade(&self.shared);
        job::spawn(spec, move |job| {
            with_connect(&shared, |connect| {
                // A panic in another job leaves nothing half done here.
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                let pool = shared.upgrade().ok_or_else(VcError::connection_lost)?;
                let _held = pool.workers.hold(&id);
                drop(pool);
                let _own = OwnChange::start(&shared, connect, &id, &sync);
                work(connect, &id, job)
            })
        })
    }

    /// The same for something that is not a VM.
    pub(crate) fn object_job(
        &self,
        spec: JobSpec,
        work: impl FnOnce(&Connect, &mut JobContext) -> Result<(), VcError> + Send + 'static,
    ) -> JobHandle {
        let turn = Arc::clone(&self.job);
        let shared = Arc::downgrade(&self.shared);
        job::spawn(spec, move |job| {
            with_connect(&shared, |connect| {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                work(connect, job)
            })
        })
    }

    /// For an `object_job` that also changes VMs. Each of them is changed by the
    /// app until its result is dropped.
    pub(crate) fn own_changes(&self) -> impl Fn(&Connect, &VmId) -> OwnChange + Send + 'static {
        let (shared, sync) = (Arc::downgrade(&self.shared), self.sync.clone());
        move |connect, vm| OwnChange::start(&shared, connect, vm, &sync)
    }

    /// What there is to choose from for the settings of a VM.
    pub fn host_options(&self, vm: &VmId) -> BoxFuture<'static, Result<HostOptions, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::read("read choices"), vm);
        self.call(call, move |connect| options::read(connect, &id))
    }

    /// The IP addresses of one network card of a running VM.
    pub fn card_addresses(
        &self,
        vm: &VmId,
        mac: &str,
    ) -> BoxFuture<'static, Result<Option<GuestAddresses>, VcError>> {
        let (id, mac) = (vm.clone(), mac.to_owned());
        let call = self.about(Call::poll("read card addresses"), vm);
        self.call(call, move |connect| {
            manage::guest_addresses(connect, &id, Some(&mac))
        })
    }

    /// The storage pools that are running.
    pub fn pools(&self) -> BoxFuture<'static, Result<Vec<PoolOption>, VcError>> {
        self.call(Call::read("list pools"), |connect| {
            options::pools(connect).map_err(|error| from_virt(&error))
        })
    }

    /// The disk images and other files in a storage pool.
    pub fn volumes(&self, pool: &str) -> BoxFuture<'static, Result<Vec<VolumeDef>, VcError>> {
        let pool = pool.to_owned();
        self.call(Call::read("list volumes"), move |connect| {
            options::volumes(connect, &pool)
        })
    }

    /// Whether an image is on an SSD of this computer, or would be, if it does
    /// not exist yet.
    pub fn is_on_ssd(&self, source: &DiskSource) -> BoxFuture<'static, Result<bool, VcError>> {
        let source = source.clone();
        self.call(Call::read("look for an SSD"), move |connect| {
            let is_local = connect.uri().is_ok_and(|uri| uri.contains(":///"));
            let path = source_path(connect, &source).filter(|_| is_local);
            Ok(path.is_some_and(|path| ssd::is_on_ssd(Path::new(&path))))
        })
    }

    /// The format that the content of an image looks like. `None` for an image
    /// of another computer, or one that this user may not read. Only for an
    /// image that the user chose just now, see `image_format.rs`.
    pub fn image_format(
        &self,
        source: &DiskSource,
    ) -> BoxFuture<'static, Result<Option<DiskFormat>, VcError>> {
        let source = source.clone();
        self.call(Call::read("read an image's format"), move |connect| {
            let is_local = connect.uri().is_ok_and(|uri| uri.contains(":///"));
            let path = source_path(connect, &source).filter(|_| is_local);
            Ok(path.and_then(|path| image_format::read(Path::new(&path)).ok()))
        })
    }

    pub fn disk_sizes(&self, vm: &VmId) -> BoxFuture<'static, Result<Vec<DiskSize>, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::read("read disk sizes"), vm);
        self.call(call, move |connect| options::disk_sizes(connect, &id))
    }

    /// Runs `work` on a worker.
    pub(crate) fn call<T: Send + 'static>(
        &self,
        call: Call,
        work: impl FnOnce(&Connect) -> Result<T, VcError> + Send + 'static,
    ) -> BoxFuture<'static, Result<T, VcError>> {
        call_on(&self.shared, call, work)
    }
}

/// Starts `work` on a worker, and returns a future for its result.
pub fn call_on<T: Send + 'static>(
    shared: &Arc<Shared>,
    call: Call,
    work: impl FnOnce(&Connect) -> Result<T, VcError> + Send + 'static,
) -> BoxFuture<'static, Result<T, VcError>> {
    // The worker must not keep the pool alive, or its threads would never end.
    let weak = Arc::downgrade(shared);
    let result = shared
        .workers
        .run(Class::Normal, call, move || with_connect(&weak, work));
    Box::pin(result.wait())
}

/// Runs `call` if the connection is still open.
fn with_connect<T>(
    shared: &Weak<Shared>,
    call: impl FnOnce(&Connect) -> Result<T, VcError>,
) -> Result<T, VcError> {
    let connect = shared
        .upgrade()
        .and_then(|shared| shared.connect())
        .ok_or_else(VcError::connection_lost)?;
    call(&connect).map_err(|error| match connect.is_alive() {
        Ok(true) => error,
        // The call only failed because the connection did.
        _ => match error.detail() {
            Some(detail) => VcError::connection_lost().with_detail(detail.clone()),
            None => VcError::connection_lost(),
        },
    })
}

fn open_and_check(uri: &Uri, auth: &AuthBroker) -> Result<(Connect, Capabilities), VcError> {
    let connect = open::open(uri, auth)?;
    let capabilities = host::capabilities(&connect).map_err(|error: Error| from_virt(&error))?;
    Ok((connect, capabilities))
}

impl Drop for LibvirtConnection {
    fn drop(&mut self) {
        // The sync thread closes it, because that can block.
        let _ = self.sync.send(Message::Stop);
    }
}

impl Connection for LibvirtConnection {
    fn provider(&self) -> ProviderId {
        PROVIDER_ID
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
        let (uri, auth) = (self.uri.clone(), self.auth.clone());
        let capabilities = Arc::clone(&self.capabilities);
        let (shared, sync) = (Arc::downgrade(&self.shared), self.sync.clone());
        run_on_thread(Call::change("reconnect"), move || {
            let (connect, new_capabilities) = open_and_check(&uri, &auth)?;
            *capabilities.lock().unwrap() = Arc::new(new_capabilities);
            if let Some(shared) = shared.upgrade() {
                *shared.connect.lock().unwrap() = Some(connect.clone());
            }
            // Fails when the connection was dropped in the meantime.
            sync.send(Message::Attach(connect))
                .map_err(|_| VcError::cancelled())
        })
    }

    fn power(&self, vm: &VmId, action: PowerAction) -> BoxFuture<'static, Result<(), VcError>> {
        if !self.capabilities().can(action) {
            return Box::pin(std::future::ready(Err(VcError::unsupported())));
        }
        let (id, sync) = (vm.clone(), self.sync.clone());
        let name = match action {
            PowerAction::Start => "start",
            PowerAction::StartPaused => "start paused",
            PowerAction::StartWithNewNvram => "start with new nvram",
            PowerAction::ShutDown => "shut down",
            PowerAction::Reboot => "reboot",
            PowerAction::ForceOff => "force off",
            PowerAction::ForceReset => "force reset",
            PowerAction::Pause => "pause",
            PowerAction::Resume => "resume",
            PowerAction::Save => "save state",
            PowerAction::DiscardSavedState => "discard saved state",
        };
        let class = match action {
            PowerAction::Save => Class::Save,
            PowerAction::ForceOff => Class::Urgent,
            action if action.starts() => Class::Start,
            _ => Class::Normal,
        };
        let call = self.about(Call::change(name), vm);
        let is_forced = action == PowerAction::ForceOff;
        let was_starting = is_forced && self.shared.workers.cancel_power(vm);
        let shared = Arc::downgrade(&self.shared);
        let work = move |connect: &Connect| {
            let domain = lookup(connect, &id).map_err(|error| from_virt(&error))?;
            let from = Time::now();
            let result = power(connect, &domain, action);
            // It was still off, and now it stays off.
            if was_starting
                && let Err(error) = &result
                && error.kind() == ErrorKind::InvalidState
            {
                return Ok(());
            }
            result.inspect_err(|error| {
                // Otherwise it was refused before QEMU did anything.
                let has_run = error.kind() != ErrorKind::InvalidState;
                if action.starts() && has_run {
                    qemu_log::note(connect, &domain, Some(from), Time::now());
                }
            })?;
            if action.starts() {
                qemu_log::check_sound(connect, &domain, from);
            }
            // libvirt has no event for saved states.
            if matches!(action, PowerAction::Save | PowerAction::DiscardSavedState) {
                let _ = sync.send(Message::Refresh(id));
            }
            Ok(())
        };
        let workers = &self.shared.workers;
        let result = workers.power(vm, class, call, move || with_connect(&shared, work));
        Box::pin(result.wait())
    }

    fn set_autostart(
        &self,
        vm: &VmId,
        autostart: Autostart,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        let has_once = self.capabilities().autostart_once;
        if autostart == Autostart::Once && !has_once {
            return Box::pin(std::future::ready(Err(VcError::unsupported())));
        }
        self.change("set autostart", vm, move |connect, id| {
            manage::set_autostart(connect, id, autostart, has_once)
        })
    }

    fn set_app_metadata(
        &self,
        vm: &VmId,
        change: AppMetadata,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        let name = match change {
            AppMetadata::Folder(_) => "set folder",
            AppMetadata::Icon(_) => "set icon",
            AppMetadata::Notes(_) => "set notes",
        };
        self.change(name, vm, |connect, id| {
            manage::set_app_metadata(connect, id, change)
        })
    }

    fn add_display(&self, vm: &VmId, kind: ConsoleKind) -> BoxFuture<'static, Result<(), VcError>> {
        self.change("add display", vm, move |connect, id| {
            manage::add_display(connect, id, kind)
        })
    }

    fn rename_plan(
        &self,
        vm: &VmId,
        name: &str,
    ) -> BoxFuture<'static, Result<Vec<RenameFile>, VcError>> {
        let (id, name) = (vm.clone(), name.to_owned());
        let call = self.about(Call::read("plan rename"), vm);
        self.call(call, move |connect| rename::plan(connect, &id, &name))
    }

    fn rename(
        &self,
        vm: &VmId,
        display_name: &str,
        name: Option<NewName>,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        let title = display_name.to_owned();
        self.change("rename", vm, move |connect, id| {
            rename::rename(connect, id, &title, name)
        })
    }

    fn finish_rename(&self, vm: &VmSummary) -> JobHandle {
        let new = vm.pending_rename.as_deref().unwrap_or(&vm.name);
        let text = |text: String| text.replace("{old}", &vm.name).replace("{new}", new);
        let (title, done) = if new == vm.name {
            (
                gettext("Renaming the files of {old}"),
                gettext("The files of {old} have new names"),
            )
        } else {
            (
                gettext("Renaming {old} to {new}"),
                gettext("{old} is now called {new}"),
            )
        };
        let spec = JobSpec {
            title: text(title),
            done: text(done),
            can_cancel: false,
        };
        self.job(spec, &vm.id, rename::finish)
    }

    fn delete_plan(&self, vm: &VmId) -> BoxFuture<'static, Result<DeletePlan, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::read("plan delete"), vm);
        self.call(call, move |connect| delete::plan(connect, &id))
    }

    fn delete(&self, vm: &VmSummary, files: Vec<VmFile>) -> JobHandle {
        let text = |text: String| text.replace("{vm}", vm.display_name());
        let spec = JobSpec {
            title: text(gettext("Deleting {vm}")),
            done: text(gettext("{vm} was deleted")),
            // Half of its files are of no use to anyone.
            can_cancel: false,
        };
        self.job(spec, &vm.id, move |connect, id, job| {
            delete::delete(connect, id, &files, job)
        })
    }

    fn guest_addresses(
        &self,
        vm: &VmId,
    ) -> BoxFuture<'static, Result<Option<GuestAddresses>, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::poll("read addresses"), vm);
        self.call(call, move |connect| {
            manage::guest_addresses(connect, &id, None)
        })
    }

    fn console_source(
        &self,
        vm: &VmId,
        kind: ConsoleKind,
    ) -> BoxFuture<'static, Result<ConsoleSource, VcError>> {
        if !self.capabilities().consoles.contains(&kind) {
            return Box::pin(std::future::ready(Err(VcError::unsupported())));
        }
        let id = vm.clone();
        let shared = Arc::downgrade(&self.shared);
        let call = self.about(Call::read("find console"), vm);
        self.call(call, move |connect| {
            let domain = lookup(connect, &id).map_err(|error| from_virt(&error))?;
            if !domain.is_active().map_err(|error| from_virt(&error))? {
                return Err(VcError::new(
                    ErrorKind::InvalidState,
                    gettext("The virtual machine is not running"),
                ));
            }
            let xml = domain.xml_desc(0).map_err(|error| from_virt(&error))?;
            let definition =
                DomainDef::parse(xml).map_err(|error| VcError::internal(error.to_string()))?;
            let index = definition
                .graphics_types()
                .iter()
                .position(|graphics| host::console_kind(graphics) == Some(kind))
                .ok_or_else(|| {
                    VcError::new(
                        ErrorKind::Unsupported,
                        gettext("The virtual machine does not have this type of display"),
                    )
                })?;
            let card = definition.render_node(index).map(PathBuf::from);
            Ok(console::source(shared, id, kind, index as u32, card))
        })
    }

    fn device_activity(&self, vm: &VmId) -> BoxFuture<'static, Result<DeviceActivity, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::poll("read activity"), vm);
        self.call(call, move |connect| manage::device_activity(connect, &id))
    }

    fn stats(
        &self,
        request: StatsRequest,
    ) -> BoxFuture<'static, Result<BTreeMap<VmId, VmStats>, VcError>> {
        let shared = Arc::downgrade(&self.shared);
        self.call(Call::poll("read stats"), move |connect| {
            let shared = shared.upgrade().ok_or_else(VcError::connection_lost)?;
            vm_stats::read(connect, request, &shared.asked_for_memory)
        })
    }

    fn disk_usage(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<Usage>, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::read("read disk usage"), vm);
        self.call(call, move |connect| options::disk_usage(connect, &id))
    }

    fn save_progress(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<f64>, VcError>> {
        let id = vm.clone();
        let call = self.about(Call::poll("read save progress"), vm);
        self.call(call, move |connect| manage::save_progress(connect, &id))
    }

    fn host_info(&self) -> BoxFuture<'static, Result<HostInfo, VcError>> {
        self.call(Call::poll("read host"), |connect| {
            host::info(connect).map_err(|error| from_virt(&error))
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// For work that can take minutes, such as waiting for a password.
pub fn run_on_thread<T: Send + 'static>(
    call: Call,
    work: impl FnOnce() -> Result<T, VcError> + Send + 'static,
) -> BoxFuture<'static, Result<T, VcError>> {
    let (sender, result) = async_channel::bounded(1);
    let step = Span::current();
    let spawned = thread::Builder::new()
        .name("vc-connect".into())
        .spawn(move || {
            let _ = sender.try_send(step.in_scope(|| call.run(work)));
        });
    Box::pin(async move {
        spawned.map_err(|error| VcError::internal(format!("could not start a thread: {error}")))?;
        result
            .recv()
            .await
            .unwrap_or_else(|_| Err(VcError::internal("connecting panicked")))
    })
}
