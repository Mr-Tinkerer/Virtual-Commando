// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gtk::subclass::prelude::*;
use gtk::{gdk, glib, prelude::*};
use virtual_commando_core::{
    BoxFuture, ConsoleLogin, GuestAddresses, PowerAction, Snapshot, VcError, VmId, VmSummary,
};

use super::pictures::{self, Kind};
use super::snapshots::PictureKey;
use super::{ConnectionState, Deletion, Status, VcConnection};
use crate::os;

/// For changes that come after the end of what caused them.
const LATE_NEWS: Duration = Duration::from_secs(2);

/// What the app does with a VM while it is busy, which decides whether the VM
/// can still be forced off or reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    /// It may touch the VM's files, so nothing can be done meanwhile.
    Exclusive,
    /// The host changes the VM's state, such as saving it to the disk. A reset
    /// would have to wait for that, but turning it off does not.
    Changing,
    /// The same, while its memory goes to the disk. The console shows how far
    /// that is.
    Saving,
    /// The same, while its memory comes back from there.
    Restoring,
    /// It takes a snapshot, or goes back to one. Meanwhile, its state changes in
    /// ways that are of no interest to the user. The console shows how far that
    /// is too.
    Snapshot,
    /// It deletes one. The guest goes on as if nothing happened.
    DeletingSnapshot,
    /// The guest was asked to shut down or to restart, and may not listen.
    Asking,
    /// The same, and the app starts the VM again after that.
    Restarting,
}

type Reading = BoxFuture<'static, Result<Option<f64>, VcError>>;

impl Work {
    /// Whether it can take minutes, and is worth a bar.
    fn takes_time(self) -> bool {
        matches!(self, Self::Saving | Self::Snapshot | Self::DeletingSnapshot)
    }

    fn allows(self, action: PowerAction) -> bool {
        match self {
            Self::Exclusive => false,
            Self::Changing
            | Self::Saving
            | Self::Restoring
            | Self::Snapshot
            | Self::DeletingSnapshot => action == PowerAction::ForceOff,
            Self::Asking | Self::Restarting => {
                matches!(action, PowerAction::ForceOff | PowerAction::ForceReset)
            }
        }
    }
}

/// How often the host is asked how far its work is.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// Suspending waits for its picture, but not longer than this.
const LONGEST_SCREENSHOT: Duration = Duration::from_secs(3);

/// Whether a picture of its screen is worth reading. `is_of_now` is whether the
/// one that the app has is from after the last change of `status`.
fn wants_screen(status: Status, is_of_now: bool) -> bool {
    match status {
        Status::Running | Status::ShuttingDown | Status::Unknown => true,
        // It does not change until the VM goes on.
        Status::Paused | Status::Asleep | Status::Preserved => !is_of_now,
        Status::Suspended | Status::Off | Status::Crashed => false,
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcVm {
        pub(super) summary: RefCell<Option<VmSummary>>,
        /// Weak, because the connection owns its VMs.
        pub(super) connection: glib::WeakRef<VcConnection>,
        /// What the app is doing with it, newest last.
        pub(super) busy: RefCell<Vec<(u32, Work, String)>>,
        pub(super) next_busy: Cell<u32>,
        /// How much of that is done, if the host knows.
        pub(super) progress: Cell<Option<f64>>,
        pub(super) runs: Cell<u32>,
        pub(super) reboots: Cell<u32>,
        pub(super) forced_off: Cell<u32>,
        pub(super) request: Cell<u32>,
        pub(super) addresses: RefCell<Option<GuestAddresses>>,
        pub(super) is_reading: Cell<bool>,
        /// The last picture of its screen, and the `VmSummary::run` it is of.
        pub(super) last_picture: RefCell<Option<(Option<String>, gdk::Texture)>>,
        /// A small picture of its screen, for its card.
        pub(super) screen: RefCell<Option<gdk::Texture>>,
        /// How often its status has changed.
        pub(super) changes: Cell<u32>,
        /// What `changes` and `runs` were when `screen` was made.
        pub(super) screen_of: Cell<Option<(u32, u32)>>,
        pub(super) is_reading_screen: Cell<bool>,
        pub(super) has_loaded_screen: Cell<bool>,
        /// When it last was done with a snapshot.
        pub(in crate::library) snapshot_work: Cell<Option<Instant>>,
        /// As the host has them. See `snapshots.rs`.
        pub(in crate::library) snapshots: RefCell<Option<Vec<Snapshot>>>,
        pub(in crate::library) snapshots_error: RefCell<Option<VcError>>,
        pub(in crate::library) deletion: RefCell<Option<Deletion>>,
        pub(in crate::library) snapshot_pictures:
            RefCell<HashMap<PictureKey, Option<gdk::Texture>>>,
        pub(in crate::library) is_reading_snapshots: Cell<bool>,
        pub(in crate::library) snapshot_reads: Cell<u32>,
        /// The number of the read that `snapshots` is from.
        pub(in crate::library) newest_snapshots: Cell<u32>,
        /// Never on the disk or in the log.
        pub(super) console_login: RefCell<Option<ConsoleLogin>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcVm {
        const NAME: &'static str = "VcVm";
        type Type = super::VcVm;
    }

    impl ObjectImpl for VcVm {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("changed").build(),
                    glib::subclass::Signal::builder("removed").build(),
                    // The user has looked at what another program changed.
                    glib::subclass::Signal::builder("outside-seen").build(),
                    // There is another picture of its screen.
                    glib::subclass::Signal::builder("screen-changed").build(),
                    glib::subclass::Signal::builder("snapshots-changed").build(),
                    // From time to time while it may have some, even if nobody
                    // knows how much.
                    glib::subclass::Signal::builder("progress").build(),
                ]
            })
        }
    }
}

