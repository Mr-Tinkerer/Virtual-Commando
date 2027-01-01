// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The tab of a VM.

use std::cell::{Cell, OnceCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};

use crate::console::VcConsolePage;
use crate::library::{ConnectionState, VcConnection, VcVm, watch};
use crate::logging::steps::{N_, Step};
use crate::snapshots_page::VcSnapshotsPage;
use crate::vm_details::VcVmDetails;
use crate::widgets::{PowerButtons, VcNotesGroup};
use crate::{shortcuts, snapshot_actions};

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
        pub console: TemplateChild<VcConsolePage>,
        #[template_child]
        pub snapshots_page: TemplateChild<adw::ViewStackPage>,
        #[template_child]
        pub snapshots: TemplateChild<VcSnapshotsPage>,
        #[template_child]
        pub details: TemplateChild<VcVmDetails>,
        #[template_child]
        pub switcher_bar: TemplateChild<adw::ViewSwitcherBar>,
        pub switcher: adw::ViewSwitcher,
        pub title: adw::WindowTitle,
        /// The header bar shows these, so they are not in the template.
        pub power: PowerButtons,
        pub start: gtk::Box,
        pub snapshot_buttons: gtk::Box,
        pub is_narrow: Cell<bool>,
        pub vm: OnceCell<VcVm>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcVmPage {
        const NAME: &'static str = "VcVmPage";
        type Type = super::VcVmPage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            VcConsolePage::ensure_type();
            VcSnapshotsPage::ensure_type();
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
        imp.console.set_vm(vm);
        imp.details.set_vm(vm);
        imp.snapshots.set_vm(vm);
        imp.start.set_spacing(6);
        imp.start.append(&imp.power.widget);
        imp.start.append(&imp.snapshot_buttons);
        for (icon, text, action) in [
            (
                "camera-photo-symbolic",
                gettext("Take Snapshot"),
                "vm.take-snapshot",
            ),
            (
                "edit-undo-symbolic",
                gettext("Revert to Current Snapshot"),
                "vm.revert-to-current",
            ),
        ] {
            let keys = shortcuts::keys_of(action);
            let tooltip = match keys.as_str() {
                "" => text.clone(),
                _ => format!("{text} ({keys})"),
            };
            let button = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .action_name(action)
                // The console keeps the focus.
                .focus_on_click(false)
                .build();
            button.update_property(&[gtk::accessible::Property::Label(&text)]);
            imp.snapshot_buttons.append(&button);
        }
        imp.stack.connect_visible_child_name_notify(glib::clone!(
            #[weak]
            page,
            move |_| page.view_changed()
        ));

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
        page.view_changed();
        page
    }

    fn update(&self) {
        let imp = self.imp();
        let vm = imp.vm.get().expect("set by new()");
        let Some(connection) = vm.connection() else {
            return;
        };
        imp.title.set_title(&vm.display_name());
        imp.title.set_subtitle(&vm.status_text());
        imp.power.update(vm, &connection);

        let capabilities = connection.capabilities();
        let has_console = !capabilities.consoles.is_empty() || capabilities.serial_console;
        imp.console_page.set_visible(has_console);
        let has_snapshots = capabilities.snapshots.is_some();
        imp.snapshots_page.set_visible(has_snapshots);
        self.update_snapshot_buttons();
        // The button for reverting needs to know whether there is one.
        let is_open = connection.state() == ConnectionState::Connected;
        if is_open && has_snapshots && vm.snapshots().is_none() && vm.snapshots_error().is_none() {
            vm.read_snapshots();
        }

        let old = Some(&connection).filter(|connection| connection.shows_old_state());
        if let Some(text) = old.map(VcConnection::banner_text) {
            imp.banner.set_title(&text);
        }
        imp.banner.set_revealed(old.is_some());
    }

    /// On a narrow window, the switcher moves to the bottom.
    pub fn title_widget(&self, is_narrow: bool) -> gtk::Widget {
        let imp = self.imp();
        imp.is_narrow.set(is_narrow);
        self.update_snapshot_buttons();
        imp.console.set_narrow(is_narrow);
        self.update_switcher_bar();
        if is_narrow {
            imp.title.clone().upcast()
        } else {
            imp.switcher.clone().upcast()
        }
    }

    /// On a narrow window, they are only on the Snapshots page.
    fn update_snapshot_buttons(&self) {
        let imp = self.imp();
        let vm = imp.vm.get().expect("set by new()");
        let is_shown = !imp.is_narrow.get() && snapshot_actions::has_snapshots(vm);
        imp.snapshot_buttons.set_visible(is_shown);
    }

    /// The buttons for power and snapshots.
    pub fn start_widget(&self) -> gtk::Widget {
        self.imp().start.clone().upcast()
    }

    /// The buttons of the console.
    pub fn end_widget(&self) -> Option<gtk::Widget> {
        self.imp().console.header_widget()
    }

    pub fn notes(&self) -> VcNotesGroup {
        self.imp().details.imp().notes.get()
    }

    pub fn console(&self) -> &VcConsolePage {
        &self.imp().console
    }

    fn update_switcher_bar(&self) {
        let imp = self.imp();
        let is_shown = imp.is_narrow.get() && !imp.console.is_fullscreen();
        imp.switcher_bar.set_reveal(is_shown);
    }

    /// Shows only the VM's screen. The rest of the window is up to the caller.
    pub fn set_fullscreen(&self, is_fullscreen: bool) {
        self.imp().console.set_fullscreen(is_fullscreen);
        self.update_switcher_bar();
    }

    fn view_changed(&self) {
        let imp = self.imp();
        let is_console = self.visible_view().as_deref() == Some("console");
        imp.console.set_current(is_console);
        if !is_console && imp.console.is_fullscreen() {
            let _ = self.activate_action("win.fullscreen", None);
        }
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
