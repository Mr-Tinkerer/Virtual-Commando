// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What all consoles have in common: their state, the size of the picture and
//! capturing the keyboard (doc 04, section 7.1).

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gtk::glib::subclass::Signal;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use virtual_commando_core::{ConsoleSource, VcError};

use crate::combo::{ModifierTracker, modifiers_of};
use crate::layout::{Placement, Scaling};
use crate::{KeyCombo, keys, typing};

/// Guests look for new keys only every few milliseconds, firmware even less.
const KEYS_HELD: Duration = Duration::from_millis(60);
/// QEMU keeps only a few keys that the guest did not read yet.
const TYPING_PAUSE: Duration = Duration::from_millis(12);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ConsoleState {
    /// Never opened, or closed by the app.
    #[default]
    Closed,
    Connecting,
    Connected,
    /// The VM ended the connection. There is an error if that was not in order.
    Disconnected(Option<VcError>),
}

/// What the console and the guest can do right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConsoleFeatures {
    /// The guest's agent for the display is running.
    pub agent: bool,
    pub clipboard: bool,
    pub audio: bool,
    pub usb_redirect: bool,
    pub file_drag_drop: bool,
    pub smartcard: bool,
    pub resize_guest: bool,
    pub multi_monitor: bool,
}

/// How the keyboard is given to the VM and taken back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureSettings {
    pub on_click: bool,
    /// Only captures, so that the guest can use it too. If there is no
    /// `toggle`, it also releases.
    pub capture: Option<KeyCombo>,
    pub toggle: Option<KeyCombo>,
    /// Whether Alt+Tab and the like go to the guest.
    pub system_shortcuts: bool,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            on_click: true,
            capture: KeyCombo::parse("<Control>g"),
            toggle: KeyCombo::parse("<Control><Alt>"),
            system_shortcuts: true,
        }
    }
}

impl CaptureSettings {
    /// There always is one, or the user would be stuck.
    pub fn release(&self) -> KeyCombo {
        self.toggle.or(self.capture).unwrap_or(KeyCombo {
            modifiers: gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK,
            key: None,
        })
    }
}

mod imp {
    use std::sync::OnceLock;

    use super::*;

    #[derive(Default)]
    pub struct ConsoleView {
        pub(super) state: RefCell<ConsoleState>,
        pub(super) features: Cell<ConsoleFeatures>,
        pub(super) guest_size: Cell<(u32, u32)>,
        pub(super) scaling: Cell<Scaling>,
        pub(super) resizes_guest: Cell<bool>,
        pub(super) capture: RefCell<CaptureSettings>,
        /// Shortcuts of the app that work even while the input is captured.
        pub(super) reserved: RefCell<Vec<KeyCombo>>,
        pub(super) is_grabbed: Cell<bool>,
        /// The window lost the focus, and capturing goes on when it is back.
        pub(super) is_suspended: Cell<bool>,
        /// The keys that the guest believes are held down.
        pub(super) pressed: RefCell<Vec<u32>>,
        pub(super) modifiers: RefCell<ModifierTracker>,
        /// Counts what was typed for the user, so that a new text or closing
        /// the console stops the one before.
        pub(super) typing: Cell<u32>,
    }

    /// The functions that each console has to bring.
    #[repr(C)]
    pub struct ConsoleViewClass {
        parent_class: gtk::ffi::GtkWidgetClass,
        pub(super) open: fn(&super::ConsoleView, ConsoleSource),
        pub(super) close: fn(&super::ConsoleView),
        pub(super) key: fn(&super::ConsoleView, u32, bool),
        pub(super) grab_changed: fn(&super::ConsoleView, bool),
        pub(super) layout_changed: fn(&super::ConsoleView),
        pub(super) screenshot: fn(&super::ConsoleView) -> Option<gdk::Texture>,
    }

