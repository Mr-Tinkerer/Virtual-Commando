// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{Cell, OnceCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use adw::subclass::prelude::*;
use gtk::{gio, glib, prelude::*};
use virtual_commando_core::{ProviderRegistry, Uri};

use crate::library::Library;
use crate::logging::steps::{N_, Step};
use crate::main_view::VcMainView;
use crate::preferences::VcPreferences;
use crate::{config, logging, look, providers, settings, shortcuts, window};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcApplication {
        /// Created with the first window, and kept until the app quits.
        pub(super) view: OnceCell<VcMainView>,
        /// `None` if the user did it.
        pub(super) ended_by: Cell<Option<&'static str>>,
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
            // Only now, because a second launch ends before this.
            let unclean = logging::open();
            log_start();
            look::use_own_icons();
            let app = self.obj();
            app.add_action_entries([gio::ActionEntry::builder("quit")
                .activate(|app: &super::VcApplication, _, _| {
                    let step = Step::new("app.quit", N_("Quit"));
                    step.run(|| app.quit_from_windows());
                })
                .build()]);
            shortcuts::set_accelerators(&app);
            app.follow_settings();
            app.follow_signals();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                app,
                async move {
                    let Ok(Some(last)) = unclean.recv().await else {
                        return;
                    };
                    let log = last.path.file_name().map(|name| name.to_string_lossy());
                    tracing::warn!(
                        target: "virtual_commando::app",
                        log = log.as_deref(),
                        last_entry = last.last_entry.map(tracing::field::display),
                        "the last session did not end properly"
                    );
                    if let Some(view) = app.imp().view.get() {
                        view.tell_of_unclean_end(last.path);
                    }
                }
            ));
        }

        /// Also runs when the app is launched again while already open.
        fn activate(&self) {
            self.parent_activate();
            let app = self.obj();
            let window = self.view.get().and_then(VcMainView::window);
            let window = window.unwrap_or_else(|| {
                let view = self.view.get_or_init(|| VcMainView::new(library()));
                let window = window::new(app.upcast_ref(), view);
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

    /// What ended the app.
    pub fn ended_by(&self) -> &'static str {
        self.imp().ended_by.get().unwrap_or("user")
    }

    /// Logging out sends one of these. Without this, the app would end at once,
    /// which looks like a crash. If the compositor goes away first, GTK ends the
    /// app, and `logging` writes the last line.
    fn follow_signals(&self) {
        for (number, name) in [(1, "SIGHUP"), (2, "SIGINT"), (15, "SIGTERM")] {
            let app = self.downgrade();
            glib_unix::unix_signal_add_local(number, move || {
                if let Some(app) = app.upgrade() {
                    app.imp().ended_by.set(Some(name));
                    // Nobody can answer a question now.
                    if let Some(window) = app.main_window() {
                        window.destroy();
                    }
                    app.quit();
                }
                glib::ControlFlow::Continue
            });
        }
    }

    fn follow_settings(&self) {
        let settings = settings::app();
        // Before the others, because they add to its steps.
        settings::log_changes(glib::clone!(
            #[weak(rename_to = app)]
            self,
            #[upgrade_or]
            false,
            move || {
                let window = app.active_window().and_downcast::<adw::ApplicationWindow>();
                let dialog = window.and_then(|window| {
                    adw::prelude::AdwApplicationWindowExt::visible_dialog(&window)
                });
                dialog.is_some_and(|dialog| dialog.is::<VcPreferences>())
            }
        ));
        let apply_style = |settings: &gio::Settings| {
            let scheme = match settings.string("style").as_str() {
                "light" => adw::ColorScheme::ForceLight,
                "dark" => adw::ColorScheme::ForceDark,
                _ => adw::ColorScheme::Default,
            };
            adw::StyleManager::default().set_color_scheme(scheme);
        };
        apply_style(&settings);
        settings.connect_changed(Some("style"), move |settings, key| {
            settings::effect(key, "style switched", || apply_style(settings));
        });
        let apply_detail = |settings: &gio::Settings| {
            let is_on = settings.boolean("detailed-logging");
            logging::log().is_detailed.store(is_on, Ordering::Relaxed);
        };
        apply_detail(&settings);
        settings.connect_changed(Some("detailed-logging"), move |settings, _| {
            apply_detail(settings);
        });
    }

    fn main_window(&self) -> Option<gtk::Window> {
        self.imp().view.get()?.window()
    }

    /// Closes the main window instead of quitting outright, so that it saves
    /// its state. The others close with it.
    fn quit_from_windows(&self) {
        if let Some(window) = self.main_window() {
            window.close();
        }
    }
}

/// What a bug can depend on.
fn log_start() {
    let of = |key| std::env::var(key).unwrap_or_default();
    let session = gtk::gdk::Display::default();
    let session = session.map(|display| {
        // "GdkWaylandDisplay"
        let name = display.type_().name();
        let name = name.strip_prefix("Gdk").unwrap_or(name);
        name.strip_suffix("Display").unwrap_or(name)
    });
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    tracing::info!(
        target: "virtual_commando::app",
        version = config::VERSION,
        // Finds the crash report of the system.
        pid = std::process::id(),
        system = glib::os_info("PRETTY_NAME").map(String::from),
        kernel = kernel.trim(),
        desktop = of("XDG_CURRENT_DESKTOP"),
        session,
        gtk = version([gtk::major_version(), gtk::minor_version(), gtk::micro_version()]),
        libadwaita = version([adw::major_version(), adw::minor_version(), adw::micro_version()]),
        language = glib::language_names().first().map(|name| name.as_str()),
        "started"
    );
}

fn version(numbers: [u32; 3]) -> String {
    numbers.map(|number| number.to_string()).join(".")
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
