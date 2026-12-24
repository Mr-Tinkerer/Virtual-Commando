// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The window around the main view.
//!
//! libadwaita's window always draws its own title bar, but only it can show
//! dialogs inside. So for the "Use system title bar" setting, it stops drawing
//! one, and asks the desktop to. Desktops that never draw one, such as GNOME on
//! Wayland, get a plain bar above the view instead.

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::main_view::VcMainView;
use crate::settings;

const TITLE: &str = "Virtual Commando";

pub fn new(app: &gtk::Application, view: &VcMainView) -> gtk::Window {
    let layout = adw::ToolbarView::builder().content(view).build();
    layout.add_top_bar(&adw::HeaderBar::new());
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(TITLE)
        .content(&layout)
        .build();
    window.set_size_request(360, 294);
    let settings = settings::app();
    for (key, property) in [
        ("window-width", "default-width"),
        ("window-height", "default-height"),
        ("window-maximized", "maximized"),
    ] {
        settings.bind(key, &window, property).build();
    }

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
            layout.set_reveal_top_bars(is_wanted && !is_drawn);
            view.set_window_buttons(!is_wanted);
        }
    );
    update_title_bar();
    // GTK tells the desktop about its own title bar when it is shown.
    window.connect_realize(glib::clone!(
        #[strong]
        update_title_bar,
        move |_| update_title_bar()
    ));
    settings.connect_changed(Some("system-title-bar"), move |_, key| {
        settings::effect(key, "title bar switched", &update_title_bar);
    });

    window.connect_close_request(glib::clone!(
        #[weak]
        view,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |window| view.ask_before_closing(window.upcast_ref()).into()
    ));

    view.add_actions_to(&window);
    view.update_header();
    window.upcast()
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
