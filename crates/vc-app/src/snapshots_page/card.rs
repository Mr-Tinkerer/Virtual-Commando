// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use gettextrs::gettext;
use gtk::{gdk, prelude::*};
use virtual_commando_core::Snapshot;

use super::{icon, short_date};

/// One snapshot in the tree.
pub struct SnapshotCard {
    pub widget: gtk::Box,
    picture: gtk::Picture,
    icon: gtk::Image,
    name: gtk::Label,
    date: gtk::Label,
    snapshot: Snapshot,
}

impl SnapshotCard {
    pub fn new(snapshot: &Snapshot) -> Self {
        let widget = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .focusable(true)
            .overflow(gtk::Overflow::Hidden)
            .accessible_role(gtk::AccessibleRole::Button)
            .css_classes(["card", "snapshot-card"])
            .build();
        let screen = gtk::Overlay::builder()
            .vexpand(true)
            .css_classes(["vm-screen"])
            .build();
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .visible(false)
            .build();
        let icon = gtk::Image::builder()
            .pixel_size(32)
            .css_classes(["dimmed"])
            .build();
        screen.set_child(Some(&icon));
        screen.add_overlay(&picture);
        widget.append(&screen);
        let label = |class: &str| {
            gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes([class])
                .build()
        };
        let (name, date) = (label("caption-heading"), label("caption"));
        date.add_css_class("dimmed");
        let texts = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_start(10)
            .margin_end(10)
            .margin_top(6)
            .margin_bottom(8)
            .build();
        texts.append(&name);
        texts.append(&date);
        widget.append(&texts);
        // The whole name, if it is cut off.
        name.set_has_tooltip(true);
        name.connect_query_tooltip(|name, _, _, _, tooltip| {
            tooltip.set_text(Some(&name.label()));
            name.layout().is_ellipsized()
        });
        let mut card = Self {
            widget,
            picture,
            icon,
            name,
            date,
            snapshot: snapshot.clone(),
        };
        card.update(snapshot);
        card
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn is_of(&self, snapshot: &Snapshot) -> bool {
        self.snapshot.name == snapshot.name && self.snapshot.created == snapshot.created
    }

    pub fn update(&mut self, snapshot: &Snapshot) {
        self.snapshot = snapshot.clone();
        let date = short_date(snapshot);
        self.name.set_label(&snapshot.title);
        self.date.set_label(&date);
        self.icon.set_icon_name(Some(icon(snapshot)));
        let text = if snapshot.is_current {
            gettext("{name}, {date}, the virtual machine is based on it")
        } else {
            gettext("{name}, {date}")
        };
        let text = text.replace("{date}", &date);
        let text = text.replace("{name}", &snapshot.title);
        self.widget
            .update_property(&[gtk::accessible::Property::Label(&text)]);
    }

    pub fn set_picture(&self, picture: Option<&gdk::Texture>) {
        self.picture.set_paintable(picture);
        self.picture.set_visible(picture.is_some());
    }

    pub fn set_selected(&self, is_selected: bool) {
        let state = gtk::accessible::State::Selected(Some(is_selected));
        self.widget.update_state(&[state]);
        if is_selected {
            self.widget.add_css_class("selected");
        } else {
            self.widget.remove_css_class("selected");
        }
    }
}
