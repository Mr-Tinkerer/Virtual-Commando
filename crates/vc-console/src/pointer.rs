// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The mouse, which is the same for all consoles until something has to be sent
//! to the guest (doc 04, section 7.3).

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::{gdk, glib, graphene};

use crate::pointer_lock::{LockKind, PointerLock};
use crate::view::ConsoleView;

/// How far a touchpad scrolls for one step of a mouse wheel.
const SCROLL_STEP: f64 = 40.0;

/// SPICE has the same numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left = 1,
    Middle,
    Right,
    Up,
    Down,
    Side,
    Extra,
}

impl Button {
    const ALL: [Self; 7] = [
        Self::Left,
        Self::Middle,
        Self::Right,
        Self::Up,
        Self::Down,
        Self::Side,
        Self::Extra,
    ];

    fn mask(self) -> i32 {
        1 << (self as i32 - 1)
    }
}

/// How the guest's own mouse pointer looks.
pub struct Shape {
    pub texture: gdk::Texture,
    pub hotspot: (i32, i32),
}

#[derive(Default)]
pub struct Pointer {
    shape: RefCell<Option<Shape>>,
    is_hidden: Cell<bool>,
    at: Cell<(i32, i32)>,
    /// The guest takes positions and not only motions.
    is_absolute: Cell<bool>,
    lock: RefCell<Option<(LockKind, PointerLock)>>,
    /// The rest of a motion that was less than a pixel.
    motion_rest: Cell<(f64, f64)>,
    buttons: Cell<i32>,
    scrolled: Cell<f64>,
}

impl Pointer {
    /// The buttons that are held down, with a bit for each.
    pub fn buttons(&self) -> i32 {
        self.buttons.get()
    }

    /// Forgets what belongs to one connection.
    pub fn reset(&self) {
        self.lock.take();
        self.buttons.set(0);
        self.shape.take();
        self.is_hidden.set(false);
        self.is_absolute.set(false);
    }
}

