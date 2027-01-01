// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Keeps the app's list of VMs up to date. One thread for each connection
//! owns the list, so updates always go out in the right order.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gettextrs::gettext;
use virt::connect::Connect;
use virt::domain::Domain;
use virt::error::ErrorNumber;
use virt::sys;
use virtual_commando_core::{ErrorDetail, ErrorKind, ModelUpdate, ObjectKind, Time, VcError, VmId};
use virtual_commando_xml::{Change, DomainDef};

use crate::call::Call;
use crate::domain::{DomainState, lookup};
use crate::error::from_virt;
use crate::events::{CloseReason, DomainEvent, Event, Sink, Subscription};
use crate::outside::{self, Before};
use crate::past::{Past, PastVms, Run};
use crate::workers::{Class, WorkerPool};
use crate::{options, private_names, process, qemu_log, vm_stats};

/// How long to collect events before reading what changed, so that a burst of
/// them causes one update.
const COALESCE: Duration = Duration::from_millis(50);

/// How often to look if another program discarded a saved state.
const SAVED_STATES_INTERVAL: Duration = Duration::from_secs(1);

pub enum Message {
    /// Use this connection from now on, and send the full list.
    Attach(Connect),
    Event {
        /// Which connection it is from.
        generation: u64,
        event: Event,
    },
    /// Read a VM again after a change that libvirt has no event for.
    Refresh(VmId),
    /// The app itself has changed a VM. The stored definitions from right
    /// before and after that, if there were any.
    Changed(VmId, Option<Box<(DomainDef, DomainDef)>>),
    /// The user has seen these changes to the stored definition by another
    /// program. They start from `DomainState::known`.
    Seen(VmId, Vec<Change>),
    Stop,
}

/// What the sync thread shares with `LibvirtConnection`.
pub struct Shared {
    /// `None` while disconnected.
    pub connect: Mutex<Option<Connect>>,
    /// Of every VM, because the log should not only have IDs.
    pub names: Mutex<HashMap<VmId, String>>,
    pub workers: WorkerPool,
    /// The VMs that the app changes at the moment, and how many times.
    pub changing: Mutex<HashMap<VmId, usize>>,
    /// The VMs that report their memory use because of the app.
    pub asked_for_memory: vm_stats::Asked,
}

impl Shared {
    /// For the log. Empty if it is not known.
    pub fn name_of(&self, vm: &VmId) -> String {
        let names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        names.get(vm).cloned().unwrap_or_default()
    }

    fn set_name(&self, vm: &VmId, name: Option<&str>) {
        let mut names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        match name {
            Some(name) => names.insert(vm.clone(), name.into()),
            None => names.remove(vm),
        };
    }

    fn is_changing(&self, vm: &VmId) -> bool {
        let changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        changing.contains_key(vm)
    }

    pub fn connect(&self) -> Option<Connect> {
        self.connect.lock().unwrap().clone()
    }
}

pub struct Sync {
    shared: Arc<Shared>,
    updates: async_channel::Sender<ModelUpdate>,
    /// For the event callbacks.
    sender: Sender<Message>,
    generation: u64,
    subscription: Option<Subscription>,
    vms: BTreeMap<VmId, Arc<DomainState>>,
    /// How they were, also before the app was closed.
    past: PastVms,
    /// The networks and pools that are in the log.
    logged: HashSet<(&'static str, String, String)>,
    /// When a VM started, if we saw it.
    starts: HashMap<VmId, Time>,
    /// The address of the connection.
    uri: String,
    /// Whether it reads what happened while it was not connected, so that it
    /// cannot tell when.
    is_late: bool,
}

/// What a batch of events says to read again.
#[derive(Default)]
struct Batch {
    vms: Vec<VmId>,
    /// Those of them that restarted without turning off.
    rebooted: Vec<VmId>,
    objects: Vec<ObjectKind>,
    closed: Option<CloseReason>,
}

impl Sync {
    pub fn new(
        shared: Arc<Shared>,
        updates: async_channel::Sender<ModelUpdate>,
        sender: Sender<Message>,
        past: PastVms,
        uri: String,
    ) -> Self {
        Self {
            shared,
            updates,
            sender,
            generation: 0,
            subscription: None,
            vms: BTreeMap::new(),
            past,
            logged: HashSet::new(),
            starts: HashMap::new(),
            uri,
            is_late: false,
        }
    }

