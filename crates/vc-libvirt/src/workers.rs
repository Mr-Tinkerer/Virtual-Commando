// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use async_channel::Receiver;
use tracing::Span;
use virtual_commando_core::{VcError, VmId};

use crate::call::Call;

type Task = Box<dyn FnOnce() + Send>;

/// Calls to one host that can run at the same time. More threads would not
/// help: with five unfinished calls, libvirt reads nothing more from a
/// connection until one is done (`max_client_requests`). A job can add the
/// fifth.
const THREADS: usize = 4;

/// What a call is for. The ones that take longer come first, and are never
/// allowed to use up the threads that the later ones need.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Writes the memory of a VM to the disk, which can take minutes.
    Save,
    /// Starts a VM or restores its memory.
    Start,
    Normal,
    /// Forcing a VM off, and reading the VMs for the list.
    Urgent,
}

impl Class {
    const ALL: [Self; 4] = [Self::Save, Self::Start, Self::Normal, Self::Urgent];

    /// How many calls of this class and those before it can run at once.
    fn limit(self) -> usize {
        match self {
            Self::Save => 1,
            Self::Start => 2,
            Self::Normal => 3,
            Self::Urgent => THREADS,
        }
    }
}

struct Waiting {
    class: Class,
    /// If it is about a single one.
    vm: Option<VmId>,
    /// Whether nothing else may change the VM meanwhile.
    holds_vm: bool,
    task: Task,
}

#[derive(Default)]
struct State {
    /// In the order in which they came.
    waiting: VecDeque<Waiting>,
    running: Vec<Class>,
    /// The VMs that are being changed.
    held: HashSet<VmId>,
    is_closed: bool,
}

impl Waiting {
    fn held_vm(&self) -> Option<&VmId> {
        self.vm.as_ref().filter(|_| self.holds_vm)
    }
}

impl State {
    fn can_run(&self, call: &Waiting) -> bool {
        let is_free = |class: &Class| {
            let running = self.running.iter().filter(|running| *running <= class);
            running.count() < class.limit()
        };
        let mut classes = Class::ALL.iter().filter(|class| **class >= call.class);
        classes.all(is_free) && call.held_vm().is_none_or(|vm| !self.held.contains(vm))
    }

    /// Takes the oldest call of the most urgent class that has one to run.
    fn take_next(&mut self) -> Option<Waiting> {
        let index = Class::ALL.iter().rev().find_map(|class| {
            let mut waiting = self.waiting.iter();
            waiting.position(|call| call.class == *class && self.can_run(call))
        })?;
        let call = self.waiting.remove(index)?;
        self.running.push(call.class);
        self.held.extend(call.held_vm().cloned());
        Some(call)
    }
}

#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    changed: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        let state = self.changed.wait(state);
        state.unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self) {
        let mut state = self.lock();
        loop {
            if let Some(call) = state.take_next() {
                drop(state);
                let (class, vm) = (call.class, call.held_vm().cloned());
                (call.task)();
                state = self.lock();
                if let Some(index) = state.running.iter().position(|other| *other == class) {
                    state.running.swap_remove(index);
                }
                if let Some(vm) = vm {
                    state.held.remove(&vm);
                }
                self.changed.notify_all();
            } else if state.is_closed && state.waiting.is_empty() {
                return;
            } else {
                state = self.wait(state);
            }
        }
    }
}

/// Threads for blocking libvirt calls. They end when the pool is dropped and
/// the calls in progress are done.
pub struct WorkerPool {
    queue: Arc<Queue>,
}

impl WorkerPool {
    pub fn new() -> std::io::Result<Self> {
        // Dropping it after an error ends the threads that did start.
        let pool = Self {
            queue: Arc::default(),
        };
        for _ in 0..THREADS {
            let queue = Arc::clone(&pool.queue);
            thread::Builder::new()
                .name("vc-worker".into())
                .spawn(move || queue.work())?;
        }
        Ok(pool)
    }