glib::wrapper! {
    /// One VM. Everything about it can change except its ID and connection.
    pub struct VcVm(ObjectSubclass<imp::VcVm>);
}

impl VcVm {
    pub(super) fn new(connection: &VcConnection, summary: VmSummary) -> Self {
        let vm: Self = glib::Object::new();
        vm.imp().connection.set(Some(connection));
        vm.imp().summary.replace(Some(summary));
        vm
    }

    /// Returns what it was before.
    pub(super) fn update(&self, summary: VmSummary) -> VmSummary {
        if !summary.state.is_active() {
            self.imp().addresses.take();
        }
        // A picture from before the last start is too old to show.
        if summary.run.is_some() {
            let mut last = self.imp().last_picture.borrow_mut();
            last.take_if(|(run, _)| *run != summary.run);
        }
        let old = self.imp().summary.replace(Some(summary));
        let old = old.expect("set by new()");
        if self.with(|vm| vm.run != old.run) {
            self.count_run();
        }
        self.update_saved_picture(Status::of(&old));
        if !self.status().has_picture() {
            self.imp().last_picture.take();
        }
        if self.status() != Status::of(&old) {
            self.imp().changes.set(self.imp().changes.get() + 1);
            if old.state.is_active() && !self.with(|vm| vm.state.is_active()) {
                self.save_screen();
            } else if self.status() == Status::Paused {
                // Later, it would have to be read again for every card.
                self.read_screen();
            }
        }
        self.emit_by_name::<()>("changed", &[]);
        old
    }

    pub(super) fn emit_removed(&self) {
        self.emit_by_name::<()>("removed", &[]);
    }

    /// Looks at everything the provider told about it.
    pub fn with<T>(&self, read: impl FnOnce(&VmSummary) -> T) -> T {
        read(self.imp().summary.borrow().as_ref().expect("set by new()"))
    }

    /// `None` only while the app closes.
    pub fn connection(&self) -> Option<VcConnection> {
        self.imp().connection.upgrade()
    }

    pub fn id(&self) -> VmId {
        self.with(|vm| vm.id.clone())
    }

    pub fn display_name(&self) -> String {
        self.with(|vm| vm.display_name().to_owned())
    }

    pub fn status(&self) -> Status {
        self.with(Status::of)
    }

    pub fn os_name(&self) -> String {
        self.with(|vm| vm.os.as_deref().map_or_else(os::unknown, os::name))
    }

    /// What the app is doing with it, such as "Starting…". Nothing else can be
    /// done with it meanwhile, apart from what `allows` says.
    pub fn busy(&self) -> Option<String> {
        let busy = self.imp().busy.borrow();
        busy.last().map(|(_, _, text)| text.clone())
    }

    /// Whether what the app is doing with it leaves room for `action`.
    pub fn allows(&self, action: PowerAction) -> bool {
        let busy = self.imp().busy.borrow();
        busy.iter().all(|(_, work, _)| work.allows(action))
    }

    /// Whether `work` is one of the things that the app is doing with it.
    pub fn is_doing(&self, work: Work) -> bool {
        let busy = self.imp().busy.borrow();
        busy.iter().any(|(_, other, _)| *other == work)
    }

    /// Whether the app starts it again as soon as it is off.
    pub fn is_restarting(&self) -> bool {
        self.is_doing(Work::Restarting)
    }

