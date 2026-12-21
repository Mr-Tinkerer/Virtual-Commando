// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::subclass::prelude::*;
use gtk::{CompositeTemplate, gio, glib, prelude::*};

use crate::{application::VcApplication, config, settings};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/window.ui")]
    pub struct VcWindow {
        #[template_child]
        pub settings_banner: TemplateChild<adw::Banner>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcWindow {
        const NAME: &'static str = "VcWindow";
        type Type = super::VcWindow;
        type ParentType = adw::ApplicationWindow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcWindow {
        fn constructed(&self) {
            self.parent_constructed();
            let settings = gio::Settings::new(config::APP_ID);
            let window = self.obj();
            settings
                .bind("window-width", &*window, "default-width")
                .build();
            settings
                .bind("window-height", &*window, "default-height")
                .build();
            settings
                .bind("window-maximized", &*window, "maximized")
                .build();

            if settings::settings_will_be_lost() {
                tracing::warn!(
                    "GSettings has no permanent storage, so settings will be lost on exit"
                );
                self.settings_banner.set_revealed(true);
            }
        }
    }

    impl WidgetImpl for VcWindow {}
    impl WindowImpl for VcWindow {}
    impl ApplicationWindowImpl for VcWindow {}
    impl AdwApplicationWindowImpl for VcWindow {}
}

glib::wrapper! {
    pub struct VcWindow(ObjectSubclass<imp::VcWindow>)
        @extends adw::ApplicationWindow, gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
            gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl VcWindow {
    pub fn new(app: &VcApplication) -> Self {
        glib::Object::builder().property("application", app).build()
    }
}