    /// Queues `work` right away, whether or not anyone waits for the result.
    /// In the log, it belongs to the current step.
    pub fn run<T: Send + 'static>(
        &self,
        class: Class,
        call: Call,
        work: impl FnOnce() -> Result<T, VcError> + Send + 'static,
    ) -> Pending<T> {
        self.queue_call(class, None, false, call, work)
    }

    /// The same for a power action of `vm`, which `cancel_power` can cancel.
    pub fn power<T: Send + 'static>(
        &self,
        vm: &VmId,
        class: Class,
        call: Call,
        work: impl FnOnce() -> Result<T, VcError> + Send + 'static,
    ) -> Pending<T> {
        self.queue_call(class, Some(vm.clone()), false, call, work)
    }

    /// Cancels starting and saving `vm`, if that still waits for its turn.
    /// Returns whether it would have been started.
    pub fn cancel_power(&self, vm: &VmId) -> bool {
        let mut was_starting = false;
        self.queue.lock().waiting.retain(|call| {
            let is_power = matches!(call.class, Class::Save | Class::Start);
            let is_cancelled = is_power && call.vm.as_ref() == Some(vm);
            was_starting |= is_cancelled && call.class == Class::Start;
            !is_cancelled
        });
        was_starting
    }

    /// The same as `run` for a change of `vm`. It waits while something else changes
    /// that VM, without using up a thread.
    pub fn change<T: Send + 'static>(
        &self,
        vm: &VmId,
        class: Class,
        call: Call,
        work: impl FnOnce() -> Result<T, VcError> + Send + 'static,
    ) -> Pending<T> {
        self.queue_call(class, Some(vm.clone()), true, call, work)
    }

    fn queue_call<T: Send + 'static>(
        &self,
        class: Class,
        vm: Option<VmId>,
        holds_vm: bool,
        call: Call,
        work: impl FnOnce() -> Result<T, VcError> + Send + 'static,
    ) -> Pending<T> {
        let (sender, result) = async_channel::bounded(1);
        let step = Span::current();
        let task = Box::new(move || {
            let result = step.in_scope(|| call.run(work));
            let _ = sender.try_send(result);
        });
        let waiting = Waiting {
            class,
            vm,
            holds_vm,
            task,
        };
        self.queue.lock().waiting.push_back(waiting);
        self.queue.changed.notify_all();
        Pending(result)
    }

    /// Waits until nothing else changes `vm`, for a job that does. Must not be
    /// called on a worker or the GTK thread.
    pub fn hold(&self, vm: &VmId) -> Held {
        let mut state = self.queue.lock();
        while !state.held.insert(vm.clone()) {
            state = self.queue.wait(state);
        }
        Held {
            queue: Arc::clone(&self.queue),
            vm: vm.clone(),
        }
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        self.queue.lock().is_closed = true;
        self.queue.changed.notify_all();
    }
}

/// Nothing else changes the VM until this is dropped.
pub struct Held {
    queue: Arc<Queue>,
    vm: VmId,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.queue.lock().held.remove(&self.vm);
        self.queue.changed.notify_all();
    }
}

/// The result of a call that is still running or waiting for its turn.
pub struct Pending<T>(Receiver<Result<T, VcError>>);

impl<T> Pending<T> {
    pub async fn wait(self) -> Result<T, VcError> {
        self.0
            .recv()
            .await
            .unwrap_or_else(|_| Err(VcError::cancelled()))
    }