    /// Whether changes of its state come from a snapshot. The host tells about
    /// the last of them when the work is already done.
    pub(super) fn is_at_snapshot(&self) -> bool {
        let last = self.imp().snapshot_work.get();
        let is_busy = self.is_doing(Work::Snapshot) || self.is_doing(Work::DeletingSnapshot);
        is_busy || last.is_some_and(|last| last.elapsed() < LATE_NEWS)
    }

    /// Shows a spinner on it until the result is dropped. Nothing can be done
    /// with it meanwhile.
    pub fn mark_busy(&self, text: String) -> BusyGuard {
        self.mark_busy_with(Work::Exclusive, text)
    }

    pub fn mark_busy_with(&self, work: Work, text: String) -> BusyGuard {
        let imp = self.imp();
        let id = imp.next_busy.get();
        imp.next_busy.set(id + 1);
        imp.busy.borrow_mut().push((id, work, text));
        if work.takes_time() {
            imp.progress.set(None);
            self.follow_progress(id, work);
        }
        self.emit_by_name::<()>("changed", &[]);
        BusyGuard {
            vm: self.downgrade(),
            id,
        }
    }

    /// How much is done of what the app is doing with it, between 0 and 1. `None`
    /// if nobody knows.
    pub fn progress(&self) -> Option<f64> {
        let busy = self.imp().busy.borrow();
        let has_any = busy.iter().any(|(_, work, _)| work.takes_time());
        self.imp().progress.get().filter(|_| has_any)
    }

    /// Asks the host until the work with this number is done.
    fn follow_progress(&self, id: u32, work: Work) {
        let vm = self.downgrade();
        glib::spawn_future_local(async move {
            loop {
                let Some(reading) = vm.upgrade().and_then(|vm| vm.read_progress(id, work)) else {
                    return;
                };
                let found = match reading {
                    Some(reading) => reading.await,
                    None => Ok(None),
                };
                let Some(vm) = vm.upgrade().filter(|vm| vm.has_work(id)) else {
                    return;
                };
                // At the end there are no numbers any more, and the bar stays.
                if let Ok(Some(new)) = found {
                    let old = vm.imp().progress.get().unwrap_or(0.0);
                    vm.imp().progress.set(Some(new.max(old)));
                }
                vm.emit_by_name::<()>("progress", &[]);
                drop(vm);
                glib::timeout_future(PROGRESS_INTERVAL).await;
            }
        });
    }

    fn has_work(&self, id: u32) -> bool {
        let busy = self.imp().busy.borrow();
        busy.iter().any(|(other, ..)| *other == id)
    }

    /// `None` once the work is done. Without anything to read if the host never
    /// knows.
    fn read_progress(&self, id: u32, work: Work) -> Option<Option<Reading>> {
        let provider = self.connection().and_then(|it| it.provider());
        self.has_work(id).then(|| {
            let provider = provider?;
            match work {
                Work::Saving => Some(provider.save_progress(&self.id())),
                Work::Snapshot => Some(provider.snapshots()?.progress(&self.id())),
                _ => None,
            }
        })
    }

    /// Changes when it starts or turns off, and when the connection is lost,
    /// because it can do both unseen then. `VmSummary::run` can't tell that,
    /// as libvirt may count from the start again after it restarted.
    pub fn runs(&self) -> u32 {
        self.imp().runs.get()
    }

    pub(super) fn count_run(&self) {
        self.imp().runs.set(self.runs() + 1);
    }

    /// How often it restarted without turning off, as far as the app saw it.
    pub fn reboots(&self) -> u32 {
        self.imp().reboots.get()
    }

    pub(super) fn count_reboot(&self) {
        self.imp().reboots.set(self.reboots() + 1);
    }

    /// How often the user has forced it off here.
    pub fn forced_off(&self) -> u32 {
        self.imp().forced_off.get()
    }

    pub fn count_force_off(&self) {
        self.imp().forced_off.set(self.forced_off() + 1);
    }

    /// The number of the last thing that the user wanted from it. Who waits for
    /// an older one can stop.
    pub fn request(&self) -> u32 {
        self.imp().request.get()
    }

    pub fn next_request(&self) -> u32 {
        self.imp().request.set(self.request() + 1);
        self.request()
    }

    /// Its state, or what the app is doing with it.
    pub fn status_text(&self) -> String {
        self.busy().unwrap_or_else(|| self.status().text())
    }