    // SAFETY: the struct is `repr(C)` and starts with the class of the parent.
    // `class_init` below fills in the functions before any instance exists.
    #[allow(unsafe_code)]
    unsafe impl ClassStruct for ConsoleViewClass {
        type Type = ConsoleView;
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ConsoleView {
        const NAME: &'static str = "VcConsoleView";
        const ABSTRACT: bool = true;
        type Type = super::ConsoleView;
        type ParentType = gtk::Widget;
        type Class = ConsoleViewClass;

        fn class_init(class: &mut Self::Class) {
            class.open = |_, _| {};
            class.close = |_| {};
            class.key = |_, _, _| {};
            class.grab_changed = |_, _| {};
            class.layout_changed = |_| {};
            class.screenshot = |_| None;
        }
    }

    impl ObjectImpl for ConsoleView {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    // The state, the guest's size or the features.
                    Signal::builder("changed").build(),
                    Signal::builder("grab-changed").build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            let view = self.obj();
            view.set_focusable(true);
            view.set_hexpand(true);
            view.set_vexpand(true);
            view.set_overflow(gtk::Overflow::Hidden);
            let focus = gtk::EventControllerFocus::new();
            focus.connect_enter(glib::clone!(
                #[weak]
                view,
                move |_| {
                    if view.imp().is_suspended.take() {
                        view.grab_input();
                    }
                }
            ));
            focus.connect_leave(glib::clone!(
                #[weak]
                view,
                move |_| view.imp().focus_left()
            ));
            view.add_controller(focus);
            view.connect_scale_factor_notify(|view| view.queue_resize());
        }
    }

    impl WidgetImpl for ConsoleView {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            // The app puts the console into a scrolled window, which gives it
            // more space than it has when it asks for it.
            let size = if self.scaling.get() == Scaling::OneToOne {
                let (width, height) = self.guest_size.get();
                let pixels = match orientation {
                    gtk::Orientation::Horizontal => width,
                    _ => height,
                };
                (f64::from(pixels) / self.obj().pixel_scale()).ceil() as i32
            } else {
                0
            };
            (size, size, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            let view = self.obj();
            (view.class().as_ref().layout_changed)(&view);
        }

        fn unmap(&self) {
            self.is_suspended.set(false);
            self.obj().release_input();
            self.parent_unmap();
        }
    }

    impl ConsoleView {
        fn focus_left(&self) {
            self.modifiers.borrow_mut().reset();
            let view = self.obj();
            if !self.is_grabbed.get() {
                return;
            }
            view.release_input();
            // GTK sets the new focus only after this.
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                view,
                move || {
                    let Some(root) = view.root() else { return };
                    let is_active = root
                        .downcast_ref::<gtk::Window>()
                        .is_some_and(|window| window.is_active());
                    let in_popover = root
                        .focus()
                        .is_some_and(|focus| focus.ancestor(gtk::Popover::static_type()).is_some());
                    let has_it_again = view.imp().is_grabbed.get();
                    if (!is_active || in_popover) && view.is_mapped() && !has_it_again {
                        view.imp().is_suspended.set(true);
                        view.emit_by_name::<()>("grab-changed", &[]);
                    }
                }
            ));
        }
    }
}

