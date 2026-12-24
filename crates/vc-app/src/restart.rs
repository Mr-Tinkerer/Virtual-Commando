// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Shuts a VM down and starts it again, so that it gets its new settings. A
//! reboot of the guest is not enough, because QEMU keeps running (doc 03,
//! section 3.7).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use tracing::Instrument;
use virtual_commando_core::job::{self, JobContext, JobSpec, JobStep};
use virtual_commando_core::{ErrorKind, PowerAction, VcError};

use crate::library::{Status, VcVm};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;

/// How long the guest can take before the user is asked.
const PATIENCE: Duration = Duration::from_secs(120);
/// How often to look at the VM, whose state comes from events.
const TICK: Duration = Duration::from_millis(200);
/// A new name is stored while the VM is off, which takes a moment.
const RENAME_TIME: Duration = Duration::from_secs(15);

pub fn restart(view: &VcMainView, vm: &VcVm) {
    restart_with(view, vm, PATIENCE);
}

/// Separate from `restart`, so that the tests don't have to wait.
pub fn restart_with(view: &VcMainView, vm: &VcVm, patience: Duration) {
    let name = vm.display_name();
    let (handle, mut context) = job::channel(JobSpec {
        title: gettext("Restarting “{vm}”").replace("{vm}", &name),
        done: gettext("“{vm}” runs with its new settings").replace("{vm}", &name),
        can_cancel: true,
    });
    let step = |title: String| JobStep {
        title,
        detail: String::new(),
    };
    context.plan(vec![
        step(gettext("Shut down")),
        step(gettext("Start again")),
    ]);
    view.library()
        .jobs()
        .add(handle, Some((vm, gettext("Restarting…"))));
    let (view, vm) = (view.downgrade(), vm.clone());
    steps::spawn(async move {
        let result = run(&view, &vm, &mut context, patience).await;
        context.finish(result);
    });
}

async fn power(vm: &VcVm, action: PowerAction) -> Result<(), VcError> {
    let provider = vm.connection().and_then(|connection| connection.provider());
    let provider = provider.ok_or_else(VcError::connection_lost)?;
    provider.power(&vm.id(), action).await
}

fn is_off(vm: &VcVm) -> bool {
    matches!(vm.status(), Status::Off | Status::Crashed)
}

async fn run(
    view: &glib::WeakRef<VcMainView>,
    vm: &VcVm,
    job: &mut JobContext,
    patience: Duration,
) -> Result<(), VcError> {
    job.step(0);
    power(vm, PowerAction::ShutDown)
        .instrument(job.span().clone())
        .await?;
    let mut asked_at = Instant::now();
    let answer: Rc<RefCell<Option<bool>>> = Rc::default();
    let mut question: Option<adw::AlertDialog> = None;
    let result = loop {
        if is_off(vm) {
            break Ok(());
        }
        if let Err(cancelled) = job.cancel_token().check() {
            break Err(cancelled);
        }
        if let Some(force) = answer.take() {
            question = None;
            let action = if force {
                PowerAction::ForceOff
            } else {
                // Some guests miss the first request, for example while they
                // are still starting.
                PowerAction::ShutDown
            };
            asked_at = Instant::now();
            match power(vm, action).instrument(job.span().clone()).await {
                // It went off by itself meanwhile.
                Err(error) if error.kind() == ErrorKind::InvalidState => {}
                Err(error) => break Err(error),
                Ok(()) => {}
            }
        } else if question.is_none() && asked_at.elapsed() >= patience {
            question = view.upgrade().map(|view| ask(&view, vm, &answer));
        }
        glib::timeout_future(TICK).await;
    };
    if let Some(question) = question {
        question.force_close();
    }
    result?;
    let off_since = Instant::now();
    while vm.with(|vm| vm.pending_rename.is_some()) && off_since.elapsed() < RENAME_TIME {
        glib::timeout_future(TICK).await;
    }
    job.step(1);
    power(vm, PowerAction::Start)
        .instrument(job.span().clone())
        .await
}

/// `answer` becomes true for Force Off, and false for more time.
fn ask(view: &VcMainView, vm: &VcVm, answer: &Rc<RefCell<Option<bool>>>) -> adw::AlertDialog {
    let heading = gettext("“{vm}” Does Not Shut Down").replace("{vm}", &vm.display_name());
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(gettext(
            "The guest has not reacted yet. It may be busy, or not listen at all. Force Off is like pulling the power plug: anything that is not saved inside the VM is lost.",
        ))
        .close_response("wait")
        .default_response("wait")
        .build();
    dialog.add_response("wait", &gettext("_Keep Waiting"));
    dialog.add_response("force", &gettext("_Force Off"));
    dialog.set_response_appearance("force", adw::ResponseAppearance::Destructive);
    let (answer, vm) = (Rc::clone(answer), vm.clone());
    dialog.connect_response(None, move |_, response| {
        // Closing it afterwards is not another answer.
        let mut answer = answer.borrow_mut();
        if answer.is_none() {
            let question = N_("Question: force off, or keep waiting?");
            Step::new("vm.restart", question)
                .vm(&vm)
                .answer(response)
                .start();
            *answer = Some(response == "force");
        }
    });
    dialog.present(Some(view));
    dialog
}