    /// The picture is on the disk as long as the VM is suspended.
    fn update_saved_picture(&self, old: Status) {
        let is_suspended = self.status() == Status::Suspended;
        if is_suspended == (old == Status::Suspended) {
            return;
        }
        if is_suspended {
            self.save_picture();
            return;
        }
        if !self.with(|vm| vm.state.is_active()) {
            // The state that it shows was discarded.
            self.imp().last_picture.take();
        }
        if let Some(connection) = self.connection() {
            pictures::forget(Kind::Suspended, connection.uri(), &self.id());
        }
    }

    fn save_picture(&self) {
        if let (Some(connection), Some(picture)) = (self.connection(), self.last_picture()) {
            pictures::save(Kind::Suspended, connection.uri(), &self.id(), &picture);
        }
    }

    /// Reads the picture of a suspended VM from the last time the app ran.
    pub async fn load_picture(&self) -> Option<gdk::Texture> {
        let connection = self.connection()?;
        let picture = pictures::load(Kind::Suspended, connection.uri(), &self.id()).await?;
        // It can have changed meanwhile.
        if self.status() != Status::Suspended {
            return None;
        }
        let mut last = self.imp().last_picture.borrow_mut();
        let (_, picture) = last.get_or_insert((None, picture));
        Some(picture.clone())
    }

    /// What was on its screen when somebody last looked at it.
    pub fn last_picture(&self) -> Option<gdk::Texture> {
        let last = self.imp().last_picture.borrow();
        last.as_ref().map(|(_, picture)| picture.clone())
    }

    /// `run` is the `VmSummary::run` that the picture is of.
    pub fn keep_picture(&self, run: Option<String>, picture: gdk::Texture) {
        self.imp().last_picture.replace(Some((run, picture)));
        if self.status() == Status::Suspended {
            self.save_picture();
        }
    }

    /// A small picture of its screen: of now while it runs, and the last one
    /// while it does not. `None` if the app has never seen it.
    pub fn screen(&self) -> Option<gdk::Texture> {
        self.imp().screen.borrow().clone()
    }

    fn set_screen(&self, screen: Option<gdk::Texture>) {
        let imp = self.imp();
        imp.screen_of
            .set(screen.is_some().then(|| (imp.changes.get(), self.runs())));
        let old = imp.screen.replace(screen);
        if old.is_some() || imp.screen.borrow().is_some() {
            self.emit_by_name::<()>("screen-changed", &[]);
        }
    }

    /// Gets a new picture for `screen`, if that is old. There are no events for
    /// what a VM draws, so whoever shows it calls this from time to time.
    pub fn read_screen(&self) {
        let imp = self.imp();
        let Some(connection) = self.connection() else {
            return;
        };
        if !self.with(|vm| vm.state.is_active()) {
            return self.load_screen();
        }
        let is_of_now = imp
            .screen_of
            .get()
            .is_some_and(|(changes, _)| changes == imp.changes.get());
        // The host would have to wait until it is done with the other thing.
        let is_free = imp
            .busy
            .borrow()
            .iter()
            .all(|(_, work, _)| matches!(work, Work::Asking | Work::Restarting));
        if is_free
            && wants_screen(self.status(), is_of_now)
            && connection.state() == ConnectionState::Connected
            && !imp.is_reading_screen.replace(true)
        {
            connection.read_screen_of(self);
        }
    }

    pub(super) async fn read_screen_now(&self) {
        let imp = self.imp();
        let of = (imp.changes.get(), self.runs());
        let screen = self.take_screenshot().await;
        imp.is_reading_screen.set(false);
        if of != (imp.changes.get(), self.runs()) {
            // It can be of the time before or after that.
            return self.read_screen();
        }
        match screen {
            Some((_, small)) => self.set_screen(Some(small)),
            // A picture of another run would be wrong.
            None if imp.screen_of.get().is_none_or(|(_, runs)| runs != of.1) => {
                self.set_screen(None);
            }
            None => {}
        }
    }

    /// `None` if it has no screen, or if that failed. The call logs why.
    pub async fn take_screenshot(&self) -> Option<pictures::Both> {
        let provider = self.connection()?.provider()?;
        let screenshot = provider.screenshot(&self.id()).await.ok()??;
        pictures::read(screenshot).await
    }

    /// Keeps what is on its screen, because that is over in a moment.
    pub async fn keep_screen(&self) {
        let run = self.with(|vm| vm.run.clone());
        // Nobody should have to wait long for a picture.
        let screenshot = glib::future_with_timeout(LONGEST_SCREENSHOT, self.take_screenshot());
        let Ok(Some((full, small))) = screenshot.await else {
            return;
        };
        if self.with(|vm| vm.run == run) {
            self.keep_picture(run, full);
            self.set_screen(Some(small));
        }
    }