glib::wrapper! {
    /// The screen of a VM. It cannot be created: use one of its subclasses,
    /// such as `SpiceConsole`.
    pub struct ConsoleView(ObjectSubclass<imp::ConsoleView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// What a console has to do.
pub trait ConsoleViewImpl:
    WidgetImpl + ObjectSubclass<Type: IsA<ConsoleView> + IsA<gtk::Widget>>
{
    fn open(&self, source: ConsoleSource);
    /// Must also work if it never was open.
    fn close(&self);
    /// By its Linux key code.
    fn key(&self, key: u32, is_pressed: bool);
    fn grab_changed(&self, is_grabbed: bool);
    /// The space or the settings for it are different.
    fn layout_changed(&self);
    fn screenshot(&self) -> Option<gdk::Texture>;
}

fn imp<T: ConsoleViewImpl>(view: &ConsoleView) -> &T {
    let view = view
        .downcast_ref::<T::Type>()
        .expect("a console of this class");
    T::from_obj(view)
}

// SAFETY: it sets the functions for `T` and leaves the rest to the parents.
#[allow(unsafe_code)]
unsafe impl<T: ConsoleViewImpl> IsSubclassable<T> for ConsoleView {
    fn class_init(class: &mut glib::Class<Self>) {
        Self::parent_class_init::<T>(class);
        let class = class.as_mut();
        class.open = |view, source| imp::<T>(view).open(source);
        class.close = |view| imp::<T>(view).close();
        class.key = |view, key, is_pressed| imp::<T>(view).key(key, is_pressed);
        class.grab_changed = |view, is_grabbed| imp::<T>(view).grab_changed(is_grabbed);
        class.layout_changed = |view| imp::<T>(view).layout_changed();
        class.screenshot = |view| imp::<T>(view).screenshot();
    }
}

impl ConsoleView {
    /// Shows this VM instead of the one before. The last picture stays until
    /// there is a new one.
    pub fn open(&self, source: ConsoleSource) {
        self.close();
        self.set_state(ConsoleState::Connecting);
        (self.class().as_ref().open)(self, source);
    }

    /// The last picture stays.
    pub fn close(&self) {
        self.stop_input();
        (self.class().as_ref().close)(self);
        self.set_features(ConsoleFeatures::default());
        self.set_state(ConsoleState::Closed);
    }

    pub fn state(&self) -> ConsoleState {
        self.imp().state.borrow().clone()
    }

    pub fn is_connected(&self) -> bool {
        *self.imp().state.borrow() == ConsoleState::Connected
    }

    pub fn features(&self) -> ConsoleFeatures {
        self.imp().features.get()
    }

    /// In pixels. 0 before the first picture.
    pub fn guest_size(&self) -> (u32, u32) {
        self.imp().guest_size.get()
    }

    pub fn screenshot(&self) -> Option<gdk::Texture> {
        (self.class().as_ref().screenshot)(self)
    }

    /// The state, the guest's size or the features changed.
    pub fn connect_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "changed",
            false,
            glib::closure_local!(move |view: &Self| f(view)),
        )
    }

    pub fn connect_grab_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "grab-changed",
            false,
            glib::closure_local!(move |view: &Self| f(view)),
        )
    }

    pub fn scaling(&self) -> Scaling {
        self.imp().scaling.get()
    }

    pub fn set_scaling(&self, scaling: Scaling) {
        self.imp().scaling.set(scaling);
        self.queue_resize();
        (self.class().as_ref().layout_changed)(self);
    }

    pub fn resizes_guest(&self) -> bool {
        self.imp().resizes_guest.get()
    }

    /// Asks the guest to make its screen as large as the console. That only
    /// makes sense with `Scaling::Fit` and works with `resize_guest`.
    pub fn set_resizes_guest(&self, resizes: bool) {
        self.imp().resizes_guest.set(resizes);
        (self.class().as_ref().layout_changed)(self);
    }

    pub fn capture_settings(&self) -> CaptureSettings {
        self.imp().capture.borrow().clone()
    }

    pub fn set_capture_settings(&self, settings: CaptureSettings) {
        self.imp().capture.replace(settings);
    }

    /// The app gets these shortcuts even while the input is captured.
    pub fn set_reserved_shortcuts(&self, shortcuts: Vec<KeyCombo>) {
        self.imp().reserved.replace(shortcuts);
    }

    pub fn is_grabbed(&self) -> bool {
        self.imp().is_grabbed.get()
    }

    /// Gives the keyboard to the VM.
    pub fn grab_input(&self) {
        let imp = self.imp();
        if !self.is_connected() || !self.is_mapped() || imp.is_grabbed.replace(true) {
            return;
        }
        imp.is_suspended.set(false);
        self.grab_focus();
        if imp.capture.borrow().system_shortcuts
            && let Some(toplevel) = self.toplevel()
        {
            toplevel.inhibit_system_shortcuts(gdk::Event::NONE);
        }
        (self.class().as_ref().grab_changed)(self, true);
        self.emit_by_name::<()>("grab-changed", &[]);
    }

    pub fn release_input(&self) {
        let imp = self.imp();
        if !imp.is_grabbed.replace(false) {
            return;
        }
        self.release_keys();
        if let Some(toplevel) = self.toplevel() {
            toplevel.restore_system_shortcuts();
        }
        (self.class().as_ref().grab_changed)(self, false);
        self.emit_by_name::<()>("grab-changed", &[]);
    }

    /// The window has to call this for all of its keys, before it handles them
    /// itself. While the input is captured, they all belong to the VM.
    pub fn handle_key(
        &self,
        is_pressed: bool,
        key: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
    ) -> glib::Propagation {
        let imp = self.imp();
        if !self.is_connected() || !self.is_mapped() {
            return glib::Propagation::Proceed;
        }
        let settings = self.capture_settings();
        let modifiers = modifiers_of(state);
        let code = keys::from_gtk(keycode);
        if is_pressed {
            if modifiers.is_empty() {
                // Another widget may have got the last releases.
                imp.modifiers.borrow_mut().reset();
            }
            imp.modifiers.borrow_mut().press(keycode, key);
            let is_combo = |combo: Option<KeyCombo>| {
                combo.is_some_and(|combo| combo.is_pressed(key, modifiers))
            };
            if self.is_grabbed() {
                if is_combo(Some(settings.release())) {
                    self.release_input();
                    return glib::Propagation::Stop;
                }
                let reserved = imp.reserved.borrow();
                if reserved.iter().any(|combo| is_combo(Some(*combo))) {
                    return glib::Propagation::Proceed;
                }
                drop(reserved);
                self.key(code, true);
                return glib::Propagation::Stop;
            }
            if is_combo(settings.capture) || is_combo(settings.toggle) {
                self.grab_input();
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }

        let combo = imp.modifiers.borrow_mut().release(keycode);
        let was_grabbed = self.is_grabbed();
        // Also if it was pressed before the input was released.
        if imp.pressed.borrow().contains(&code) {
            self.key(code, false);
        }
        if combo.is_some() {
            if was_grabbed && combo == Some(settings.release()) {
                self.release_input();
            } else if !was_grabbed && (combo == settings.toggle || combo == settings.capture) {
                self.grab_input();
            }
        }
        if was_grabbed {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    }

    /// Presses all of these keys together and releases them again.
    pub fn send_keys(&self, keys: &[u32]) {
        if !self.is_connected() {
            return;
        }
        self.release_keys();
        for key in keys {
            self.key(*key, true);
        }
        let mut keys = keys.to_vec();
        keys.reverse();
        glib::timeout_add_local_once(
            KEYS_HELD,
            glib::clone!(
                #[weak(rename_to = view)]
                self,
                move || {
                    for key in keys {
                        view.key(key, false);
                    }
                }
            ),
        );
    }

    /// Types a text as if the VM had the same keyboard layout as this
    /// computer. Returns how many characters that has no keys for.
    pub fn type_text(&self, text: &str) -> usize {
        if !self.is_connected() {
            return 0;
        }
        self.release_keys();
        let (strokes, missing) = typing::strokes(&self.display(), text);
        let typing = self.stop_typing();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = view)]
            self,
            async move {
                for stroke in strokes {
                    if view.imp().typing.get() != typing || !view.is_connected() {
                        break;
                    }
                    for key in &stroke {
                        view.key(*key, true);
                    }
                    glib::timeout_future(TYPING_PAUSE).await;
                    for key in stroke.iter().rev() {
                        view.key(*key, false);
                    }
                    glib::timeout_future(TYPING_PAUSE).await;
                }
            }
        ));
        missing
    }

    /// Returns the number that belongs to the next text.
    fn stop_typing(&self) -> u32 {
        let typing = &self.imp().typing;
        typing.set(typing.get().wrapping_add(1));
        typing.get()
    }

    fn key(&self, key: u32, is_pressed: bool) {
        let mut pressed = self.imp().pressed.borrow_mut();
        let was_pressed = pressed.contains(&key);
        if is_pressed && !was_pressed {
            pressed.push(key);
        } else if !is_pressed {
            if !was_pressed {
                return;
            }
            pressed.retain(|pressed| *pressed != key);
        }
        drop(pressed);
        (self.class().as_ref().key)(self, key, is_pressed);
    }

    /// Many desktops move or resize a window when it is clicked while one of
    /// these keys is held.
    pub(crate) fn holds_window_key(&self) -> bool {
        self.imp().pressed.borrow().iter().any(keys::moves_windows)
    }

    fn release_keys(&self) {
        let pressed = self.imp().pressed.borrow().clone();
        for key in pressed.into_iter().rev() {
            self.key(key, false);
        }
    }

    fn stop_input(&self) {
        self.stop_typing();
        self.imp().is_suspended.set(false);
        self.release_input();
        self.imp().pressed.borrow_mut().clear();
    }

    fn toplevel(&self) -> Option<gdk::Toplevel> {
        self.root()?.surface()?.downcast().ok()
    }

    /// The number of the monitor's pixels in one unit of GTK. It can be a
    /// fraction, unlike `scale_factor`.
    pub(crate) fn pixel_scale(&self) -> f64 {
        self.native()
            .and_then(|native| native.surface())
            .map_or(1.0, |surface| surface.scale())
    }

    /// Moves it by less than a pixel, so that it starts on one. With a
    /// fractional scale, widgets can start between two, and all of the picture
    /// would be blurred.
    pub(crate) fn on_whole_pixels(&self, area: graphene::Rect) -> graphene::Rect {
        let Some(native) = self.native() else {
            return area;
        };
        let start = graphene::Point::new(area.x(), area.y());
        let Some(point) = self.compute_point(&native, &start) else {
            return area;
        };
        let scale = self.pixel_scale();
        let (x, y) = native.surface_transform();
        let shift = |point: f32, origin: f64| {
            let pixels = (f64::from(point) + origin) * scale;
            ((pixels.round() - pixels) / scale) as f32
        };
        area.offset_r(shift(point.x(), x), shift(point.y(), y))
    }

    pub(crate) fn placement(&self) -> Option<Placement> {
        Placement::new(
            (self.width(), self.height()),
            self.guest_size(),
            self.pixel_scale(),
            self.scaling(),
        )
    }

    /// Where the guest's screen is inside the widget.
    pub(crate) fn picture_area(&self) -> Option<graphene::Rect> {
        self.placement().map(|place| {
            graphene::Rect::new(
                place.x as f32,
                place.y as f32,
                place.width as f32,
                place.height as f32,
            )
        })
    }

    /// The user clicked into the picture.
    pub(crate) fn clicked(&self) {
        self.imp().modifiers.borrow_mut().spoil();
        self.grab_focus();
        if self.imp().capture.borrow().on_click {
            self.grab_input();
        }
    }

    pub(crate) fn set_state(&self, state: ConsoleState) {
        if *self.imp().state.borrow() == state {
            return;
        }
        if state != ConsoleState::Connected {
            self.stop_input();
        }
        self.imp().state.replace(state);
        self.emit_by_name::<()>("changed", &[]);
    }

    pub(crate) fn set_features(&self, features: ConsoleFeatures) {
        if self.imp().features.replace(features) != features {
            (self.class().as_ref().layout_changed)(self);
            self.emit_by_name::<()>("changed", &[]);
        }
    }

    pub(crate) fn set_guest_size(&self, width: u32, height: u32) {
        if self.imp().guest_size.replace((width, height)) != (width, height) {
            self.queue_resize();
            self.emit_by_name::<()>("changed", &[]);
        }
    }
}
