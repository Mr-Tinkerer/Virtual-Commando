// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Measures the running VMs of a connection, as long as something on the
//! screen shows it (doc 04, section 4.1).

use std::time::{Duration, Instant};

use gtk::subclass::prelude::*;
use gtk::{glib, prelude::*};
use virtual_commando_core::StatsRequest;

use super::{ConnectionState, VcConnection, VcVm, items};
use crate::settings;

/// The first speed needs two measurements, and should not take longer than this.
const SECOND: Duration = Duration::from_secs(1);

/// Keeps the measurements going until it is dropped.
#[must_use]
pub struct StatsGuard(glib::WeakRef<VcConnection>);

impl Drop for StatsGuard {
    fn drop(&mut self) {
        if let Some(connection) = self.0.upgrade() {
            connection.change_stats_users(-1);
        }
    }
}

impl VcConnection {
    /// Measures its VMs again and again. The results come with their
    /// `stats-changed`.
    pub fn watch_stats(&self) -> StatsGuard {
        self.change_stats_users(1);
        StatsGuard(self.downgrade())
    }

    fn change_stats_users(&self, change: i32) {
        let imp = self.imp();
        let users = imp.stats_users.get() + change;
        imp.stats_users.set(users);
        if users == 0 {
            if let Some(sampler) = imp.sampler.take() {
                sampler.abort();
            }
            tracing::debug!(uri = self.uri(), "stopped measuring the VMs");
        } else if users == 1 && change > 0 {
            for vm in items::<VcVm>(self.vms()) {
                vm.pause_stats();
            }
            tracing::debug!(uri = self.uri(), "measuring the VMs");
            let connection = self.downgrade();
            let sampler = glib::spawn_future_local(sample(connection));
            imp.sampler.replace(Some(sampler));
        }
    }

    async fn read_stats(&self) {
        let connection = self.provider();
        let connection = connection.filter(|_| self.state() == ConnectionState::Connected);
        let Some(connection) = connection else { return };
        let settings = settings::app();
        let request = StatsRequest {
            devices: settings.boolean("stats-devices"),
            guest_memory: settings.boolean("stats-guest-memory"),
        };
        // The call logs it if it fails.
        let Ok(mut stats) = connection.stats(request).await else {
            return;
        };
        for vm in items::<VcVm>(self.vms()) {
            if let Some(stats) = stats.remove(&vm.id()) {
                vm.add_stats(stats);
            }
        }
    }
}

async fn sample(connection: glib::WeakRef<VcConnection>) {
    let interval = || Duration::from_secs(settings::app().uint("stats-interval").into());
    let mut is_first = true;
    loop {
        let start = Instant::now();
        match connection.upgrade() {
            Some(connection) => connection.read_stats().await,
            None => return,
        }
        // The user can change the interval meanwhile.
        loop {
            let every = if is_first { SECOND } else { interval() };
            let left = every.saturating_sub(start.elapsed());
            if left.is_zero() {
                break;
            }
            glib::timeout_future(left.min(SECOND)).await;
        }
        is_first = false;
    }
}