    pub fn run(mut self, inbox: &Receiver<Message>) {
        let mut next_check = Instant::now();
        loop {
            let message = if self.has_saved_states() {
                inbox.recv_timeout(next_check.saturating_duration_since(Instant::now()))
            } else {
                inbox.recv().map_err(RecvTimeoutError::from)
            };
            // It cannot disconnect, because `self` has a sender.
            if let Ok(message) = message
                && !self.handle(message, inbox)
            {
                return;
            }
            if Instant::now() >= next_check {
                self.check_saved_states();
                next_check = Instant::now() + SAVED_STATES_INTERVAL;
            }
        }
    }

    /// Handles a message, and those that follow right after it. Returns
    /// whether to go on.
    fn handle(&mut self, message: Message, inbox: &Receiver<Message>) -> bool {
        let mut batch = Batch::default();
        let mut next = Some(message);
        let deadline = Instant::now() + COALESCE;
        while let Some(message) = next.take() {
            match message {
                Message::Attach(connect) => {
                    // The full list covers everything so far.
                    batch = Batch::default();
                    self.attach(connect);
                    break;
                }
                Message::Event { generation, event } if generation == self.generation => {
                    batch.add(event);
                }
                // From a connection that has been replaced.
                Message::Event { .. } => {}
                Message::Refresh(id) => batch.add_vm(id),
                Message::Changed(id, change) => {
                    self.accept_own(&id, change.as_deref());
                    batch.add_vm(id);
                }
                Message::Seen(id, changes) => {
                    self.accept(&id, &changes);
                    batch.add_vm(id);
                }
                Message::Stop => {
                    self.detach();
                    return false;
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            next = inbox.recv_timeout(left).ok();
        }
        self.process(batch);
        true
    }

    /// Whether the app shows any, while it is connected.
    fn has_saved_states(&self) -> bool {
        self.subscription.is_some() && self.vms.values().any(|vm| vm.has_managed_save)
    }

    /// libvirt has no event for discarding a saved state. Creating one stops
    /// the VM, which has an event. So this only asks while there are any, with
    /// one call for all VMs, and reads those again that lost theirs.
    fn check_saved_states(&mut self) {
        let Some(connect) = self.shared.connect().filter(|_| self.has_saved_states()) else {
            return;
        };
        let call = Call::poll("list saved states");
        let list = self.shared.workers.run(Class::Urgent, call, {
            let connect = connect.clone();
            move || {
                let ids = connect
                    .list_all_domains(sys::VIR_CONNECT_LIST_DOMAINS_MANAGEDSAVE)
                    .and_then(|domains| domains.iter().map(Domain::uuid_string).collect());
                let ids: Vec<String> = ids.map_err(|error| from_virt(&error))?;
                Ok(ids.into_iter().map(VmId::new).collect::<HashSet<_>>())
            }
        });
        // The call has logged the error.
        let Ok(saved) = list.wait_blocking() else {
            return;
        };
        let shown = self.vms.values().filter(|vm| vm.has_managed_save);
        let lost = shown.map(|vm| &vm.id).filter(|id| !saved.contains(id));
        let lost = lost.cloned().collect();
        self.refresh(&connect, lost);
    }

    fn send(&self, update: ModelUpdate) {
        // Fails when the app no longer listens, which is fine.
        let _ = self.updates.try_send(update);
    }

    fn process(&mut self, batch: Batch) {
        if let Some(reason) = batch.closed {
            self.lose(close_error(reason));
            return;
        }
        if let Some(connect) = self.shared.connect() {
            self.refresh(&connect, batch.vms);
        }
        for id in batch.rebooted {
            if let Some(vm) = self.vms.get(&id) {
                tracing::info!(vm = vm.name, id = id.as_str(), "VM restarted");
                self.send(ModelUpdate::Rebooted(id));
            }
        }
        let has_new = batch
            .objects
            .iter()
            .any(|kind| matches!(kind, ObjectKind::Network | ObjectKind::StoragePool));
        if let Some(connect) = self.shared.connect().filter(|_| has_new) {
            self.log_objects(&connect);
        }
        for kind in batch.objects {
            self.send(ModelUpdate::ObjectsChanged(kind));
        }
    }

    fn attach(&mut self, connect: Connect) {
        self.subscription = None;
        // Drop the old one after unlocking, because that can talk to the host.
        let old = self.shared.connect.lock().unwrap().replace(connect.clone());
        drop(old);
        let reconnected = self.generation > 0;
        self.generation += 1;
        if let Err(error) = self.try_attach(&connect) {
            self.lose(from_virt(&error));
            return;
        }
        if reconnected {
            for kind in [
                ObjectKind::Network,
                ObjectKind::StoragePool,
                ObjectKind::HostDevice,
                ObjectKind::Secret,
            ] {
                self.send(ModelUpdate::ObjectsChanged(kind));
            }
        }
        self.send(ModelUpdate::Synced);
    }

    fn try_attach(&mut self, connect: &Connect) -> Result<(), virt::error::Error> {
        // A host that goes away without closing the connection is noticed
        // after 5 s × 3. The test driver has no keepalive.
        if let Err(error) = connect.set_keep_alive(5, 3)
            && !error.code().is(ErrorNumber::NoSupport)
        {
            tracing::warn!("Could not turn on keepalive: {error}");
        }
        // Subscribing first means that a change while listing is not missed.
        // Its event waits in the inbox.
        self.subscription = Some(Subscription::new(connect, self.sink())?);
        let domains = connect.list_all_domains(0)?;
        let mut ids = Vec::with_capacity(domains.len());
        for domain in &domains {
            ids.push(VmId::new(domain.uuid_string()?));
        }
        let listed: HashSet<&VmId> = ids.iter().collect();
        let gone: Vec<_> = self
            .vms
            .keys()
            .filter(|id| !listed.contains(id))
            .cloned()
            .collect();
        for id in gone {
            self.remove(&id);
        }
        self.past.keep_only(|id| listed.contains(id));
        self.is_late = true;
        self.refresh(connect, ids);
        self.is_late = false;
        self.log_objects(connect);
        Ok(())
    }

    /// Logs what each network and storage pool is, once. A report needs that to
    /// replace their names with what they are.
    fn log_objects(&mut self, connect: &Connect) {
        let networks = options::networks(connect).unwrap_or_default();
        let networks = networks.into_iter().map(|(network, _)| {
            let mode = network
                .mode
                .map_or("isolated".into(), |mode| mode.to_string());
            ("network", network.name, mode)
        });
        let pools = options::pools(connect).unwrap_or_default().into_iter();
        let pools = pools.map(|pool| {
            let kind = pool.kind.map_or("unknown".into(), |kind| kind.to_string());
            ("pool", pool.name, kind)
        });
        for object in networks.chain(pools) {
            if !self.logged.contains(&object) {
                let (what, name, kind) = &object;
                tracing::debug!(name, kind, "{what} found");
                self.logged.insert(object);
            }
        }
    }

    fn sink(&self) -> Sink {
        let sender = self.sender.clone();
        let generation = self.generation;
        Arc::new(move |event| {
            tracing::trace!("libvirt event: {event:?}");
            let _ = sender.send(Message::Event { generation, event });
        })
    }

    /// Reads these VMs on the workers, and passes on what changed.
    fn refresh(&mut self, connect: &Connect, ids: Vec<VmId>) {
        let reads: Vec<_> = ids
            .into_iter()
            .map(|id| {
                let connect = connect.clone();
                let call = Call::poll("read VM").vm(self.shared.name_of(&id), id.as_str());
                let read = self.shared.workers.run(Class::Urgent, call, {
                    let id = id.clone();
                    move || match lookup(&connect, &id) {
                        Ok(domain) => DomainState::read(&domain),
                        Err(error) if error.code().is(ErrorNumber::NoDomain) => Ok(None),
                        Err(error) => Err(from_virt(&error)),
                    }
                });
                (id, read)
            })
            .collect();
        for (id, read) in reads {
            match read.wait_blocking() {
                Ok(Some(state)) => self.update(connect, state),
                Ok(None) => self.remove(&id),
                // Keep what we know. If the connection is gone, the close
                // event is on its way. The call has logged the error.
                Err(_) => {}
            }
        }
    }

    fn update(&mut self, connect: &Connect, mut state: DomainState) {
        self.sort_out(&mut state);
        let state = Arc::new(state);
        self.shared.set_name(&state.id, Some(&state.name));
        self.log_state(connect, &state);
        let summary = state.summary();
        match self.vms.insert(state.id.clone(), Arc::clone(&state)) {
            None => self.send(ModelUpdate::Added(summary)),
            Some(old) if old != state => self.send(ModelUpdate::Changed(summary)),
            Some(_) => {}
        }
    }

    /// The app itself made these changes to the stored definition.
    fn accept_own(&mut self, id: &VmId, change: Option<&(DomainDef, DomainDef)>) {
        let shared = Arc::clone(&self.shared);
        let mut changing = shared
            .changing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = changing.get_mut(id) {
            *count -= 1;
            if *count == 0 {
                changing.remove(id);
            }
        }
        drop(changing);
        if let (Some(past), Some((before, after))) = (self.past.get(id), change) {
            let known = outside::accept_own(&past.known, before, after);
            let past = Past {
                known,
                ..past.clone()
            };
            self.past.set(id, Some(past));
        }
    }

    fn accept(&mut self, id: &VmId, changes: &[Change]) {
        let state = self.vms.get(id).and_then(|state| state.inactive.as_ref());
        if let (Some(past), Some(inactive)) = (self.past.get(id), state) {
            let known = outside::accept(&past.known, inactive, changes);
            let past = Past {
                known,
                ..past.clone()
            };
            self.past.set(id, Some(past));
        }
    }

    /// Finds out since when a VM is on, or when it last was.
    fn find_run(&self, new: &DomainState) -> Run {
        let old = self.vms.get(&new.id);
        // Otherwise it can have been on and off without the app.
        let was_active = old.map(|old| old.live.is_some()).filter(|_| !self.is_late);
        let past = self.past.get(&new.id).map(|past| past.run);
        let past = past.unwrap_or_default();
        match (was_active, new.live.is_some()) {
            (Some(true), true) | (Some(false), false) => past,
            (Some(false), true) => Run::on_since(Some(Time::now())),
            (Some(true), false) => past.stopped(Some(Time::now())),
            (None, true) => {
                let is_local = self.uri.contains(":///");
                Run::on_since(process::start_of_vm(&new.id).filter(|_| is_local))
            }
            (None, false) => match qemu_log::last_run(&self.uri, &new.name) {
                Some(run) => Run {
                    is_on: false,
                    started: run.started,
                    stopped: run.stopped,
                },
                None if past.is_on => past.stopped(None),
                None => past,
            },
        }
    }

    /// Finds out what another program changed, in the running VM and in the
    /// stored definition.
    fn sort_out(&mut self, new: &mut DomainState) {
        let run = self.find_run(new);
        new.last_run = run.last_run().filter(|_| new.live.is_none());
        let old = self.vms.get(&new.id);
        let past = self.past.get(&new.id);
        let is_active = new.live.is_some();
        let has_started =
            is_active && old.is_some_and(|old| old.live.is_none() && !old.has_managed_save);
        let known = past.map(|past| past.known.clone());
        // It had its chance to be seen.
        let known = known.filter(|_| !has_started).or(new.inactive.clone());
        if !self.shared.is_changing(&new.id) {
            new.known.clone_from(&known);
        }
        if is_active {
            let before = match past {
                _ if has_started => Before::Started,
                Some(past) => Before::Known(past),
                None => Before::Unknown,
            };
            outside::sort_out(new, &before);
        }
        let next = match (past, known) {
            // It continues with how it ran.
            (Some(past), Some(known)) if !is_active && new.has_managed_save => Some(Past {
                known,
                run,
                ..past.clone()
            }),
            (_, Some(known)) => Past::of(new, known, run),
            (_, None) => None,
        };
        self.past.set(&new.id, next);
        let is_new = |old: &Arc<DomainState>| old.outside != new.outside;
        if !new.outside.is_empty() && self.vms.get(&new.id).is_none_or(is_new) {
            let count = new.outside.len();
            tracing::info!(
                vm = new.name,
                id = new.id.as_str(),
                count,
                "changed outside the app"
            );
        }
    }

    /// Logs what is new. A step of the user can be the reason, but libvirt does
    /// not tell which.
    fn log_state(&mut self, connect: &Connect, new: &DomainState) {
        let (vm, id) = (new.name.as_str(), new.id.as_str());
        let Some(old) = self.vms.get(&new.id) else {
            let os = new.described().and_then(|definition| definition.os_id());
            let title = new.described().and_then(|definition| definition.title());
            let state = &new.state;
            tracing::debug!(vm, id, title, ?state, reason = new.reason, os, "VM found");
            if let Some(definition) = new.definition() {
                let is_efi = definition
                    .firmware()
                    .map(|firmware| format!("{firmware:?}"));
                tracing::debug!(
                    vm,
                    id,
                    vcpus = definition.vcpus(),
                    memory_mib = definition.memory().map(|bytes| bytes / 1024 / 1024),
                    machine = definition.element().get("os/type@machine"),
                    firmware = is_efi,
                    devices = definition.devices().count(),
                    "VM hardware"
                );
                private_names::log(vm, &private_names::private_names(definition));
            }
            return;
        };
        if old.definition() != new.definition() {
            let names = |state: &DomainState| state.definition().map(private_names::private_names);
            if let Some(names) = names(new).filter(|new| names(old).as_ref() != Some(new)) {
                private_names::log(vm, &names);
            }
        }
        let title = |state: &DomainState| {
            let title = state.described().and_then(|definition| definition.title());
            title.map(str::to_owned)
        };
        let new_title = title(new);
        if old.name != new.name || title(old) != new_title {
            tracing::info!(vm, id, old = old.name, title = new_title, "VM renamed");
        }
        let (was_active, is_active) = (old.state.is_active(), new.state.is_active());
        if old.state != new.state || (is_active && old.reason != new.reason) {
            tracing::info!(
                vm, id, from = ?old.state, to = ?new.state, reason = new.reason, "state changed"
            );
        }
        if old.has_managed_save != new.has_managed_save {
            let saved = new.has_managed_save;
            tracing::info!(vm, id, saved, "saved state changed");
        }
        if !was_active && is_active {
            self.starts.insert(new.id.clone(), Time::now());
        }
        if was_active && !is_active {
            let start = self.starts.remove(&new.id);
            // "failed" is a start that did not work.
            if matches!(new.reason.as_str(), "crashed" | "failed")
                && let Ok(domain) = lookup(connect, &new.id)
            {
                tracing::error!(target: "virtual_commando::qemu", vm, id, "the VM crashed");
                qemu_log::note(connect, &domain, start, Time::now());
            }
        }
    }

    fn remove(&mut self, id: &VmId) {
        if let Some(old) = self.vms.remove(id) {
            tracing::info!(vm = old.name, id = id.as_str(), "VM gone");
            self.shared.set_name(id, None);
            self.starts.remove(id);
            self.past.forget(id);
            self.send(ModelUpdate::Removed(id.clone()));
        }
    }

    fn lose(&mut self, error: VcError) {
        tracing::warn!("connection lost\n{}", error.log_text());
        self.detach();
        // Ignore what is still in the inbox from this connection.
        self.generation += 1;
        self.send(ModelUpdate::ConnectionLost(error));
    }

    /// Closes the connection once the calls in progress are done.
    fn detach(&mut self) {
        self.subscription = None;
        let connect = self.shared.connect.lock().unwrap().take();
        drop(connect);
    }
}

impl Batch {
    fn add(&mut self, event: Event) {
        let kind = match event {
            Event::Domain { uuid, kind } => {
                let id = VmId::new(uuid);
                if kind == DomainEvent::Rebooted && !self.rebooted.contains(&id) {
                    self.rebooted.push(id.clone());
                }
                return self.add_vm(id);
            }
            Event::Closed(reason) => {
                self.closed = Some(reason);
                return;
            }
            Event::Network { .. } => ObjectKind::Network,
            Event::StoragePool { .. } => ObjectKind::StoragePool,
            Event::NodeDevice { .. } => ObjectKind::HostDevice,
            Event::Secret { .. } => ObjectKind::Secret,
        };
        if !self.objects.contains(&kind) {
            self.objects.push(kind);
        }
    }

    fn add_vm(&mut self, id: VmId) {
        if !self.vms.contains(&id) {
            self.vms.push(id);
        }
    }
}

fn close_error(reason: CloseReason) -> VcError {
    let summary = match reason {
        CloseReason::TimedOut => gettext("The host stopped responding"),
        CloseReason::Ended => gettext("libvirt stopped or was restarted"),
        CloseReason::Client | CloseReason::Error => return VcError::connection_lost(),
    };
    VcError::new(ErrorKind::ConnectionLost, summary).with_detail(ErrorDetail {
        message: format!("connection closed: {reason:?}"),
        source: "libvirt".into(),
        code: "close callback".into(),
    })
}
