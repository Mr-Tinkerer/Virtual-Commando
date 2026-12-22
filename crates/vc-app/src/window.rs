// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The window around the main view.
//!
//! libadwaita's window always draws its own title bar. For the "Use system
//! title bar" setting, the same view goes into a plain GTK window, which lets
//! the desktop draw one if it can.

use adw::prelude::*;

use crate::application::VcApplication;
use crate::main_view::VcMainView;
use crate::settings;

const TITLE: &str = "Virtual Commando";

pub fn new(app: &VcApplication, view: &VcMainView) -> gtk::Window {
    let uses_system_title_bar = settings::app().boolean("system-title-bar");
    view.set_window_buttons(!uses_system_title_bar);
    let window: gtk::ApplicationWindow = if uses_system_title_bar {
        gtk::ApplicationWindow::builder()
            .application(app)
            .title(TITLE)
            .child(view)
            .build()
    } else {
        adw::ApplicationWindow::builder()
            .application(app)
            .title(TITLE)
            .content(view)
            .build()
            .upcast()
    };
    window.set_size_request(360, 294);
    for (key, property) in [
        ("window-width", "default-width"),
        ("window-height", "default-height"),
        ("window-maximized", "maximized"),
    ] {
        settings::app().bind(key, &window, property).build();
    }
    view.add_actions_to(&window);
    view.update_header();
    window.upcast()
}

/// Lets the view move to another window.
pub fn release_view(window: &gtk::Window) {
    match window.downcast_ref::<adw::ApplicationWindow>() {
        Some(window) => window.set_content(gtk::Widget::NONE),
        None => window.set_child(gtk::Widget::NONE),
    }
}
