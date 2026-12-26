// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Steps are what the user does. Everything that follows from one carries its
//! number in the log (planning/07-logging.md, section 3).
//!
//! - `Step::new(…).run(…)` where a click, a shortcut or an answer arrives.
//! - `spawn` instead of `glib::spawn_future_local`, so that the number is not
//!   lost where the code waits.
//! - `part` for each action if one click performs several at once.

use std::sync::atomic::{AtomicU64, Ordering};

use adw::prelude::*;
use gtk::glib;
use tracing::{Instrument, Span};

pub use super::layer::current_step;
use crate::library::VcVm;

/// Marks a text for translation. The log has the English one, and the Logs page
/// translates it when it shows it.
#[allow(non_snake_case)]
pub const fn N_(text: &'static str) -> &'static str {
    text
}

#[must_use = "it is only logged by `start` or `run`"]
#[derive(Clone, Debug, Default)]
pub struct Step {
    action: &'static str,
    title: &'static str,
    vm: Option<(String, String)>,
    answer: Option<String>,
    target: Option<String>,
    key: Option<String>,
    old: Option<String>,
    new: Option<String>,
    count: Option<usize>,
}

impl Step {
    /// `action` is a fixed name such as "vm.start". Mark `title` with `N_`.
    pub fn new(action: &'static str, title: &'static str) -> Self {
        Self {
            action,
            title,
            ..Self::default()
        }
    }

    pub fn vm(mut self, vm: &VcVm) -> Self {
        self.vm = Some(vm.with(|vm| (vm.name.clone(), vm.id.to_string())));
        self
    }

    pub fn name(&self) -> &'static str {
        self.action
    }

    /// Which button of a dialog it was.
    pub fn answer(mut self, answer: &str) -> Self {
        self.answer = Some(answer.into());
        self
    }

    /// What it is about if that is not a VM.
    pub fn target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    pub fn change(mut self, key: &str, old: String, new: String) -> Self {
        (self.key, self.old, self.new) = (Some(key.into()), Some(old), Some(new));
        self
    }

    /// How many side steps it has.
    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    /// Logs it. What belongs to it has to run in the span.
    pub fn start(self) -> Span {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // At this level, so that no filter leaves the number out.
        let span = tracing::error_span!(
            target: "virtual_commando::step", parent: None, "step", n, action = self.action
        );
        let (vm, id) = self.vm.unzip();
        tracing::info!(
            target: "virtual_commando::step",
            parent: &span,
            action = self.action,
            vm,
            id,
            answer = self.answer,
            target = self.target,
            key = self.key,
            old = self.old,
            new = self.new,
            count = self.count,
            "{}",
            self.title
        );
        span
    }

    pub fn run<T>(self, react: impl FnOnce() -> T) -> T {
        self.start().in_scope(react)
    }
}

/// Runs a future on the GTK thread, as part of the current step if there is one.
pub fn spawn<T: 'static>(future: impl Future<Output = T> + 'static) -> glib::JoinHandle<T> {
    glib::spawn_future_local(future.instrument(Span::current()))
}

/// One of the actions that the current step performs at once.
pub fn part(title: &str) -> Span {
    tracing::error_span!(target: "virtual_commando::step", "part", title)
}

/// Each answer to `dialog` is a step, and `react` runs in it with the name of
/// the answer.
pub fn on_answer(dialog: &adw::AlertDialog, step: Step, react: impl Fn(&str) + 'static) {
    dialog.connect_response(None, move |_, answer| {
        step.clone().answer(answer).run(|| react(answer));
    });
}
