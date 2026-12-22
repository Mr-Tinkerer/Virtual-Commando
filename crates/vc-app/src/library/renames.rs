// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finishes the renames that wait until their VM is off (doc 03, section 3.4).

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::{Rc, Weak};

use gettextrs::gettext;
use virtual_commando_core::VmId;

use super::{ConnectionState, JobStore, Status, VcConnection, items, watch};

/// Runs a job for each VM of `connection` that turns off while a name waits
/// for it, or that is off already when the app connects.
pub fn finish(connection: &VcConnection, jobs: &Rc<JobStore>) {
    let jobs = Rc::downgrade(jobs);
    // Those that were tried since the VM was last on, to not try forever.
    let tried: Rc<RefCell<HashSet<(VmId, String)>>> = Rc::default();
    for signal in ["changed", "vms-changed"] {
        let (jobs, tried) = (Weak::clone(&jobs), Rc::clone(&tried));
        watch(connection, signal, connection, move |connection| {
            if let Some(jobs) = jobs.upgrade() {
                finish_now(connection, &jobs, &mut tried.borrow_mut());
            }
        });
    }
}

fn finish_now(connection: &VcConnection, jobs: &JobStore, tried: &mut HashSet<(VmId, String)>) {
    let capabilities = connection.capabilities();
    if connection.state() != ConnectionState::Connected || !capabilities.rename {
        return;
    }
    let Some(provider) = connection.provider() else {
        return;
    };
    let mut waiting = HashSet::new();
    for vm in items::<super::VcVm>(connection.vms()) {
        let summary = vm.with(Clone::clone);
        let Some(name) = &summary.pending_rename else {
            continue;
        };
        // A saved VM cannot be renamed either.
        if !matches!(vm.status(), Status::Off | Status::Crashed) {
            continue;
        }
        let key = (summary.id.clone(), name.clone());
        if !tried.contains(&key) {
            let job = provider.finish_rename(&summary);
            jobs.add(job, Some((&vm, gettext("Renaming…"))));
        }
        waiting.insert(key);
    }
    *tried = waiting;
}