/// A console that gives the mouse to its guest.
pub trait PointerView:
    IsA<ConsoleView> + IsA<gtk::Widget> + glib::clone::Downgrade<Weak = glib::WeakRef<Self>>
{
    fn pointer(&self) -> &Pointer;

    /// The pointer is at this pixel of the guest. Only if it is absolute.
    fn send_position(&self, x: i32, y: i32);

    fn send_motion(&self, x: i32, y: i32);

    /// `Pointer::buttons` has the change already.
    fn send_button(&self, button: Button, is_pressed: bool);

    fn set_absolute(&self, is_absolute: bool) {
        self.pointer().is_absolute.set(is_absolute);
        self.update_lock();
        self.queue_draw();
    }

    /// `None` is the usual arrow.
    fn set_shape(&self, shape: Option<Shape>) {
        self.pointer().shape.replace(shape);
        self.set_pointer_hidden(false);
    }

    fn set_pointer_hidden(&self, is_hidden: bool) {
        self.pointer().is_hidden.set(is_hidden);
        self.update_cursor();
        self.queue_draw();
    }

    /// Where the guest has it.
    fn set_pointer_at(&self, x: i32, y: i32) {
        self.pointer().at.set((x, y));
        self.pointer().is_hidden.set(false);
        self.queue_draw();
    }

    fn move_to(&self, x: f64, y: f64) {
        let view = self.upcast_ref::<ConsoleView>();
        if view.is_connected()
            && self.pointer().is_absolute.get()
            && let Some(place) = view.placement()
        {
            let (x, y) = place.to_guest(x, y);
            self.send_position(x, y);
        }
    }

    fn move_by(&self, x: f64, y: f64) {
        let rest = &self.pointer().motion_rest;
        let (x, y) = (x + rest.get().0, y + rest.get().1);
        rest.set((x.fract(), y.fract()));
        let (x, y) = (x.trunc() as i32, y.trunc() as i32);
        if (x, y) != (0, 0) && self.upcast_ref::<ConsoleView>().is_connected() {
            self.send_motion(x, y);
        }
    }

    fn press(&self, button: Button, is_pressed: bool) {
        if !self.upcast_ref::<ConsoleView>().is_connected() {
            return;
        }
        let held = &self.pointer().buttons;
        let was_pressed = held.get() & button.mask() != 0;
        if is_pressed {
            held.set(held.get() | button.mask());
        } else if was_pressed {
            held.set(held.get() & !button.mask());
        } else {
            return;
        }
        self.send_button(button, is_pressed);
    }

    fn release_buttons(&self) {
        for button in Button::ALL {
            self.press(button, false);
        }
    }

    /// An absolute pointer works without locking it.
    fn takes_pointer(&self) -> bool {
        let view = self.upcast_ref::<ConsoleView>();
        view.is_connected() && (self.pointer().is_absolute.get() || view.is_mouse_locked())
    }

    /// Holds the pointer if the guest only understands motions.
    fn update_lock(&self) {
        let view = self.upcast_ref::<ConsoleView>();
        let pointer = self.pointer();
        // Without a lock, it only is one while the desktop could move the
        // window with the mouse.
        let takes_drags = || {
            view.is_grabbed() && view.capture_settings().system_shortcuts && view.holds_window_key()
        };
        // The hold starts when the pointer comes in, and only ends with the
        // capture or when the compositor ends it.
        let is_held = pointer
            .lock
            .borrow()
            .as_ref()
            .is_some_and(|(_, lock)| lock.is_held());
        let is_away = !view.has_pointer() && !is_held && PointerLock::needs_pointer(view);
        let needed = if is_away {
            None
        } else if view.is_mouse_locked() && !pointer.is_absolute.get() {
            view.visible_area().map(LockKind::Locked)
        } else if view.is_mouse_locked() || takes_drags() {
            view.visible_area().map(LockKind::Confined)
        } else {
            None
        };
        let is_right = match (needed, &*pointer.lock.borrow()) {
            (Some(LockKind::Locked(_)), Some((LockKind::Locked(_), lock)))
                if lock.follows_view() =>
            {
                true
            }
            (needed, current) => needed == current.as_ref().map(|(kind, _)| *kind),
        };
        if is_right {
            return;
        }
        // A window can only have one at a time.
        pointer.lock.take();
        if let Some(kind) = needed {
            let lock = PointerLock::new(
                view,
                kind,
                glib::clone!(
                    #[weak(rename_to = view)]
                    self,
                    move |x, y| view.move_by(x, y)
                ),
                glib::clone!(
                    #[weak(rename_to = view)]
                    self,
                    move || view.update_lock()
                ),
            );
            if lock.is_none() && matches!(kind, LockKind::Locked(_)) {
                tracing::warn!("This display cannot lock the pointer");
            }
            pointer.lock.replace(lock.map(|lock| (kind, lock)));
        }
        self.update_cursor();
    }

    /// Gives the pointer of the desktop the shape of the guest's.
    fn update_cursor(&self) {
        let view = self.upcast_ref::<ConsoleView>();
        let pointer = self.pointer();
        let cursor = if !view.is_connected() {
            None
        } else if !pointer.is_absolute.get() {
            view.is_mouse_locked().then(no_cursor).flatten()
        } else if pointer.is_hidden.get() {
            no_cursor()
        } else {
            pointer
                .shape
                .borrow()
                .as_ref()
                .and_then(|shape| cursor_of(shape, view.pixel_scale()))
        };
        view.set_cursor(cursor.as_ref());
    }

    /// Draws it over the guest's picture, which starts at `origin`. With an
    /// absolute pointer, the desktop does that.
    fn draw_pointer(&self, snapshot: &gtk::Snapshot, origin: (f32, f32), factor: f32) {
        let pointer = self.pointer();
        if let Some(shape) = &*pointer.shape.borrow()
            && !pointer.is_absolute.get()
            && !pointer.is_hidden.get()
            && self.upcast_ref::<ConsoleView>().is_connected()
        {
            let at = pointer.at.get();
            let area = graphene::Rect::new(
                origin.0 + (at.0 - shape.hotspot.0) as f32 * factor,
                origin.1 + (at.1 - shape.hotspot.1) as f32 * factor,
                shape.texture.width() as f32 * factor,
                shape.texture.height() as f32 * factor,
            );
            snapshot.append_texture(&shape.texture, &area);
        }
    }

    /// Has to be called once for a new console.
    fn add_pointer_controllers(&self) {
        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, x, y| view.move_to(x, y)
        ));
        motion.connect_motion(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, x, y| view.move_to(x, y)
        ));
        self.add_controller(motion);

        // A gesture would give up when the pointer moves too far.
        let buttons = gtk::EventControllerLegacy::new();
        buttons.connect_event(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| view.button_event(event)
        ));
        self.add_controller(buttons);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |scroll, _, y| {
                if !view.takes_pointer() {
                    return glib::Propagation::Proceed;
                }
                let steps = match scroll.unit() {
                    gdk::ScrollUnit::Surface => y / SCROLL_STEP,
                    _ => y,
                };
                view.scroll(steps);
                glib::Propagation::Stop
            }
        ));
        self.add_controller(scroll);
    }

    fn button_event(&self, event: &gdk::Event) -> glib::Propagation {
        let is_pressed = match event.event_type() {
            gdk::EventType::ButtonPress => true,
            gdk::EventType::ButtonRelease => false,
            _ => return glib::Propagation::Proceed,
        };
        let button = event
            .downcast_ref::<gdk::ButtonEvent>()
            .map(|event| event.button());
        let button = match button {
            Some(1) => Button::Left,
            Some(2) => Button::Middle,
            Some(3) => Button::Right,
            Some(8) => Button::Side,
            Some(9) => Button::Extra,
            _ => return glib::Propagation::Proceed,
        };
        let view = self.upcast_ref::<ConsoleView>();
        if !view.is_connected() {
            return glib::Propagation::Proceed;
        }
        let had_pointer = self.takes_pointer();
        if is_pressed {
            view.clicked();
        }
        // The click that locks a pointer without a position means nothing
        // to the guest.
        if had_pointer {
            self.press(button, is_pressed);
        }
        glib::Propagation::Stop
    }

    fn scroll(&self, steps: f64) {
        let scrolled = &self.pointer().scrolled;
        let mut total = scrolled.get() + steps;
        // Changing the direction must not have to undo the rest first.
        if scrolled.get() * steps < 0.0 {
            total = steps;
        }
        while total.abs() >= 1.0 {
            let button = if total < 0.0 {
                Button::Up
            } else {
                Button::Down
            };
            self.press(button, true);
            self.press(button, false);
            total -= total.signum();
        }
        scrolled.set(total);
    }
}

fn no_cursor() -> Option<gdk::Cursor> {
    gdk::Cursor::from_name("none", None)
}

/// The guest's pointer has the size that it has on the guest's screen.
fn cursor_of(shape: &Shape, scale: f64) -> Option<gdk::Cursor> {
    let (x, y) = shape.hotspot;
    let fallback = gdk::Cursor::from_name("default", None);
    if scale == 1.0 {
        let cursor = gdk::Cursor::from_texture(&shape.texture, x, y, fallback.as_ref());
        return Some(cursor);
    }
    let texture = shape.texture.clone();
    gdk::Cursor::from_callback(
        move |_, _, scale, width, height, hotspot_x, hotspot_y| {
            let units = |pixels: i32| (f64::from(pixels) / scale).round() as i32;
            *width = units(texture.width()).max(1);
            *height = units(texture.height()).max(1);
            *hotspot_x = units(x);
            *hotspot_y = units(y);
            texture.clone()
        },
        fallback.as_ref(),
    )
}
