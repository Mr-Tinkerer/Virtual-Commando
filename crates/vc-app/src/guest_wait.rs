// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Waits for a guest that was asked to shut down or to restart. A guest can
//! take its time or not listen at all, so after a while the user is asked
//! whether to force it (doc 03, section 3.2). Nothing is ever forced without
//! that answer.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::job::CancelToken;
use virtual_commando_core::{ErrorKind, PowerAction, VcError, VmState};

use crate::console::backend;
use crate::detached::Place;
use crate::library::{ConnectionState, VcVm};
use crate::logging::steps::{N_, Step};
use crate::main_view::VcMainView;

/// How long the guest can take before the user is asked. The question goes away
/// by itself when the guest makes it after all.
pub const PATIENCE: Duration = Duration::from_secs(30);
/// How often to look at the VM, whose state comes from events.
pub const TICK: Duration = Duration::from_millis(200);

/// What a guest was asked for, and what the VM was like before.
pub struct GuestWait {
    vm: VcVm,
    action: PowerAction,
    request: u32,
    run: Option<String>,
    reboots: u32,
}

#[derive(Clone, Copy)]
enum Answer {
    KeepWaiting,
    StopWaiting,
    Force,
}

impl GuestWait {
    /// Has to exist before the guest is asked, which can be quick. `action` is
    /// `ShutDown` or `Reboot`. Ends what waited for an older request.
    pub fn new(vm: &VcVm, action: PowerAction) -> Self {
        Self {
            vm: vm.clone(),
            action,
            request: vm.next_request(),
            run: vm.with(|vm| vm.run.clone()),
            reboots: vm.reboots(),
        }
    }

    fn is_done(&self) -> bool {
        let vm = &self.vm;
        let (state, run) = vm.with(|vm| (vm.state, vm.run.clone()));
        let is_off = matches!(state, VmState::Off | VmState::Crashed);
        let has_restarted = self.action == PowerAction::Reboot && vm.reboots() != self.reboots;
        // After a quick start by somebody else, it never looked off. That is
        // another run, which nobody wants to force off.
        is_off || run != self.run || has_restarted || !exists(vm)
    }

    /// Returns when the guest has done it. Fails as cancelled if the user does
    /// not want that any more. `step` is the name of the step for the log.
    pub async fn finish(
        self,
        place: &Place,
        step: &'static str,
        cancel: &CancelToken,
        patience: Duration,
    ) -> Result<(), VcError> {
        let mut asked_at = Instant::now();
        let mut question: Option<Question> = None;
        loop {
            if self.is_done() {
                return Ok(());
            }
            cancel.check()?;
            if self.vm.request() != self.request {
                return Err(VcError::cancelled());
            }
            let connection = self.vm.connection();
            if connection.is_none_or(|host| host.state() != ConnectionState::Connected) {
                if self.action == PowerAction::Reboot {
                    // It can restart unseen now.
                    return Err(VcError::cancelled());
                }
                // It may be another run after that, which the question is not about.
                question = None;
                asked_at = Instant::now();
            }
            if question.as_ref().is_some_and(Question::is_gone) {
                // Asks again elsewhere, at once.
                question = None;
            }
            if let Some(answer) = question.as_ref().and_then(|question| question.answer.get()) {
                question = None;
                let action = match answer {
                    Answer::StopWaiting => return Err(VcError::cancelled()),
                    Answer::Force => forced(self.action),
                    // Some guests miss the first request, for example while
                    // they are still starting.
                    Answer::KeepWaiting => self.action,
                };
                match power(&self.vm, action).await {
                    // The host resets it at once.
                    Ok(()) if action == PowerAction::ForceReset => return Ok(()),
                    Ok(()) => {}
                    // It went off by itself meanwhile.
                    Err(error) if error.kind() == ErrorKind::InvalidState => {}
                    Err(error) => return Err(error),
                }
                asked_at = Instant::now();
            } else if question.is_none() && asked_at.elapsed() >= patience {
                let view = place.view(&self.vm).filter(|view| !has_question(view));
                question = view.map(|view| Question::ask(&view, &self.vm, self.action, step));
            }
            glib::timeout_future(TICK).await;
        }
    }
}