    /// The same with what its console shows, which has stopped just now.
    pub fn keep_last_screen(&self, picture: &gdk::Texture) {
        let small = pictures::shrink(picture);
        let changes = self.imp().changes.get();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = vm)]
            self,
            async move {
                let small = small.await;
                if small.is_some() && vm.imp().changes.get() == changes {
                    vm.set_screen(small);
                    vm.save_screen();
                }
            }
        ));
    }

    fn save_screen(&self) {
        if let (Some(connection), Some(screen)) = (self.connection(), self.screen()) {
            pictures::save(Kind::Last, connection.uri(), &self.id(), &screen);
        }
    }

    /// Reads the last one from the time before the app started.
    fn load_screen(&self) {
        let imp = self.imp();
        let Some(connection) = self.connection() else {
            return;
        };
        if imp.screen.borrow().is_some() || imp.has_loaded_screen.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = vm)]
            self,
            async move {
                let (uri, id) = (connection.uri(), vm.id());
                let mut screen = pictures::load(Kind::Last, uri, &id).await;
                if screen.is_none() {
                    let full = pictures::load(Kind::Suspended, uri, &id).await;
                    if let Some(full) = full {
                        screen = pictures::shrink(&full).await;
                    }
                }
                let is_wanted = vm.screen().is_none() && !vm.with(|vm| vm.state.is_active());
                if is_wanted && screen.is_some() {
                    vm.set_screen(screen);
                }
            }
        ));
    }

    /// What the user entered for its screen, until the app closes.
    pub fn console_login(&self) -> Option<ConsoleLogin> {
        self.imp().console_login.borrow().clone()
    }

    pub fn set_console_login(&self, login: Option<ConsoleLogin>) {
        self.imp().console_login.replace(login);
    }

    /// Its IP addresses, as of the last `read_addresses`.
    pub fn addresses(&self) -> Option<GuestAddresses> {
        self.imp().addresses.borrow().clone()
    }

    /// Asks the host for the IP addresses. There are no events for them, so
    /// whoever shows them calls this from time to time.
    pub fn read_addresses(&self) {
        let is_active = self.with(|vm| vm.state.is_active());
        let connection = self.connection();
        let connection = connection.filter(|c| c.state() == ConnectionState::Connected);
        let Some(provider) = connection.and_then(|connection| connection.provider()) else {
            return;
        };
        // A guest agent that hangs takes a while to give up on.
        if !is_active || self.imp().is_reading.replace(true) {
            return;
        }
        let work = provider.guest_addresses(&self.id());
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = vm)]
            self,
            async move {
                let result = work.await;
                vm.imp().is_reading.set(false);
                let addresses = match result {
                    Ok(addresses) => addresses,
                    Err(error) => {
                        tracing::debug!("Could not read the IP addresses: {error}");
                        None
                    }
                };
                // It can have turned off meanwhile.
                let addresses = addresses.filter(|_| vm.with(|vm| vm.state.is_active()));
                if *vm.imp().addresses.borrow() != addresses {
                    vm.imp().addresses.replace(addresses);
                    vm.emit_by_name::<()>("changed", &[]);
                }
            }
        ));
    }

    /// Such as "4 vCPUs · 8 GiB · Debian 13".
    pub fn hardware_line(&self) -> String {
        let (vcpus, memory) = self.with(|vm| (vm.vcpus, vm.memory));
        [
            vcpus.map(crate::format::vcpus),
            memory.map(crate::format::bytes),
            Some(self.os_name()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

/// Keeps a VM busy, see `VcVm::mark_busy`.
#[must_use]
pub struct BusyGuard {
    vm: glib::WeakRef<VcVm>,
    id: u32,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if let Some(vm) = self.vm.upgrade() {
            if vm.is_doing(Work::Snapshot) || vm.is_doing(Work::DeletingSnapshot) {
                vm.imp().snapshot_work.set(Some(Instant::now()));
            }
            vm.imp().busy.borrow_mut().retain(|(id, ..)| *id != self.id);
            vm.emit_by_name::<()>("changed", &[]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_screen_that_changes_is_read_again() {
        for (status, old, new) in [
            (Status::Running, true, true),
            (Status::ShuttingDown, true, true),
            (Status::Paused, true, false),
            (Status::Asleep, true, false),
            (Status::Preserved, true, false),
            (Status::Suspended, false, false),
            (Status::Off, false, false),
            (Status::Crashed, false, false),
        ] {
            assert_eq!(wants_screen(status, false), old, "{status:?}");
            assert_eq!(wants_screen(status, true), new, "{status:?}");
        }
    }
}
