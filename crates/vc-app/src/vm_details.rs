// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Details view of a VM.

use std::cell::{OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};

use virtual_commando_core::{Autostart, names_match};

use crate::library::{VcVm, watch};
use crate::providers::{self, HardwareRow};
use crate::widgets::{VcAddressRow, VcAutostartGroup, VcNotesGroup, VcOsTile, set_status_class};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/vm-details.ui")]
    pub struct VcVmDetails {
        #[template_child]
        pub tile: TemplateChild<VcOsTile>,
        #[template_child]
        pub pills: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub name_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub rename: TemplateChild<gtk::Button>,
        #[template_child]
        pub address_row: TemplateChild<VcAddressRow>,
        #[template_child]
        pub autostart: TemplateChild<VcAutostartGroup>,
        #[template_child]
        pub os_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub snapshot_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub agent_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub provider_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub notes: TemplateChild<VcNotesGroup>,
        #[template_child]
        pub hardware: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub outside_dot: TemplateChild<gtk::Box>,
        pub vm: OnceCell<VcVm>,
        /// Follows the window while the page shows.
        pub window: RefCell<Option<(gtk::Window, glib::SignalHandlerId)>>,
        pub hardware_rows: RefCell<(Vec<HardwareRow>, Vec<adw::ActionRow>)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcVmDetails {
        const NAME: &'static str = "VcVmDetails";
        type Type = super::VcVmDetails;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            VcAddressRow::ensure_type();
            VcAutostartGroup::ensure_type();
            VcNotesGroup::ensure_type();
            VcOsTile::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcVmDetails {}
    impl WidgetImpl for VcVmDetails {
        fn map(&self) {
            self.parent_map();
            let details = self.obj();
            details.refresh();
            let window = details.root().and_downcast::<gtk::Window>();
            let window = window.map(|window| {
                let handler = window.connect_is_active_notify(glib::clone!(
                    #[weak]
                    details,
                    move |window| {
                        if window.is_active() {
                            details.refresh();
                        }
                    }
                ));
                (window, handler)
            });
            self.window.replace(window);
        }

        fn unmap(&self) {
            if let Some((window, handler)) = self.window.take() {
                window.disconnect(handler);
            }
            self.parent_unmap();
        }
    }
    impl BinImpl for VcVmDetails {}
}

glib::wrapper! {
    pub struct VcVmDetails(ObjectSubclass<imp::VcVmDetails>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcVmDetails {
    /// Called once, right after it was created.
    pub fn set_vm(&self, vm: &VcVm) {
        let imp = self.imp();
        let _ = imp.vm.set(vm.clone());
        for row in [
            &imp.name_row,
            &imp.os_row,
            &imp.agent_row,
            &imp.snapshot_row,
            &imp.provider_row,
        ] {
            // Names can contain "&".
            row.set_use_markup(false);
        }
        imp.address_row.set_vm(vm, self);
        imp.autostart.set_vm(vm);
        imp.notes.set_vm(vm);
        watch(vm, "changed", self, Self::update);
        watch(vm, "outside-seen", self, Self::update);
        watch(vm, "snapshots-changed", self, Self::update);
        if let Some(connection) = vm.connection() {
            watch(&connection, "changed", self, Self::update);
        }
        self.update();
    }

    fn update(&self) {
        let imp = self.imp();
        let Some(vm) = imp.vm.get() else { return };
        let Some(connection) = vm.connection() else {
            return;
        };
        let summary = vm.with(Clone::clone);
        let provider = connection.provider_id().and_then(providers::ui);

        imp.tile.set_vm(vm);
        // `remove_all` needs libadwaita 1.8.
        while let Some(pill) = imp.pills.first_child() {
            imp.pills.remove(&pill);
        }
        let status = pill(&vm.status_text());
        set_status_class(&status, vm.status());
        imp.pills.append(&status);
        if summary.autostart != Autostart::Never {
            imp.pills.append(&pill(&gettext("Autostart")));
        }
        if !summary.persistent {
            imp.pills.append(&pill(&gettext("Temporary")));
        }
        if summary.pending_changes {
            let waiting = pill(&gettext("Pending Changes"));
            waiting.add_css_class("paused");
            waiting.set_tooltip_text(Some(&gettext(
                "Some settings only change after it shuts down",
            )));
            imp.pills.append(&waiting);
        }
        if let Some(firmware) = provider.and_then(|provider| provider.firmware(&summary)) {
            imp.pills.append(&pill(&firmware));
        }

        // The title is what the app shows everywhere, but other tools use the
        // name.
        let title = summary.display_name();
        imp.name_row
            .set_subtitle(&if names_match(title, &summary.name) {
                title.to_owned()
            } else if summary
                .pending_rename
                .as_ref()
                .is_some_and(|new| *new != summary.name)
            {
                let waits = gettext("Still called “{name}” in other tools until it shuts down");
                format!("{title}\n{}", waits.replace("{name}", &summary.name))
            } else {
                format!("{title} ({})", summary.name)
            });
        imp.rename.set_visible(connection.capabilities().rename);
        imp.os_row.set_subtitle(&vm.os_name());
        imp.agent_row
            .set_visible(connection.capabilities().guest_agent);
        imp.agent_row.set_subtitle(&if summary.agent_connected {
            gettext("Connected")
        } else {
            gettext("Not connected")
        });
        imp.snapshot_row
            .set_visible(connection.capabilities().snapshots.is_some());
        let current = vm.current_snapshot().map(|snapshot| snapshot.title);
        imp.snapshot_row
            .set_subtitle(&match (current, vm.snapshots()) {
                (Some(title), _) => title,
                (None, Some(_)) => gettext("None"),
                (None, None) => "…".into(),
            });
        imp.provider_row.set_subtitle(&connection.provider_name());

        let has_news = provider.is_some_and(|provider| provider.has_outside_changes(&summary));
        imp.outside_dot.set_visible(has_news);
        let rows = provider.map_or_else(Vec::new, |provider| provider.hardware(&summary));
        self.update_hardware(rows);
    }

    /// Not every change by another program has an event, such as those from a
    /// terminal that the user comes back from.
    fn refresh(&self) {
        let Some(vm) = self.imp().vm.get() else {
            return;
        };
        vm.read_snapshots();
        let provider = vm.connection().and_then(|host| host.provider_id());
        if let Some(ui) = provider.and_then(providers::ui) {
            ui.refresh_devices(vm);
        }
    }

    fn edit_settings(&self, page: &str) {
        let Some(vm) = self.imp().vm.get() else {
            return;
        };
        let provider = vm.connection().and_then(|host| host.provider_id());
        if let Some(ui) = provider.and_then(providers::ui) {
            ui.edit_settings(self.upcast_ref(), vm, Some(page));
        }
    }

    fn update_hardware(&self, new: Vec<HardwareRow>) {
        let imp = self.imp();
        let mut current = imp.hardware_rows.borrow_mut();
        if current.0 == new {
            return;
        }
        for row in current.1.drain(..) {
            imp.hardware.remove(&row);
        }
        for hardware in &new {
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&hardware.title)
                .subtitle(&hardware.summary)
                .activatable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name(hardware.icon));
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.connect_activated(glib::clone!(
                #[weak(rename_to = details)]
                self,
                #[strong(rename_to = page)]
                hardware.page,
                move |_| details.edit_settings(&page)
            ));
            imp.hardware.add(&row);
            current.1.push(row);
        }
        imp.hardware.set_visible(!new.is_empty());
        current.0 = new;
    }
}

fn pill(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["pill-label"])
        .build()
}
