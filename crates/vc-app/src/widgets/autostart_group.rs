// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{Cell, OnceCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use virtual_commando_core::Autostart;

use crate::library::{VcVm, watch};
use crate::logging::steps::{self, N_, Step};
use crate::{errors, vm_actions};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/autostart-group.ui")]
    pub struct VcAutostartGroup {
        #[template_child]
        pub always: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub once: TemplateChild<adw::SwitchRow>,
        pub vm: OnceCell<VcVm>,
        /// While the switches follow the VM and not the user.
        pub is_syncing: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcAutostartGroup {
        const NAME: &'static str = "VcAutostartGroup";
        type Type = super::VcAutostartGroup;
        type ParentType = adw::PreferencesGroup;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcAutostartGroup {}
    impl WidgetImpl for VcAutostartGroup {}
    impl PreferencesGroupImpl for VcAutostartGroup {}
}

glib::wrapper! {
    /// Whether a VM starts together with its host.
    pub struct VcAutostartGroup(ObjectSubclass<imp::VcAutostartGroup>)
        @extends adw::PreferencesGroup, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcAutostartGroup {
    /// Called once, right after it was created.
    pub fn set_vm(&self, vm: &VcVm) {
        let imp = self.imp();
        let _ = imp.vm.set(vm.clone());
        for row in [&imp.always, &imp.once] {
            row.connect_active_notify(glib::clone!(
                #[weak(rename_to = group)]
                self,
                move |_| {
                    if !group.imp().is_syncing.get() {
                        group.apply();
                    }
                }
            ));
        }
        watch(vm, "changed", self, Self::update);
        if let Some(connection) = vm.connection() {
            watch(&connection, "changed", self, Self::update);
        }
        self.update();
    }

    fn update(&self) {
        let imp = self.imp();
        let vm = imp.vm.get().expect("set by set_vm()");
        let Some(connection) = vm.connection() else {
            return;
        };
        let capabilities = connection.capabilities();
        let (autostart, persistent) = vm.with(|vm| (vm.autostart, vm.persistent));
        // A temporary VM is gone when the host starts again.
        self.set_visible(capabilities.autostart && persistent);
        self.set_sensitive(vm_actions::is_ready(vm));
        imp.is_syncing.set(true);
        imp.always.set_active(autostart != Autostart::Never);
        imp.once.set_active(autostart == Autostart::Once);
        imp.is_syncing.set(false);
        imp.once
            .set_visible(capabilities.autostart_once && autostart != Autostart::Never);
    }

    fn apply(&self) {
        let imp = self.imp();
        let vm = imp.vm.get().expect("set by set_vm()");
        let Some(provider) = vm.connection().and_then(|connection| connection.provider()) else {
            return;
        };
        let autostart = match (imp.always.is_active(), imp.once.is_active()) {
            (false, _) => Autostart::Never,
            (true, true) => Autostart::Once,
            (true, false) => Autostart::Always,
        };
        let step = Step::new("vm.autostart", N_("Change the automatic start"));
        let step = step.vm(vm).target(format!("{autostart:?}")).start();
        let _step = step.enter();
        let work = provider.set_autostart(&vm.id(), autostart);
        steps::spawn(glib::clone!(
            #[weak(rename_to = group)]
            self,
            async move {
                if let Err(error) = work.await {
                    let heading = gettext("Could Not Change the Automatic Start");
                    errors::show_with_heading(&group, &heading, &error);
                    group.update();
                }
            }
        ));
    }
}
