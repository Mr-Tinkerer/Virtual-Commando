// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::subclass::prelude::*;
use gtk::{gio, glib, prelude::*};

use crate::{config, window::VcWindow};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcApplication;

    #[glib::object_subclass]
    impl ObjectSubclass for VcApplication {
        const NAME: &'static str = "VcApplication";
        type Type = super::VcApplication;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for VcApplication {}

    impl ApplicationImpl for VcApplication {
        fn startup(&self) {
            self.parent_startup();
            let app = self.obj();
            app.add_action_entries([gio::ActionEntry::builder("quit")
                .activate(|app: &super::VcApplication, _, _| app.quit_from_windows())
                .build()]);
            app.set_accels_for_action("app.quit", &["<Control>q"]);
            tracing::info!("Virtual Commando {} started", config::VERSION);
        }

        /// Also runs when the app is launched again while already open.
        fn activate(&self) {
            self.parent_activate();
            let app = self.obj();
            let window = app
                .active_window()
                .unwrap_or_else(|| VcWindow::new(&app).upcast());
            window.present();
        }
    }

    impl GtkApplicationImpl for VcApplication {}
    impl AdwApplicationImpl for VcApplication {}
}

glib::wrapper! {
    pub struct VcApplication(ObjectSubclass<imp::VcApplication>)
        @extends adw::Application, gtk::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl VcApplication {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("application-id", config::APP_ID)
            .property("resource-base-path", config::RESOURCE_BASE_PATH)
            .property("version", config::VERSION)
            .build()
    }

    /// Closes each window instead of quitting outright, so they save their state.
    fn quit_from_windows(&self) {
        for window in self.windows() {
            window.close();
        }
    }
}
