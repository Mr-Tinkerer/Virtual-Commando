// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The tab of a VM.

use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};

use crate::library::{VcConnection, VcVm, watch};
use crate::logging::steps::{N_, Step};
use crate::vm_details::VcVmDetails;
use crate::{shortcuts, vm_actions};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/vm-page.ui")]
    pub struct VcVmPage {
        #[template_child]
        pub banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub stack: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub console_page: TemplateChild<adw::ViewStackPage>,
        #[template_child]
        pub snapshots_page: TemplateChild<adw::ViewStackPage>,
        #[template_child]
        pub details: TemplateChild<VcVmDetails>,
        #[template_child]
        pub switcher_bar: TemplateChild<adw::ViewSwitcherBar>,
        pub switcher: adw::ViewSwitcher,
        pub title: adw::WindowTitle,
        /// The header bar shows these, so they are not in the template.
        pub power: gtk::Box,
        pub primary: gtk::Button,
        pub power_menu: gtk::MenuButton,
        pub vm: OnceCell<VcVm>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcVmPage {
        const NAME: &'static str = "VcVmPage";
        type Type = super::VcVmPage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            VcVmDetails::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcVmPage {}
    impl WidgetImpl for VcVmPage {}
    impl BinImpl for VcVmPage {}
}

glib::wrapper! {
    pub struct VcVmPage(ObjectSubclass<imp::VcVmPage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcVmPage {
    pub fn new(vm: &VcVm) -> Self {
        let page: Self = glib::Object::new();
        let imp = page.imp();
        let _ = imp.vm.set(vm.clone());
        imp.switcher.set_stack(Some(&*imp.stack));
        imp.switcher.set_policy(adw::ViewSwitcherPolicy::Wide);
        page.set_up_power();
        imp.details.set_vm(vm);
        // The console comes first, but it has nothing to show yet.
        imp.stack.set_visible_child_name("details");

        watch(vm, "changed", &page, Self::update);
        if let Some(connection) = vm.connection() {
            watch(&connection, "changed", &page, Self::update);
        }
        imp.banner.connect_button_clicked(glib::clone!(
            #[weak]
            vm,
            move |_| {
                if let Some(connection) = vm.connection() {
                    let step = Step::new("connection.open", N_("Connect again"));
                    step.target(connection.uri()).run(|| connection.open());
                }
            }
        ));
        page.update();
        page
    }

    fn set_up_power(&self) {
        let imp = self.imp();
        imp.power.add_css_class("linked");
        imp.power_menu.set_icon_name("system-shutdown-symbolic");
        imp.power_menu.set_always_show_arrow(true);
        imp.power_menu
            .set_tooltip_text(Some(&gettext("Power Options")));
        imp.power_menu
            .set_menu_model(Some(&vm_actions::power_menu()));
        imp.power.append(&imp.primary);
        imp.power.append(&imp.power_menu);
    }

    fn update_power(&self, vm: &VcVm, connection: &VcConnection) {
        let imp = self.imp();
        let primary = vm_actions::primary(vm);
        imp.primary.set_icon_name(primary.icon);
        imp.primary.set_action_name(Some(primary.action));
        let label = &primary.label;
        imp.primary
            .update_property(&[gtk::accessible::Property::Label(label)]);
        let capabilities = connection.capabilities();
        let tooltip = if connection.provider().is_none() || capabilities.can(primary.power) {
            let keys = shortcuts::keys_of(primary.action);
            format!("{label} ({keys})")
        } else {
            gettext("{provider} can't do this").replace("{provider}", &connection.provider_name())
        };
        imp.primary.set_tooltip_text(Some(&tooltip));
        imp.power.set_visible(!capabilities.power.is_empty());
    }

    fn update(&self) {
        let imp = self.imp();
        let vm = imp.vm.get().expect("set by new()");
        let Some(connection) = vm.connection() else {
            return;
        };
        imp.title.set_title(&vm.display_name());
        imp.title.set_subtitle(&vm.status_text());
        self.update_power(vm, &connection);

        let capabilities = connection.capabilities();
        let has_console = !capabilities.consoles.is_empty() || capabilities.serial_console;
        imp.console_page.set_visible(has_console);
        imp.snapshots_page
            .set_visible(capabilities.snapshots.is_some());

        let old = Some(&connection).filter(|connection| connection.shows_old_state());
        if let Some(text) = old.map(VcConnection::banner_text) {
            imp.banner.set_title(&text);
        }
        imp.banner.set_revealed(old.is_some());
    }

    /// On a narrow window, the switcher moves to the bottom.
    pub fn title_widget(&self, is_narrow: bool) -> gtk::Widget {
        let imp = self.imp();
        imp.switcher_bar.set_reveal(is_narrow);
        if is_narrow {
            imp.title.clone().upcast()
        } else {
            imp.switcher.clone().upcast()
        }
    }

    /// The power buttons.
    pub fn start_widget(&self) -> gtk::Widget {
        self.imp().power.clone().upcast()
    }

    /// Whether this host has the view called `name`.
    pub fn has_view(&self, name: &str) -> bool {
        let stack = &self.imp().stack;
        stack
            .child_by_name(name)
            .is_some_and(|child| stack.page(&child).is_visible())
    }

    pub fn show_view(&self, name: &str) {
        if self.has_view(name) {
            self.imp().stack.set_visible_child_name(name);
        }
    }

    pub fn visible_view(&self) -> Option<String> {
        self.imp().stack.visible_child_name().map(Into::into)
    }
}