    /// Must not be called on the GTK thread.
    pub fn wait_blocking(self) -> Result<T, VcError> {
        self.0
            .recv_blocking()
            .unwrap_or_else(|_| Err(VcError::cancelled()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::mpsc;
    use std::time::Duration;

    /// Queues a call that runs until the sender is dropped. The receiver tells
    /// when it starts.
    fn block(
        pool: &WorkerPool,
        class: Class,
    ) -> (mpsc::Sender<()>, mpsc::Receiver<()>, Pending<()>) {
        let (stop, wait) = mpsc::channel::<()>();
        let (started, has_started) = mpsc::channel();
        let call = pool.run(class, Call::read("long"), move || {
            let _ = started.send(());
            let _ = wait.recv();
            Ok(())
        });
        (stop, has_started, call)
    }

    fn finishes(pending: Pending<()>) -> bool {
        let (sender, done) = mpsc::channel();
        thread::spawn(move || sender.send(pending.wait_blocking()));
        done.recv_timeout(Duration::from_secs(10)).is_ok()
    }

    const SOON: Duration = Duration::from_secs(10);
    const NOT_NOW: Duration = Duration::from_millis(100);

    #[test]
    fn long_calls_leave_threads_for_the_others() {
        let pool = WorkerPool::new().unwrap();
        // As many as there are threads, and more.
        let mut calls = Vec::new();
        for class in [Class::Save, Class::Start, Class::Normal] {
            let mut same: Vec<_> = (0..5).map(|_| block(&pool, class)).collect();
            same[0].1.recv_timeout(SOON).unwrap();
            assert!(same[1].1.recv_timeout(NOT_NOW).is_err(), "{class:?}");
            calls.append(&mut same);
        }
        assert!(finishes(pool.run(
            Class::Urgent,
            Call::read("a"),
            || Ok(())
        )));
        // The others get their turn when those are done.
        let (stops, waiting): (Vec<_>, Vec<_>) = calls
            .into_iter()
            .map(|(stop, _, call)| (stop, call))
            .unzip();
        drop(stops);
        assert!(waiting.into_iter().all(finishes));
    }

    #[test]
    fn a_change_only_waits_for_its_own_vm() {
        let pool = WorkerPool::new().unwrap();
        let (vm, other) = (VmId::new("a"), VmId::new("b"));
        let held = pool.hold(&vm);
        let waiting: Vec<_> = (0..5)
            .map(|_| pool.change(&vm, Class::Normal, Call::change("a"), || Ok(())))
            .collect();
        assert!(finishes(pool.change(
            &other,
            Class::Normal,
            Call::change("b"),
            || Ok(())
        )));
        assert!(waiting.iter().all(|call| call.0.is_empty()));
        drop(held);
        assert!(waiting.into_iter().all(finishes));
        // The last change may still be giving the VM back.
        drop(pool.hold(&vm));
    }

    #[test]
    fn a_waiting_start_can_be_cancelled() {
        let pool = WorkerPool::new().unwrap();
        let (vm, other) = (VmId::new("a"), VmId::new("b"));
        let running: Vec<_> = (0..2).map(|_| block(&pool, Class::Start)).collect();
        let start = |vm| pool.power(vm, Class::Start, Call::change("start"), || Ok(()));
        let (cancelled, waiting) = (start(&vm), start(&other));
        assert!(pool.cancel_power(&vm));
        assert!(!pool.cancel_power(&vm));
        assert_eq!(cancelled.wait_blocking(), Err(VcError::cancelled()));
        drop(running);
        assert!(finishes(waiting));
    }

    #[test]
    fn a_panic_does_not_use_up_the_worker() {
        let pool = WorkerPool::new().unwrap();
        let broken = pool.run::<()>(Class::Normal, Call::read("a"), || panic!("on purpose"));
        let working = pool.run(Class::Normal, Call::read("b"), || Ok(42));
        assert!(broken.wait_blocking().is_err());
        assert_eq!(working.wait_blocking(), Ok(42));
    }

    #[test]
    fn queued_calls_finish_after_the_pool_is_dropped() {
        let pool = WorkerPool::new().unwrap();
        let calls: Vec<_> = (0..10)
            .map(|n| pool.run(Class::Normal, Call::read("c"), move || Ok(n)))
            .collect();
        drop(pool);
        let results: Vec<_> = calls.into_iter().map(Pending::wait_blocking).collect();
        assert_eq!(results, (0..10).map(Ok).collect::<Vec<_>>());
    }
}
