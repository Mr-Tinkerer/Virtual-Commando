// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The windows around the main view and around detached tabs.
//!
//! libadwaita's window always draws its own title bar, but only it can show
//! dialogs inside. So for the "Use system title bar" setting, it stops drawing
//! one, and asks the desktop to. Desktops that never draw one, such as GNOME on
//! Wayland, get a plain bar above the view instead.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::logging::steps::{N_, Step};
use crate::main_view::VcMainView;
use crate::settings;

const TITLE: &str = "Virtual Commando";

/// The main window.
pub fn new(app: &gtk::Application, view: &VcMainView) -> gtk::Window {
    let window = around(app, view);
    let settings = settings::app();
    for (key, property) in [
        ("window-width", "default-width"),
        ("window-height", "default-height"),
        ("window-maximized", "maximized"),
    ] {
        settings.bind(key, &window, property).build();
    }
    window.connect_close_request(glib::clone!(
        #[weak]
        view,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |window| {
            let asks = view.asks_about_changes() || view.ask_before_closing(window.upcast_ref());
            asks.into()
        }
    ));
    window.upcast()
}

/// A window for detached tabs.
pub fn new_detached(
    app: &gtk::Application,
    view: &VcMainView,
    (width, height): (i32, i32),
) -> gtk::Window {
    let window = around(app, view);
    window.set_default_size(width.max(640), height.max(480));
    window.connect_close_request(glib::clone!(
        #[weak]
        view,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |window| {
            let step = Step::new("app.close-window", N_("Close the window of a tab"));
            step.run(|| {
                let asks = view.asks_about_notes(Some(window.clone().upcast()));
                if !asks {
                    tracing::info!("window closed");
                }
                asks.into()
            })
        }
    ));
    window.upcast()
}

/// What both have in common.
fn around(app: &gtk::Application, view: &VcMainView) -> adw::ApplicationWindow {
    let layout = adw::ToolbarView::builder().content(view).build();
    layout.add_top_bar(&adw::HeaderBar::new());
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(TITLE)
        .content(&layout)
        .build();
    window.set_size_request(360, 294);

    let own_class = drawn_by_gtk(&window).unwrap_or("csd");
    let update_title_bar = glib::clone!(
        #[weak]
        window,
        #[weak]
        layout,
        #[weak]
        view,
        move || {
            let is_wanted = settings::app().boolean("system-title-bar");
            let is_drawn = is_wanted && desktop_draws_title_bars();
            set_drawn_by_desktop(&window, own_class, is_drawn);
            let has_bar = is_wanted && !is_drawn && !view.is_fullscreen();
            layout.set_reveal_top_bars(has_bar);
            view.set_window_buttons(!is_wanted);
        }
    );
    update_title_bar();
    // GTK tells the desktop about its own title bar when it is shown.
    window.connect_fullscreened_notify(glib::clone!(
        #[weak]
        view,
        #[strong]
        update_title_bar,
        move |window| {
            if !window.is_fullscreen() {
                view.leave_fullscreen();
            }
            update_title_bar();
        }
    ));
    window.connect_realize(glib::clone!(
        #[strong]
        update_title_bar,
        move |_| update_title_bar()
    ));
    let title_bar = settings::app().connect_changed(Some("system-title-bar"), move |_, key| {
        settings::effect(key, "title bar switched", &update_title_bar);
    });
    // Its `destroy` signal waits until nobody holds the window any more.
    let handlers = Rc::new(Cell::new(None));
    let removed = app.connect_window_removed(glib::clone!(
        #[weak]
        view,
        #[weak]
        window,
        #[strong]
        handlers,
        move |app, removed| {
            if *removed == window
                && let Some((title_bar, removed)) = handlers.take()
            {
                settings::app().disconnect(title_bar);
                app.disconnect(removed);
                view.window_closed();
            }
        }
    ));
    handlers.set(Some((title_bar, removed)));

    // Another window gets the release of Ctrl then.
    window.connect_is_active_notify(glib::clone!(
        #[weak]
        view,
        move |_| view.end_walk()
    ));
    window.add_controller(console_keys(&window, view));

    view.add_actions_to(&window);
    view.update_header();
    window
}

/// Hands all keys to the console before anything else sees them, because they
/// belong to the VM while it has the input. Then comes Ctrl+Tab, before the
/// tab view sees it.
fn console_keys(window: &adw::ApplicationWindow, view: &VcMainView) -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let is_for_console = |window: &adw::ApplicationWindow| {
        let focus = gtk::prelude::GtkWindowExt::focus(window);
        let in_popover =
            focus.is_some_and(|focus| focus.ancestor(gtk::Popover::static_type()).is_some());
        window.visible_dialog().is_none() && !in_popover
    };
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        window,
        #[weak]
        view,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, code, state| {
            if !is_for_console(&window) {
                return glib::Propagation::Proceed;
            }
            // The VM of a tab on the way must not get the next Ctrl+Tab.
            if !view.is_walking() && view.handle_key(true, key, code, state).is_stop() {
                return glib::Propagation::Stop;
            }
            view.handle_tab_key(key, state)
        }
    ));
    keys.connect_key_released(glib::clone!(
        #[weak]
        window,
        #[weak]
        view,
        move |_, key, code, state| {
            if matches!(key, gdk::Key::Control_L | gdk::Key::Control_R) {
                view.end_walk();
            }
            if is_for_console(&window) {
                let _ = view.handle_key(false, key, code, state);
            }
        }
    ));
    keys
}

/// GTK only adds a title bar to a plain window where the desktop does not.
fn desktop_draws_title_bars() -> bool {
    let window = gtk::Window::new();
    WidgetExt::realize(&window);
    let is_drawn = drawn_by_gtk(&window).is_none();
    window.destroy();
    is_drawn
}

/// The style class of a window with a title bar, border and shadow by GTK.
fn drawn_by_gtk(window: &impl IsA<gtk::Widget>) -> Option<&'static str> {
    let mut classes = ["csd", "solid-csd"].into_iter();
    classes.find(|class| window.has_css_class(class))
}

/// Lets the desktop draw all that is around the window, or GTK, which marks
/// that with `own_class`.
fn set_drawn_by_desktop(window: &adw::ApplicationWindow, own_class: &str, is_drawn: bool) {
    // Without this, GTK makes room for its shadow.
    window.set_decorated(!is_drawn);
    if !is_drawn {
        window.add_css_class(own_class);
        return;
    }
    window.remove_css_class(own_class);
    if let Some(toplevel) = window.surface().and_downcast::<gdk::Toplevel>() {
        toplevel.set_decorated(true);
    }
}
