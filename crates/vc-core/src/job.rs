// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Long operations, such as cloning a VM. Whoever does the work has a
//! `JobContext` and reports to whoever holds the `JobHandle`. Most run on
//! their own thread with `spawn`. Others can use `channel` directly.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;

use async_channel::{Receiver, Sender};

use crate::VcError;

/// Unique while the app runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct JobId(u64);

/// What the user reads about a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSpec {
    /// While it runs, such as "Renaming web".
    pub title: String,
    /// When it worked, such as "web is now called shop".
    pub done: String,
    /// Whether stopping it halfway is possible.
    pub can_cancel: bool,
}

/// One line in the list of what a job does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobStep {
    pub title: String,
    /// Small text below the title. It can be empty.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobUpdate {
    /// Every step it is going to take. Jobs with a single step never send it.
    Plan(Vec<JobStep>),
    /// It is working on this step of the plan. The ones before it are done.
    Step(usize),
    /// A short note on what it is doing now, such as "2 min left".
    Status(String),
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
    spec: Arc<JobSpec>,
    cancel: CancelToken,
    updates: Receiver<JobUpdate>,
}

impl JobHandle {
    pub fn id(&self) -> JobId {
        self.id
    }

    pub fn spec(&self) -> &JobSpec {
        &self.spec
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// All receivers share one stream, so only one may read it.
    pub fn updates(&self) -> Receiver<JobUpdate> {
        self.updates.clone()
    }
}

/// The job's end. Dropping it without calling `finish` ends the job with an
/// error.
#[derive(Debug)]
pub struct JobContext {
    cancel: CancelToken,
    updates: Sender<JobUpdate>,
    last_permille: Option<u32>,
    is_finished: bool,
}

impl JobContext {
    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    fn send(&self, update: JobUpdate) {
        // Fails when nobody listens any more, which is fine.
        let _ = self.updates.try_send(update);
    }

    pub fn plan(&self, steps: Vec<JobStep>) {
        self.send(JobUpdate::Plan(steps));
    }

    pub fn step(&self, index: usize) {
        self.send(JobUpdate::Step(index));
    }

    pub fn status(&self, text: impl Into<String>) {
        self.send(JobUpdate::Status(text.into()));
    }

    /// Can be called as often as needed. Only visible changes are passed on.
    pub fn progress(&mut self, fraction: f64) {
        let fraction = fraction.clamp(0.0, 1.0);
        let permille = (fraction * 1000.0) as u32;
        if self.last_permille.replace(permille) != Some(permille) {
            self.send(JobUpdate::Progress(fraction));
        }
    }

    pub fn finish(mut self, result: Result<(), VcError>) {
        self.is_finished = true;
        self.send(JobUpdate::Finished(result));
    }
}

impl Drop for JobContext {
    fn drop(&mut self) {
        if !self.is_finished {
            let error = VcError::internal("a job ended without a result");
            self.send(JobUpdate::Finished(Err(error)));
        }
    }
}

/// Both ends of a job that does not need its own thread, such as one that
/// mostly waits for the VM.
pub fn channel(spec: JobSpec) -> (JobHandle, JobContext) {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let (sender, updates) = async_channel::unbounded();
    let handle = JobHandle {
        id: JobId(NEXT_ID.fetch_add(1, Ordering::Relaxed)),
        spec: Arc::new(spec),
        cancel: CancelToken::default(),
        updates,
    };
    let context = JobContext {
        cancel: handle.cancel.clone(),
        updates: sender,
        last_permille: None,
        is_finished: false,
    };
    (handle, context)
}

/// Starts `work` on a new thread.
pub fn spawn<F>(spec: JobSpec, work: F) -> JobHandle
where
    F: FnOnce(&mut JobContext) -> Result<(), VcError> + Send + 'static,
{
    let (handle, mut context) = channel(spec);
    let run = move || {
        let result = catch_unwind(AssertUnwindSafe(|| work(&mut context)))
            .unwrap_or_else(|_| Err(VcError::internal("a job panicked")));
        context.finish(result);
    };
    // Without a thread, dropping the context ends the job with an error.
    let _ = thread::Builder::new().name("vc-job".into()).spawn(run);
    handle
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    fn spec(title: &str) -> JobSpec {
        JobSpec {
            title: title.into(),
            done: String::new(),
            can_cancel: true,
        }
    }

    fn all_updates(job: &JobHandle) -> Vec<JobUpdate> {
        let updates = job.updates();
        std::iter::from_fn(|| updates.recv_blocking().ok()).collect()
    }

    #[test]
    fn progress_steps_and_result_arrive_in_order() {
        let plan = vec![JobStep::default(), JobStep::default()];
        let steps = plan.clone();
        let job = spawn(spec("Clone"), |job| {
            job.plan(steps);
            job.step(1);
            job.status("Copying the disk");
            job.progress(0.5);
            job.progress(0.500_01);
            job.progress(7.0);
            Ok(())
        });
        assert_eq!(job.spec().title, "Clone");
        assert_eq!(
            all_updates(&job),
            [
                JobUpdate::Plan(plan),
                JobUpdate::Step(1),
                JobUpdate::Status("Copying the disk".into()),
                JobUpdate::Progress(0.5),
                JobUpdate::Progress(1.0),
                JobUpdate::Finished(Ok(())),
            ]
        );
    }

    #[test]
    fn a_cancelled_job_ends_as_cancelled() {
        let job = spawn(spec("Endless"), |job| {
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

    fn assert_failed(job: &JobHandle) {
        let updates = all_updates(job);
        let [JobUpdate::Finished(Err(error))] = updates.as_slice() else {
            panic!("unexpected updates: {updates:?}");
        };
        assert_eq!(error.kind(), ErrorKind::Failed);
    }

    #[test]
    fn a_panic_still_finishes_the_job() {
        assert_failed(&spawn(spec("Broken"), |_| panic!("on purpose")));
    }

    #[test]
    fn a_lost_job_still_finishes() {
        let (job, context) = channel(spec("Lost"));
        drop(context);
        assert_failed(&job);
    }

    #[test]
    fn ids_are_unique() {
        assert_ne!(channel(spec("a")).0.id(), channel(spec("b")).0.id());
    }
}
