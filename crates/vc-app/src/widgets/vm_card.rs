// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::OnceCell;

use gtk::subclass::prelude::*;
use gtk::{CompositeTemplate, glib, prelude::*};

use super::{VcOsTile, set_status_class};
use crate::library::{VcVm, watch};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/vm-card.ui")]
    pub struct VcVmCard {
        #[template_child]
        pub tile: TemplateChild<VcOsTile>,
        #[template_child]
        pub pill: TemplateChild<gtk::Label>,
        #[template_child(id = "name")]
        pub name_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub hardware: TemplateChild<gtk::Label>,
        pub vm: OnceCell<VcVm>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcVmCard {
        const NAME: &'static str = "VcVmCard";
        type Type = super::VcVmCard;
        type ParentType = gtk::Button;

        fn class_init(klass: &mut Self::Class) {
            VcOsTile::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcVmCard {}
    impl WidgetImpl for VcVmCard {}
    impl ButtonImpl for VcVmCard {}
}

glib::wrapper! {
    /// A VM in the grid. Clicking it opens the VM.
    pub struct VcVmCard(ObjectSubclass<imp::VcVmCard>)
        @extends gtk::Button, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcVmCard {
    pub fn new(vm: &VcVm) -> Self {
        let card: Self = glib::Object::new();
        let _ = card.imp().vm.set(vm.clone());
        watch(vm, "changed", &card, Self::update);
        card.update();
        card
    }

    fn update(&self) {
        let imp = self.imp();
        let vm = imp.vm.get().expect("set by new()");
        let status = vm.status();
        imp.tile.set_vm(vm);
        imp.pill.set_label(&status.text());
        set_status_class(&*imp.pill, status);
        imp.name_label.set_label(&vm.display_name());
        imp.hardware.set_label(&vm.hardware_line());
    }
}
