// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

use gtk::subclass::prelude::*;
use gtk::{gdk, glib, prelude::*};
use virtual_commando_core::{ConsoleLogin, GuestAddresses, PowerAction, VmId, VmStats, VmSummary};

use super::history::{History, Point};
use super::{ConnectionState, Status, VcConnection, pictures};
use crate::os;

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
    /// The guest was asked to shut down or to restart, and may not listen.
    Asking,
    /// The same, and the app starts the VM again after that.
    Restarting,
}

impl Work {
    fn allows(self, action: PowerAction) -> bool {
        match self {
            Self::Exclusive => false,
            Self::Changing | Self::Saving | Self::Restoring => action == PowerAction::ForceOff,
            Self::Asking | Self::Restarting => {
                matches!(action, PowerAction::ForceOff | PowerAction::ForceReset)
            }
        }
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
        pub(super) runs: Cell<u32>,
        pub(super) reboots: Cell<u32>,
        pub(super) forced_off: Cell<u32>,
        pub(super) request: Cell<u32>,
        pub(super) addresses: RefCell<Option<GuestAddresses>>,
        pub(super) is_reading: Cell<bool>,
        /// The last picture of its screen, and the `VmSummary::run` it is of.
        pub(super) last_picture: RefCell<Option<(Option<String>, gdk::Texture)>>,
        /// Never on the disk or in the log.
        pub(super) console_login: RefCell<Option<ConsoleLogin>>,
        pub(super) history: RefCell<History>,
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
                    glib::subclass::Signal::builder("stats-changed").build(),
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
            self.imp().history.borrow_mut().clear();
            self.count_run();
        }
        self.update_saved_picture(Status::of(&old));
        if !self.status().has_picture() {
            self.imp().last_picture.take();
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
        self.emit_by_name::<()>("changed", &[]);
        BusyGuard {
            vm: self.downgrade(),
            id,
        }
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
            pictures::forget(connection.uri(), &self.id());
        }
    }

    fn save_picture(&self) {
        if let (Some(connection), Some(picture)) = (self.connection(), self.last_picture()) {
            pictures::save(connection.uri(), &self.id(), &picture);
        }
    }

    /// Reads the picture of a suspended VM from the last time the app ran.
    pub async fn load_picture(&self) -> Option<gdk::Texture> {
        let connection = self.connection()?;
        let picture = pictures::load(connection.uri(), &self.id()).await?;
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

    /// What it did in the last minute, oldest first, while something has
    /// measured it.
    pub fn history(&self) -> Vec<Point> {
        self.imp().history.borrow().points()
    }

    pub(super) fn add_stats(&self, stats: VmStats) {
        // It can have turned off meanwhile.
        if self.with(|vm| vm.state.is_active()) {
            self.imp().history.borrow_mut().add(stats);
            self.emit_by_name::<()>("stats-changed", &[]);
        }
    }

    pub(super) fn pause_stats(&self) {
        self.imp().history.borrow_mut().pause();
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
            vm.imp().busy.borrow_mut().retain(|(id, ..)| *id != self.id);
            vm.emit_by_name::<()>("changed", &[]);
        }
    }
}
