// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{CompositeTemplate, glib};

use super::{VcOsTile, set_status_class};
use crate::library::{VcVm, watch};
use crate::main_view::VcMainView;
use crate::vm_actions;

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/vm-card.ui")]
    pub struct VcVmCard {
        #[template_child]
        pub card: TemplateChild<gtk::Button>,
        #[template_child]
        pub tile: TemplateChild<VcOsTile>,
        #[template_child]
        pub pill: TemplateChild<gtk::Label>,
        #[template_child(id = "name")]
        pub name_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub hardware: TemplateChild<gtk::Label>,
        /// Only there under the pointer, so that touching the card does not
        /// start the VM by mistake.
        #[template_child]
        pub run: TemplateChild<gtk::Button>,
        pub pointer: gtk::EventControllerMotion,
        pub vm: OnceCell<VcVm>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcVmCard {
        const NAME: &'static str = "VcVmCard";
        type Type = super::VcVmCard;
        type ParentType = adw::Bin;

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
    impl BinImpl for VcVmCard {}
}

glib::wrapper! {
    /// A VM in the grid. Clicking it opens the VM.
    pub struct VcVmCard(ObjectSubclass<imp::VcVmCard>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcVmCard {
    pub fn new(vm: &VcVm) -> Self {
        let card: Self = glib::Object::new();
        let _ = card.imp().vm.set(vm.clone());
        watch(vm, "changed", &card, Self::update);
        let imp = card.imp();
        card.add_controller(imp.pointer.clone());
        watch(
            &imp.pointer,
            "notify::contains-pointer",
            &card,
            Self::update_run,
        );
        imp.run.connect_clicked(glib::clone!(
            #[weak]
            card,
            move |_| {
                let view = card.ancestor(VcMainView::static_type());
                if let (Some(view), Some(vm)) = (view.and_downcast(), card.imp().vm.get()) {
                    vm_actions::run(&view, vm);
                }
            }
        ));
        card.update();
        card
    }

    pub fn connect_clicked(&self, react: impl Fn() + 'static) {
        self.imp().card.connect_clicked(move |_| react());
    }

    fn update(&self) {
        let imp = self.imp();
        let vm = imp.vm.get().expect("set by new()");
        let status = vm.status();
        imp.tile.set_vm(vm);
        imp.pill.set_label(&vm.status_text());
        set_status_class(&*imp.pill, status);
        imp.name_label.set_label(&vm.display_name());
        imp.hardware.set_label(&vm.hardware_line());
        self.update_run();
    }

    fn update_run(&self) {
        let imp = self.imp();
        let vm = imp.vm.get().expect("set by new()");
        let is_visible = imp.pointer.contains_pointer() && vm_actions::can_run(vm);
        imp.run.set_visible(is_visible);
        let label = vm_actions::primary(vm).label;
        imp.run.set_tooltip_text(Some(&label));
        imp.run
            .update_property(&[gtk::accessible::Property::Label(&label)]);
    }
}
