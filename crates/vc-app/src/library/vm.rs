// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

use gtk::subclass::prelude::*;
use gtk::{glib, prelude::*};
use virtual_commando_core::{VmId, VmSummary};

use super::{Status, VcConnection};
use crate::os;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcVm {
        pub(super) summary: RefCell<Option<VmSummary>>,
        /// Weak, because the connection owns its VMs.
        pub(super) connection: glib::WeakRef<VcConnection>,
        /// What the app is doing with it, newest last.
        pub(super) busy: RefCell<Vec<(u32, String)>>,
        pub(super) next_busy: Cell<u32>,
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
        let old = self.imp().summary.replace(Some(summary));
        self.emit_by_name::<()>("changed", &[]);
        old.expect("set by new()")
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
    /// done with it meanwhile.
    pub fn busy(&self) -> Option<String> {
        let busy = self.imp().busy.borrow();
        busy.last().map(|(_, text)| text.clone())
    }

    /// Shows a spinner on it until the result is dropped.
    pub fn mark_busy(&self, text: String) -> BusyGuard {
        let imp = self.imp();
        let id = imp.next_busy.get();
        imp.next_busy.set(id + 1);
        imp.busy.borrow_mut().push((id, text));
        self.emit_by_name::<()>("changed", &[]);
        BusyGuard {
            vm: self.downgrade(),
            id,
        }
    }

    /// Its state, or what the app is doing with it.
    pub fn status_text(&self) -> String {
        self.busy().unwrap_or_else(|| self.status().text())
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
            vm.imp().busy.borrow_mut().retain(|(id, _)| *id != self.id);
            vm.emit_by_name::<()>("changed", &[]);
        }
    }
}
