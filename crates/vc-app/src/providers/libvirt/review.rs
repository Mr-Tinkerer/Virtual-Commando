// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The list of the changes that wait, which the settings of VMs and networks
//! show behind "Review".

use gettextrs::gettext;
use gtk::{glib, prelude::*};

/// The changes of one device or page.
pub struct Part {
    pub title: String,
    /// Shows its page.
    pub go: Option<Box<dyn Fn()>>,
    pub lines: Vec<Line>,
}

pub struct Line {
    pub label: String,
    /// See `values`.
    pub values: String,
    pub undo: Box<dyn Fn()>,
}

/// Such as "20 GiB → 30 GiB".
pub fn values(old: &str, new: &str) -> String {
    let or_none = |text: &str| {
        if text.is_empty() {
            gettext("Not set")
        } else {
            text.to_owned()
        }
    };
    if old.is_empty() && new.is_empty() {
        String::new()
    } else {
        format!("{} → {}", or_none(old), or_none(new))
    }
}

pub fn popover(title: &str, parts: Vec<Part>, undo_all: impl Fn() + 'static) -> gtk::Popover {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    let popover = gtk::Popover::new();
    content.append(&label(title, &["heading"]));
    for part in parts {
        let header = gtk::Box::builder().spacing(6).margin_top(6).build();
        let title = label(&part.title, &["caption-heading", "dimmed"]);
        title.set_hexpand(true);
        header.append(&title);
        if let Some(show) = part.go {
            let go = gtk::Button::builder()
                .icon_name("go-next-symbolic")
                .tooltip_text(gettext("Go to {device}").replace("{device}", &part.title))
                .css_classes(["flat", "circular"])
                .build();
            go.connect_clicked(glib::clone!(
                #[weak]
                popover,
                move |_| {
                    popover.popdown();
                    show();
                }
            ));
            header.append(&go);
        }
        content.append(&header);
        for line in part.lines {
            content.append(&line_widget(line));
        }
    }
    let all = gtk::Button::builder()
        .label(gettext("_Undo All"))
        .use_underline(true)
        .halign(gtk::Align::End)
        .margin_top(6)
        .build();
    all.connect_clicked(glib::clone!(
        #[weak]
        popover,
        move |_| {
            popover.popdown();
            undo_all();
        }
    ));
    content.append(&all);
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(460)
        .width_request(340)
        .child(&content)
        .build();
    popover.set_child(Some(&scrolled));
    popover
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(40)
        .css_classes(classes)
        .build()
}

/// The label over the values, with a button that takes the change back.
fn line_widget(line: Line) -> gtk::Box {
    let row = gtk::Box::builder().spacing(6).build();
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .build();
    texts.append(&label(&line.label, &[]));
    if !line.values.is_empty() {
        texts.append(&label(&line.values, &["caption", "dimmed"]));
    }
    row.append(&texts);
    let button = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(gettext("Undo “{change}”").replace("{change}", &line.label))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .build();
    let undo = line.undo;
    button.connect_clicked(move |_| undo());
    row.append(&button);
    row
}
