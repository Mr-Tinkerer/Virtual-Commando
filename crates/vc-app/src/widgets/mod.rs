// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Small building blocks used by several pages.

mod action_tile;
mod address_row;
mod autostart_group;
mod host_card;
mod job_row;
mod jobs_card;
mod meter;
mod notes_group;
mod os_tile;
mod power_buttons;
pub mod table;
mod vm_card;
mod xml_view;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, glib, prelude::*};

pub use action_tile::VcActionTile;
pub use address_row::{INTERVAL as ADDRESS_INTERVAL, VcAddressRow, address_title};
pub use autostart_group::VcAutostartGroup;
pub use host_card::VcHostCard;
pub use job_row::VcJobRow;
pub use jobs_card::VcJobsCard;
pub use meter::VcMeter;
pub use notes_group::VcNotesGroup;
pub use os_tile::VcOsTile;
pub use power_buttons::PowerButtons;
pub use vm_card::VcVmCard;
pub use xml_view::{VcXmlView, XmlStatus, check_schema};

use crate::library::Status;

/// Call it again from time to time, because without a number between 0 and 1,
/// this only shows that something happens.
pub fn show_progress(bar: &gtk::ProgressBar, progress: Option<f64>) {
    if let Some(fraction) = progress {
        bar.set_fraction(fraction);
        let percent = format!("{:.0} %", (fraction * 100.0).floor());
        bar.set_text(Some(&percent));
    } else {
        bar.pulse();
        bar.set_text(Some(""));
    }
}

/// Runs `read` whenever `widget` appears on the screen, and again and again
/// while it stays there. For things that have no events. Called once, right
/// after the widget was created.
pub fn while_mapped<W: IsA<gtk::Widget>>(widget: &W, every: Duration, read: impl Fn(&W) + 'static) {
    let read = Rc::new(read);
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    widget.connect_map(glib::clone!(
        #[strong]
        timer,
        move |widget| {
            read(widget);
            let (weak, read) = (widget.downgrade(), Rc::clone(&read));
            let id = glib::timeout_add_local(every, move || {
                if let Some(widget) = weak.upgrade() {
                    read(&widget);
                }
                glib::ControlFlow::Continue
            });
            if let Some(old) = timer.replace(Some(id)) {
                old.remove();
            }
        }
    ));
    widget.connect_unmap(move |_| {
        if let Some(timer) = timer.take() {
            timer.remove();
        }
    });
}

/// Whether the user can see a part of it: it is not scrolled away, and the
/// window is not hidden.
pub fn is_on_screen(widget: &impl IsA<gtk::Widget>) -> bool {
    let is_hidden = widget
        .root()
        .and_downcast::<gtk::Window>()
        .is_none_or(|window| window.is_suspended());
    if is_hidden || !widget.is_mapped() {
        return false;
    }
    let Some(window) = widget.ancestor(gtk::ScrolledWindow::static_type()) else {
        return true;
    };
    let Some(bounds) = widget.compute_bounds(&window) else {
        return false;
    };
    let (width, height) = (window.width() as f32, window.height() as f32);
    let visible = gtk::graphene::Rect::new(0.0, 0.0, width, height);
    visible.intersection(&bounds).is_some()
}

/// Lets a dropdown of texts cut off the chosen one where it has no room. By
/// default, it is always as wide as that text. Its list still shows all of it.
/// Called once, right after the widget was created.
pub fn let_text_shrink(dropdown: &gtk::DropDown) {
    dropdown.set_list_factory(dropdown.factory().as_ref());
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
        let label = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .xalign(0.0)
            .build();
        item.set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
        let text = item.item().and_downcast::<gtk::StringObject>();
        let label = item.child().and_downcast::<gtk::Label>();
        if let (Some(text), Some(label)) = (text, label) {
            label.set_label(&text.string());
        }
    });
    dropdown.set_factory(Some(&factory));
}

/// Colors a dot or pill.
pub fn set_status_class(widget: &impl IsA<gtk::Widget>, status: Status) {
    set_dot_class(widget, status.css_class());
}

/// `class` is one of `Status::CSS_CLASSES`.
pub fn set_dot_class(widget: &impl IsA<gtk::Widget>, class: &str) {
    for old in Status::CSS_CLASSES {
        widget.remove_css_class(old);
    }
    widget.add_css_class(class);
}

/// The status dot for tabs, which only take icons.
pub fn status_icon(status: Status) -> gdk::Texture {
    const SIZE: usize = 32;
    let (color, hollow) = match status {
        Status::Running => ([0x2e, 0xc2, 0x7e], false),
        Status::Paused | Status::Asleep | Status::ShuttingDown => ([0xe5, 0xa5, 0x0a], false),
        Status::Suspended => ([0x35, 0x84, 0xe4], false),
        Status::Crashed | Status::Preserved => ([0xe0, 0x1b, 0x24], false),
        Status::Off | Status::Unknown => ([0x90, 0x90, 0x90], true),
    };
    let center = (SIZE as f64 - 1.0) / 2.0;
    let radius = SIZE as f64 * 0.3;
    let mut pixels = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let distance = (x as f64 - center).hypot(y as f64 - center);
            let mut alpha = (radius - distance + 0.5).clamp(0.0, 1.0);
            if hollow {
                alpha *= (distance - radius + 4.5).clamp(0.0, 1.0);
            }
            pixels.extend(color);
            pixels.push((alpha * 255.0) as u8);
        }
    }
    gdk::MemoryTexture::new(
        SIZE as i32,
        SIZE as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(pixels),
        SIZE * 4,
    )
    .upcast()
}
