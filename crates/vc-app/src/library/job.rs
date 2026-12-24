// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The jobs that run right now, for the Jobs card (doc 04, section 4.6).

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use gettextrs::gettext;
use gtk::subclass::prelude::*;
use gtk::{gio, glib, prelude::*};
use virtual_commando_core::VcError;
use virtual_commando_core::job::{JobHandle, JobStep, JobUpdate};

use super::VcVm;
use crate::logging::steps::{self, N_, Step};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcJob {
        pub(super) handle: OnceCell<JobHandle>,
        pub(super) progress: RefCell<Progress>,
    }

    #[derive(Default)]
    pub struct Progress {
        pub plan: Vec<JobStep>,
        pub step: usize,
        pub status: String,
        pub fraction: Option<f64>,
        pub is_cancelling: bool,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcJob {
        const NAME: &'static str = "VcJob";
        type Type = super::VcJob;
    }

    impl ObjectImpl for VcJob {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("changed").build()])
        }
    }
}

glib::wrapper! {
    /// A running job. Emits `changed`.
    pub struct VcJob(ObjectSubclass<imp::VcJob>);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Done,
    Running,
    Waiting,
}

impl VcJob {
    fn handle(&self) -> &JobHandle {
        self.imp().handle.get().expect("set by JobStore::add()")
    }

    pub fn title(&self) -> &str {
        &self.handle().spec().title
    }

    /// What to tell when it worked.
    pub fn done_text(&self) -> &str {
        &self.handle().spec().done
    }

    /// Between 0 and 1, or `None` when it cannot tell.
    pub fn fraction(&self) -> Option<f64> {
        let progress = self.imp().progress.borrow();
        let count = progress.plan.len();
        let from_steps = (count > 1).then(|| progress.step as f64 / count as f64);
        progress.fraction.or(from_steps)
    }

    /// What it is doing now. Can be empty.
    pub fn status(&self) -> String {
        let progress = self.imp().progress.borrow();
        let count = progress.plan.len();
        if progress.is_cancelling {
            gettext("Cancelling…")
        } else if !progress.status.is_empty() || count < 2 {
            progress.status.clone()
        } else {
            gettext("Step {n} of {total}")
                .replace("{n}", &(progress.step + 1).to_string())
                .replace("{total}", &count.to_string())
        }
    }

    pub fn steps(&self) -> Vec<(JobStep, StepState)> {
        let progress = self.imp().progress.borrow();
        let state = |index: usize| match index.cmp(&progress.step) {
            std::cmp::Ordering::Less => StepState::Done,
            std::cmp::Ordering::Equal => StepState::Running,
            std::cmp::Ordering::Greater => StepState::Waiting,
        };
        let steps = progress.plan.iter().cloned().enumerate();
        steps.map(|(index, step)| (step, state(index))).collect()
    }

    /// Whether the user can stop it, and has not done so yet.
    pub fn can_cancel(&self) -> bool {
        self.handle().spec().can_cancel && !self.imp().progress.borrow().is_cancelling
    }

    /// Asks it to stop. That can take a moment.
    pub fn cancel(&self) {
        if self.can_cancel() {
            Step::new("job.cancel", N_("Cancel a job"))
                .target(self.title())
                .start();
            self.handle().cancel();
            self.change(|progress| progress.is_cancelling = true);
        }
    }

    fn change(&self, change: impl FnOnce(&mut imp::Progress)) {
        change(&mut self.imp().progress.borrow_mut());
        self.emit_by_name::<()>("changed", &[]);
    }
}

type OnFinished = Rc<dyn Fn(&VcJob, &Result<(), VcError>)>;

/// Every job of the app. Jobs leave the list when they end.
pub struct JobStore {
    jobs: gio::ListStore,
    on_finished: Rc<RefCell<Vec<OnFinished>>>,
}

impl Default for JobStore {
    fn default() -> Self {
        Self {
            jobs: gio::ListStore::new::<VcJob>(),
            on_finished: Rc::default(),
        }
    }
}

impl JobStore {
    /// A list of `VcJob`, oldest first.
    pub fn jobs(&self) -> &gio::ListStore {
        &self.jobs
    }

    /// `react` runs after a job has left the list.
    pub fn connect_finished(&self, react: impl Fn(&VcJob, &Result<(), VcError>) + 'static) {
        self.on_finished.borrow_mut().push(Rc::new(react));
    }

    /// Shows a job until it ends. If it works on a VM, nothing else can be
    /// done with that meanwhile, and it shows a text such as "Renaming…".
    pub fn add(&self, handle: JobHandle, vm: Option<(&VcVm, String)>) -> VcJob {
        let updates = handle.updates();
        let job: VcJob = glib::Object::new();
        let _ = job.imp().handle.set(handle);
        self.jobs.append(&job);
        let busy = vm.map(|(vm, text)| vm.mark_busy(text));

        let (jobs, on_finished) = (self.jobs.clone(), Rc::clone(&self.on_finished));
        let this = job.clone();
        steps::spawn(async move {
            let mut result = Err(VcError::internal("a job ended without a result"));
            while let Ok(update) = updates.recv().await {
                match update {
                    JobUpdate::Plan(plan) => this.change(|progress| progress.plan = plan),
                    JobUpdate::Step(step) => this.change(|progress| {
                        progress.step = step;
                        // It was about the step before.
                        progress.status.clear();
                    }),
                    JobUpdate::Status(status) => this.change(|progress| progress.status = status),
                    JobUpdate::Progress(fraction) => {
                        this.change(|progress| progress.fraction = Some(fraction));
                    }
                    JobUpdate::Finished(end) => {
                        result = end;
                        break;
                    }
                }
            }
            if let Some(position) = jobs.find(&this) {
                jobs.remove(position);
            }
            drop(busy);
            // A reaction can add another one.
            let reactions = on_finished.borrow().clone();
            for react in reactions {
                react(&this, &result);
            }
        });
        job
    }
}