/// Whether it is still there. A temporary VM goes when it turns off.
pub fn exists(vm: &VcVm) -> bool {
    vm.connection()
        .is_some_and(|connection| connection.vm(&vm.id()).is_some())
}

/// Asks the host, without showing anything.
pub async fn power(vm: &VcVm, action: PowerAction) -> Result<(), VcError> {
    let provider = vm.connection().and_then(|connection| connection.provider());
    let provider = provider.ok_or_else(VcError::connection_lost)?;
    if let Some(preparing) = backend::prepare(vm, &*provider, action) {
        preparing.await;
    }
    provider.power(&vm.id(), action).await
}

fn forced(action: PowerAction) -> PowerAction {
    match action {
        PowerAction::Reboot => PowerAction::ForceReset,
        _ => PowerAction::ForceOff,
    }
}

/// Another question would cover it, such as the one of Force Off in the menu.
fn has_question(view: &VcMainView) -> bool {
    let window = view.root().and_downcast::<adw::ApplicationWindow>();
    let dialog = window.and_then(|window| window.visible_dialog());
    dialog.is_some_and(|dialog| dialog.is::<adw::AlertDialog>())
}

/// Closes when it is dropped.
struct Question {
    dialog: adw::AlertDialog,
    answer: Rc<Cell<Option<Answer>>>,
    is_over: Rc<Cell<bool>>,
}

impl Question {
    /// Its window has closed without an answer.
    fn is_gone(&self) -> bool {
        self.answer.get().is_none() && self.dialog.root().is_none()
    }

    fn ask(view: &VcMainView, vm: &VcVm, action: PowerAction, step: &'static str) -> Self {
        let (heading, body, button, title) = if action == PowerAction::Reboot {
            (
                gettext("“{vm}” Does Not Restart"),
                gettext(
                    "The guest has not reacted yet. It may be busy, or not listen at all. Force Reset is like pressing the reset button: anything that is not saved inside the VM is lost.",
                ),
                gettext("_Force Reset"),
                N_("Question: force reset, or keep waiting?"),
            )
        } else {
            (
                gettext("“{vm}” Does Not Shut Down"),
                gettext(
                    "The guest has not reacted yet. It may be busy, or not listen at all. Force Off is like pulling the power plug: anything that is not saved inside the VM is lost.",
                ),
                gettext("_Force Off"),
                N_("Question: force off, or keep waiting?"),
            )
        };
        tracing::info!(?action, "the guest has not reacted, so the user is asked");
        let dialog = adw::AlertDialog::builder()
            .heading(heading.replace("{vm}", &vm.display_name()))
            .body(body)
            .close_response("wait")
            .default_response("wait")
            .build();
        dialog.add_response("stop", &gettext("_Stop Waiting"));
        dialog.add_response("wait", &gettext("_Keep Waiting"));
        dialog.add_response("force", &button);
        dialog.set_response_appearance("force", adw::ResponseAppearance::Destructive);
        let question = Self {
            dialog,
            answer: Rc::default(),
            is_over: Rc::default(),
        };
        let (answer, is_over) = (Rc::clone(&question.answer), Rc::clone(&question.is_over));
        let vm = vm.clone();
        question.dialog.connect_response(None, move |_, response| {
            // Closing it afterwards is not an answer.
            if is_over.get() || answer.get().is_some() {
                return;
            }
            Step::new(step, title).vm(&vm).answer(response).start();
            answer.set(Some(match response {
                "force" => Answer::Force,
                "stop" => Answer::StopWaiting,
                _ => Answer::KeepWaiting,
            }));
        });
        question.dialog.present(Some(view));
        question
    }
}

impl Drop for Question {
    fn drop(&mut self) {
        self.is_over.set(true);
        self.dialog.force_close();
    }
}
