// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Long operations, such as cloning a VM. Each one runs on its own thread and
//! reports to whoever holds its `JobHandle`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;

use async_channel::{Receiver, Sender};

use crate::VcError;

/// Unique while the app runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct JobId(u64);

#[derive(Clone, Debug, PartialEq)]
pub enum JobUpdate {
    /// What it is doing now.
    Step(String),
    /// Between 0 and 1. Jobs that cannot tell never send it.
    Progress(f64),
    /// Always the last message.
    Finished(Result<(), VcError>),
}

/// Asks a job to stop. Clones belong to the same job.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Lets a job stop at a safe point with `cancel.check()?`.
    pub fn check(&self) -> Result<(), VcError> {
        if self.is_cancelled() {
            return Err(VcError::cancelled());
        }
        Ok(())
    }
}

/// The app's end of a job. Dropping it leaves the job running.
#[derive(Clone, Debug)]
pub struct JobHandle {
    id: JobId,
    title: String,
    cancel: CancelToken,
    updates: Receiver<JobUpdate>,
}

impl JobHandle {
    pub fn id(&self) -> JobId {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// All receivers share one stream, so only one may read it.
    pub fn updates(&self) -> Receiver<JobUpdate> {
        self.updates.clone()
    }
}

/// The job's end.
pub struct JobContext {
    cancel: CancelToken,
    updates: Sender<JobUpdate>,
    last_permille: Option<u32>,
}

impl JobContext {
    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    pub fn step(&self, text: impl Into<String>) {
        let _ = self.updates.try_send(JobUpdate::Step(text.into()));
    }

    /// Can be called as often as needed. Only visible changes are passed on.
    pub fn progress(&mut self, fraction: f64) {
        let fraction = fraction.clamp(0.0, 1.0);
        let permille = (fraction * 1000.0) as u32;
        if self.last_permille.replace(permille) != Some(permille) {
            let _ = self.updates.try_send(JobUpdate::Progress(fraction));
        }
    }
}

/// Starts `work` on a new thread.
pub fn spawn<F>(title: impl Into<String>, work: F) -> JobHandle
where
    F: FnOnce(&mut JobContext) -> Result<(), VcError> + Send + 'static,
{
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let (sender, updates) = async_channel::unbounded();
    let handle = JobHandle {
        id: JobId(NEXT_ID.fetch_add(1, Ordering::Relaxed)),
        title: title.into(),
        cancel: CancelToken::default(),
        updates,
    };
    let mut context = JobContext {
        cancel: handle.cancel.clone(),
        updates: sender.clone(),
        last_permille: None,
    };
    let run = move || {
        let result = catch_unwind(AssertUnwindSafe(|| work(&mut context)))
            .unwrap_or_else(|_| Err(VcError::internal("a job panicked")));
        let _ = context.updates.try_send(JobUpdate::Finished(result));
    };
    if let Err(error) = thread::Builder::new().name("vc-job".into()).spawn(run) {
        let error = VcError::internal(format!("could not start a thread: {error}"));
        let _ = sender.try_send(JobUpdate::Finished(Err(error)));
    }
    handle
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    fn all_updates(job: &JobHandle) -> Vec<JobUpdate> {
        let updates = job.updates();
        std::iter::from_fn(|| updates.recv_blocking().ok()).collect()
    }

    #[test]
    fn progress_steps_and_result_arrive_in_order() {
        let job = spawn("Clone", |job| {
            job.step("Copying the disk");
            job.progress(0.5);
            job.progress(0.500_01);
            job.progress(7.0);
            Ok(())
        });
        assert_eq!(job.title(), "Clone");
        assert_eq!(
            all_updates(&job),
            [
                JobUpdate::Step("Copying the disk".into()),
                JobUpdate::Progress(0.5),
                JobUpdate::Progress(1.0),
                JobUpdate::Finished(Ok(())),
            ]
        );
    }

    #[test]
    fn a_cancelled_job_ends_as_cancelled() {
        let job = spawn("Endless", |job| {
            loop {
                job.cancel_token().check()?;
                thread::yield_now();
            }
        });
        job.cancel();
        assert_eq!(
            all_updates(&job),
            [JobUpdate::Finished(Err(VcError::cancelled()))]
        );
    }

    #[test]
    fn a_panic_still_finishes_the_job() {
        let job = spawn("Broken", |_| panic!("on purpose"));
        let updates = all_updates(&job);
        let [JobUpdate::Finished(Err(error))] = updates.as_slice() else {
            panic!("unexpected updates: {updates:?}");
        };
        assert_eq!(error.kind(), ErrorKind::Failed);
    }

    #[test]
    fn ids_are_unique() {
        assert_ne!(spawn("a", |_| Ok(())).id(), spawn("b", |_| Ok(())).id());
    }
}
