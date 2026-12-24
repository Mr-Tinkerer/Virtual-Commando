// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::thread;

use async_channel::{Receiver, Sender};
use tracing::Span;
use virtual_commando_core::VcError;

use crate::call::Call;

type Task = Box<dyn FnOnce() + Send>;

/// Threads for blocking libvirt calls. They end when the pool is dropped and
/// the calls in progress are done.
pub struct WorkerPool {
    tasks: Sender<Task>,
}

impl WorkerPool {
    pub fn new(threads: usize) -> std::io::Result<Self> {
        let (tasks, queue) = async_channel::unbounded::<Task>();
        for _ in 0..threads {
            let queue = queue.clone();
            thread::Builder::new()
                .name("vc-worker".into())
                .spawn(move || {
                    while let Ok(task) = queue.recv_blocking() {
                        task();
                    }
                })?;
        }
        Ok(Self { tasks })
    }

    /// Queues `work` right away, whether or not anyone waits for the result.
    /// In the log, it belongs to the current step.
    pub fn run<T: Send + 'static>(
        &self,
        call: Call,
        work: impl FnOnce() -> Result<T, VcError> + Send + 'static,
    ) -> Pending<T> {
        let (sender, result) = async_channel::bounded(1);
        let step = Span::current();
        let task = Box::new(move || {
            let result = step.in_scope(|| call.run(work));
            let _ = sender.try_send(result);
        });
        // Cannot fail, because the threads only end after the pool.
        let _ = self.tasks.try_send(task);
        Pending(result)
    }
}

/// The result of a call that is still running.
pub struct Pending<T>(Receiver<Result<T, VcError>>);

impl<T> Pending<T> {
    pub async fn wait(self) -> Result<T, VcError> {
        self.0.recv().await.unwrap_or_else(|_| Err(lost_result()))
    }

    /// Must not be called on the GTK thread.
    pub fn wait_blocking(self) -> Result<T, VcError> {
        self.0
            .recv_blocking()
            .unwrap_or_else(|_| Err(lost_result()))
    }
}

fn lost_result() -> VcError {
    VcError::internal("a worker thread ended early")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_does_not_use_up_the_worker() {
        let pool = WorkerPool::new(1).unwrap();
        let broken = pool.run::<()>(Call::read("a"), || panic!("on purpose"));
        let working = pool.run(Call::read("b"), || Ok(42));
        assert!(broken.wait_blocking().is_err());
        assert_eq!(working.wait_blocking(), Ok(42));
    }

    #[test]
    fn queued_calls_finish_after_the_pool_is_dropped() {
        let pool = WorkerPool::new(1).unwrap();
        let calls: Vec<_> = (0..10)
            .map(|n| pool.run(Call::read("c"), move || Ok(n)))
            .collect();
        drop(pool);
        let results: Vec<_> = calls.into_iter().map(Pending::wait_blocking).collect();
        assert_eq!(results, (0..10).map(Ok).collect::<Vec<_>>());
    }
}
