// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Keeps the app's list of VMs up to date. One thread for each connection
//! owns the list, so updates always go out in the right order.

use std::collections::{BTreeMap, HashSet};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gettextrs::gettext;
use virt::connect::Connect;
use virt::error::ErrorNumber;
use virtual_commando_core::{ErrorDetail, ErrorKind, ModelUpdate, ObjectKind, VcError, VmId};

use crate::domain::{DomainState, lookup};
use crate::error::from_virt;
use crate::events::{CloseReason, Event, Sink, Subscription};
use crate::workers::WorkerPool;

/// How long to collect events before reading what changed, so that a burst of
/// them causes one update.
const COALESCE: Duration = Duration::from_millis(50);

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
    Stop,
}

/// What the sync thread shares with `LibvirtConnection`.
pub struct Shared {
    /// `None` while disconnected.
    pub connect: Mutex<Option<Connect>>,
    pub workers: WorkerPool,
}

impl Shared {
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
}

/// What a batch of events says to read again.
#[derive(Default)]
struct Batch {
    vms: Vec<VmId>,
    objects: Vec<ObjectKind>,
    closed: Option<CloseReason>,
}

impl Sync {
    pub fn new(
        shared: Arc<Shared>,
        updates: async_channel::Sender<ModelUpdate>,
        sender: Sender<Message>,
    ) -> Self {
        Self {
            shared,
            updates,
            sender,
            generation: 0,
            subscription: None,
            vms: BTreeMap::new(),
        }
    }

    pub fn run(mut self, inbox: &Receiver<Message>) {
        // It cannot disconnect, because `self` has a sender.
        while let Ok(message) = inbox.recv() {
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
                    Message::Stop => {
                        self.detach();
                        return;
                    }
                }
                let left = deadline.saturating_duration_since(Instant::now());
                next = inbox.recv_timeout(left).ok();
            }
            self.process(batch);
        }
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
        self.refresh(connect, ids);
        Ok(())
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
                let read = self.shared.workers.run({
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
                Ok(Some(state)) => self.update(state),
                Ok(None) => self.remove(&id),
                // Keep what we know. If the connection is gone, the close
                // event is on its way.
                Err(error) => tracing::warn!("Could not read VM {id}: {}", error.full_text()),
            }
        }
    }

    fn update(&mut self, state: DomainState) {
        let state = Arc::new(state);
        let summary = state.summary();
        match self.vms.insert(state.id.clone(), Arc::clone(&state)) {
            None => self.send(ModelUpdate::Added(summary)),
            Some(old) if old != state => self.send(ModelUpdate::Changed(summary)),
            Some(_) => {}
        }
    }

    fn remove(&mut self, id: &VmId) {
        if self.vms.remove(id).is_some() {
            self.send(ModelUpdate::Removed(id.clone()));
        }
    }

    fn lose(&mut self, error: VcError) {
        tracing::warn!("Lost the libvirt connection: {}", error.full_text());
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
            Event::Domain { uuid, .. } => return self.add_vm(VmId::new(uuid)),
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
