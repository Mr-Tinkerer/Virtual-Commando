// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::OnceCell;
use std::rc::Rc;

use adw::subclass::prelude::*;
use gtk::{gio, glib, prelude::*};
use virtual_commando_core::{ProviderRegistry, Uri};

use crate::library::Library;
use crate::main_view::VcMainView;
use crate::{config, look, providers, settings, shortcuts, window};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcApplication {
        /// Created with the first window, and kept until the app quits.
        pub(super) view: OnceCell<VcMainView>,
    }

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
            look::use_own_icons();
            let app = self.obj();
            app.add_action_entries([gio::ActionEntry::builder("quit")
                .activate(|app: &super::VcApplication, _, _| app.quit_from_windows())
                .build()]);
            shortcuts::set_accelerators(&app);
            app.follow_settings();
            tracing::info!("Virtual Commando {} started", config::VERSION);
        }

        /// Also runs when the app is launched again while already open.
        fn activate(&self) {
            self.parent_activate();
            let app = self.obj();
            let window = app.active_window().unwrap_or_else(|| {
                let view = self.view.get_or_init(|| VcMainView::new(library()));
                let window = window::new(&app, view);
                view.start();
                window
            });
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

    fn follow_settings(&self) {
        let settings = settings::app();
        let apply_style = |settings: &gio::Settings| {
            let scheme = match settings.string("style").as_str() {
                "light" => adw::ColorScheme::ForceLight,
                "dark" => adw::ColorScheme::ForceDark,
                _ => adw::ColorScheme::Default,
            };
            adw::StyleManager::default().set_color_scheme(scheme);
        };
        apply_style(&settings);
        settings.connect_changed(Some("style"), move |settings, _| apply_style(settings));
        settings.connect_changed(
            Some("system-title-bar"),
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |_, _| app.replace_window()
            ),
        );
    }

    /// The kind of title bar of a window cannot change.
    fn replace_window(&self) {
        let (Some(view), Some(old)) = (self.imp().view.get(), self.active_window()) else {
            return;
        };
        // Keep the open tabs and connections.
        window::release_view(&old);
        window::new(self, view).present();
        old.destroy();
    }

    /// Closes each window instead of quitting outright, so they save their state.
    fn quit_from_windows(&self) {
        for window in self.windows() {
            window.close();
        }
    }
}

/// The saved connections, not opened yet.
fn library() -> Rc<Library> {
    let mut registry = ProviderRegistry::new();
    providers::register(&mut registry);
    let library = Library::new(registry);
    for uri in settings::app().strv("connections") {
        match Uri::parse(&uri) {
            Ok(uri) => {
                library.add(uri);
            }
            Err(error) => tracing::warn!("Skipping a saved connection: {error}"),
        }
    }
    Rc::new(library)
}
