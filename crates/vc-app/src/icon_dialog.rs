// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Picks the icon of a VM (doc 03, section 3.4).

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use virtual_commando_core::AppMetadata;

use crate::library::VcVm;
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;
use crate::{errors, os_logos, vm_icon};

/// Of a logo in the dialog, in pixels.
const LOGO_SIZE: i32 = 32;

pub fn ask(view: &VcMainView, vm: &VcVm) {
    let current = vm.with(|vm| vm.icon.clone());
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_start(18)
        .margin_end(18)
        .margin_top(6)
        .margin_bottom(18)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&content)
        .build();
    let toolbar = adw::ToolbarView::builder().content(&scroller).build();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder()
        .title(gettext("Change Icon"))
        .content_width(400)
        .child(&toolbar)
        .build();
    let pick = |button: &gtk::Button, icon: Option<String>| {
        button.connect_clicked(glib::clone!(
            #[weak]
            view,
            #[strong]
            vm,
            #[weak]
            dialog,
            move |_| {
                dialog.close();
                set(
                    &view,
                    &vm,
                    icon.clone(),
                    icon.as_deref().unwrap_or("detected"),
                );
            }
        ));
    };

    let first = vm.display_name().chars().next();
    let letter = first.map(|c| c.to_uppercase().to_string());
    let letter = gtk::Label::builder()
        .label(letter.unwrap_or_default())
        .css_classes(["title-3"])
        .build();
    let bundled = vm_icon::BUNDLED.iter().map(|(stored, icon)| {
        let image = gtk::Image::builder()
            .icon_name(*icon)
            .pixel_size(24)
            .build();
        (*stored, name(stored), image.upcast::<gtk::Widget>())
    });
    let choices = [(
        vm_icon::LETTER,
        gettext("First letter"),
        letter.upcast::<gtk::Widget>(),
    )];
    let add = |grid: &gtk::FlowBox, stored: &str, name: &str, child: &gtk::Widget| {
        let button = gtk::Button::builder()
            .child(child)
            .tooltip_text(name)
            .width_request(52)
            .height_request(52)
            .build();
        button.update_property(&[gtk::accessible::Property::Label(name)]);
        button.add_css_class(if current.as_deref() == Some(stored) {
            "suggested-action"
        } else {
            "flat"
        });
        pick(&button, Some(stored.into()));
        grid.append(&button);
    };
    let grid = new_grid();
    for (stored, name, child) in choices.into_iter().chain(bundled) {
        add(&grid, stored, &name, &child);
    }
    content.append(&grid);

    let logos = os_logos::logos();
    let (there, _) = logos.sorted();
    if !there.is_empty() {
        let heading = gtk::Label::builder()
            .label(gettext("Operating Systems"))
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        content.append(&heading);
        let grid = new_grid();
        for logo in there {
            let paintable = logos.paintable(logo, LOGO_SIZE, view.scale_factor());
            let image = gtk::Image::builder()
                .pixel_size(LOGO_SIZE)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .css_classes(["logo"])
                .build();
            image.set_paintable(paintable.as_ref());
            if logo.is_dark {
                image.add_css_class("on-light");
            }
            add(
                &grid,
                &vm_icon::of_logo(logo),
                logo.title,
                image.upcast_ref(),
            );
        }
        content.append(&grid);
    }

    let buttons = gtk::Box::builder().spacing(12).homogeneous(true).build();
    let detected = gtk::Button::with_mnemonic(&gettext("Use _Detected Icon"));
    detected.set_sensitive(current.is_some());
    pick(&detected, None);
    buttons.append(&detected);
    let choose = gtk::Button::with_mnemonic(&gettext("Choose _Image…"));
    choose.connect_clicked(glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        #[weak]
        dialog,
        move |_| {
            let vm = vm.clone();
            steps::spawn(async move {
                let Some(file) = choose_file(&view).await else {
                    return;
                };
                dialog.close();
                match vm_icon::read_image(&file).await {
                    Ok(icon) => set(&view, &vm, Some(icon), "own image"),
                    Err(error) => {
                        tracing::warn!("could not read an image: {error}");
                        view.show_toast(&gettext("This file is not an image that works here"));
                    }
                }
            });
        }
    ));
    buttons.append(&choose);
    buttons.set_margin_start(18);
    buttons.set_margin_end(18);
    buttons.set_margin_top(12);
    buttons.set_margin_bottom(18);
    toolbar.add_bottom_bar(&buttons);
    dialog.present(Some(view));
}

fn new_grid() -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(4)
        .max_children_per_line(6)
        .row_spacing(6)
        .column_spacing(6)
        .build()
}

/// For the tooltip and for screen readers.
fn name(stored: &str) -> String {
    match stored {
        "computer" => gettext("Computer"),
        "server" => gettext("Server"),
        "network" => gettext("Network"),
        "terminal" => gettext("Terminal"),
        "window" => gettext("Window"),
        "web" => gettext("Web"),
        "mail" => gettext("Mail"),
        "folder" => gettext("Folder"),
        "disk" => gettext("Disk"),
        "security" => gettext("Security"),
        "games" => gettext("Games"),
        "music" => gettext("Music"),
        "video" => gettext("Video"),
        "tools" => gettext("Tools"),
        "science" => gettext("Science"),
        "star" => gettext("Star"),
        other => other.into(),
    }
}

async fn choose_file(view: &VcMainView) -> Option<gio::File> {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&gettext("Images")));
    filter.add_mime_type("image/png");
    filter.add_mime_type("image/svg+xml");
    filter.add_mime_type("image/jpeg");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Choose an Image"))
        .filters(&filters)
        .build();
    let window = view.root().and_downcast::<gtk::Window>();
    dialog.open_future(window.as_ref()).await.ok()
}

/// `name` is for the log.
fn set(view: &VcMainView, vm: &VcVm, icon: Option<String>, name: &str) {
    let Some(provider) = vm.connection().and_then(|connection| connection.provider()) else {
        return;
    };
    let step = Step::new("vm.change-icon", N_("Change the icon"));
    let step = step.vm(vm).target(name).start();
    let _step = step.enter();
    let work = provider.set_app_metadata(&vm.id(), AppMetadata::Icon(icon));
    steps::spawn(glib::clone!(
        #[weak]
        view,
        async move {
            if let Err(error) = work.await {
                errors::show_with_heading(&view, &gettext("Could Not Change the Icon"), &error);
            }
        }
    ));
}
