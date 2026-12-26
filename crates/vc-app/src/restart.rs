// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Shuts a VM down and starts it again, so that it gets its new settings. A
//! reboot of the guest is not enough, because QEMU keeps running (doc 03,
//! section 3.7).

use std::time::{Duration, Instant};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use tracing::Instrument;
use virtual_commando_core::job::{self, JobContext, JobSpec, JobStep};
use virtual_commando_core::{ErrorKind, PowerAction, VcError};

use crate::guest_wait::{GuestWait, PATIENCE, TICK, exists, power};
use crate::library::{BusyGuard, Status, VcVm, Work};
use crate::logging::steps;
use crate::main_view::VcMainView;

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
    // It keeps the VM busy itself, because it can still be forced off.
    view.library().jobs().add(handle, None);
    let busy = vm.mark_busy_with(Work::Restarting, gettext("Restarting…"));
    let (view, vm) = (view.downgrade(), vm.clone());
    steps::spawn(async move {
        let result = run(&view, &vm, &mut context, busy, patience).await;
        context.finish(result);
    });
}

async fn run(
    view: &glib::WeakRef<VcMainView>,
    vm: &VcVm,
    job: &mut JobContext,
    mut busy: BusyGuard,
    patience: Duration,
) -> Result<(), VcError> {
    // It would be gone, with all of its settings.
    if vm.with(|vm| !vm.persistent) {
        return Err(VcError::new(
            ErrorKind::Unsupported,
            gettext(
                "This virtual machine is temporary. It is gone once it shuts down, so it cannot start again.",
            ),
        ));
    }
    job.step(0);
    let wait = GuestWait::new(vm, PowerAction::ShutDown);
    let forced_off = vm.forced_off();
    let span = job.span().clone();
    let result = power(vm, PowerAction::ShutDown).instrument(span.clone());
    if let Err(error) = result.await {
        // The user turned it off instead, so the guest could not answer.
        if vm.forced_off() == forced_off {
            return Err(error);
        }
    }
    wait.finish(view, "vm.restart", job.cancel_token(), patience)
        .instrument(span)
        .await?;
    if !exists(vm) {
        return Err(VcError::vm_not_found());
    }
    match vm.status() {
        // Somebody saved it instead, and its state has the old settings.
        Status::Suspended => return Err(VcError::cancelled()),
        Status::Off | Status::Crashed => {}
        // Somebody else has started it again already.
        _ => return Ok(()),
    }
    let off_since = Instant::now();
    while vm.with(|vm| vm.pending_rename.is_some()) && off_since.elapsed() < RENAME_TIME {
        glib::timeout_future(TICK).await;
    }
    job.step(1);
    let starting = vm.mark_busy_with(Work::Changing, gettext("Restarting…"));
    drop(std::mem::replace(&mut busy, starting));
    power(vm, PowerAction::Start)
        .instrument(job.span().clone())
        .await
}
