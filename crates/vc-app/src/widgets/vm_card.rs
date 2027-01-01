// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{CompositeTemplate, glib};

use super::{VcOsTile, is_on_screen, set_status_class, while_mapped};
use crate::library::{VcVm, watch};
use crate::main_view::VcMainView;
use crate::vm_actions;

/// How often to look at the screen of a VM that runs.
const SCREEN_INTERVAL: Duration = Duration::from_secs(4);

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/vm-card.ui")]
    pub struct VcVmCard {
        #[template_child]
        pub card: TemplateChild<gtk::Button>,
        #[template_child]
        pub tile: TemplateChild<VcOsTile>,
        /// What is on its screen. Without that, `tile` is in its place.
        #[template_child]
        pub screen: TemplateChild<gtk::Picture>,
        /// The same as `tile`, next to the name.
        #[template_child]
        pub small_tile: TemplateChild<VcOsTile>,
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
        watch(vm, "screen-changed", &card, Self::update_screen);
        while_mapped(&card, SCREEN_INTERVAL, Self::read_screen);
        card.follow_scrolling();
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
        imp.small_tile.set_vm(vm);
        imp.pill.set_label(&vm.status_text());
        set_status_class(&*imp.pill, status);
        imp.name_label.set_label(&vm.display_name());
        imp.hardware.set_label(&vm.hardware_line());
        self.update_run();
        self.update_screen();
        if self.is_mapped() {
            self.read_screen();
        }
    }

    fn update_screen(&self) {
        let imp = self.imp();
        let screen = imp.vm.get().and_then(VcVm::screen);
        let has_screen = screen.is_some();
        imp.screen.set_paintable(screen.as_ref());
        imp.screen.set_visible(has_screen);
        imp.tile.set_visible(!has_screen);
        imp.small_tile.set_visible(has_screen);
    }

    fn read_screen(&self) {
        if is_on_screen(self)
            && let Some(vm) = self.imp().vm.get()
        {
            vm.read_screen();
        }
    }

    /// A card that comes into view does not have to wait for its first picture.
    fn follow_scrolling(&self) {
        let following: RefCell<Option<(gtk::Adjustment, glib::SignalHandlerId)>> =
            RefCell::default();
        let following = Rc::new(following);
        let stop = glib::clone!(
            #[strong]
            following,
            move || {
                if let Some((adjustment, handler)) = following.take() {
                    adjustment.disconnect(handler);
                }
            }
        );
        self.connect_unmap(glib::clone!(
            #[strong]
            stop,
            move |_| stop()
        ));
        self.connect_map(move |card| {
            stop();
            let window = card.ancestor(gtk::ScrolledWindow::static_type());
            let Some(window) = window.and_downcast::<gtk::ScrolledWindow>() else {
                return;
            };
            let adjustment = window.vadjustment();
            let handler = adjustment.connect_value_changed(glib::clone!(
                #[weak]
                card,
                move |_| {
                    let vm = card.imp().vm.get();
                    if vm.is_some_and(|vm| vm.screen().is_none()) {
                        card.read_screen();
                    }
                }
            ));
            following.replace(Some((adjustment, handler)));
        });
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
