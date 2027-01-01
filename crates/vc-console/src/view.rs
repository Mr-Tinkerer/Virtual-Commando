// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What all consoles have in common: their state, the size of the picture and
//! capturing the keyboard (doc 04, section 7.1).

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gettextrs::gettext;
use gtk::glib::subclass::Signal;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use virtual_commando_core::{ConsoleLogin, ConsoleSource, ErrorDetail, ErrorKind, VcError};

use self::imp::Grab;
use crate::combo::{self, ModifierTracker, modifiers_of};
use crate::layout::{Placement, Scaling, whole_pixels};
use crate::{KeyCombo, keys, typing};

/// Guests look for new keys only every few milliseconds, firmware even less.
const KEYS_HELD: Duration = Duration::from_millis(60);
/// QEMU keeps only a few keys that the guest did not read yet.
const TYPING_PAUSE: Duration = Duration::from_millis(12);

/// Some guests stop working with less.
const SMALLEST_GUEST: (i32, i32) = (320, 200);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ConsoleState {
    /// Never opened, or closed by the app.
    #[default]
    Closed,
    Connecting,
    Connected,
    /// The display wants a password, and got none or a wrong one.
    NeedsPassword {
        /// It also wants the name of a user.
        user_name: bool,
    },
    /// The VM ended the connection. There is an error if that was not in order.
    Disconnected(Option<VcError>),
}

/// What the console and the guest can do right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConsoleFeatures {
    /// The guest's agent for the display is running.
    pub agent: bool,
    /// The guest knows where the pointer is, so it can follow the user's.
    pub free_pointer: bool,
    pub clipboard: bool,
    pub audio: bool,
    pub usb_redirect: bool,
    pub file_drag_drop: bool,
    pub smartcard: bool,
    pub resize_guest: bool,
    pub multi_monitor: bool,
}

/// How the input is given to the VM and taken back. Without that, the VM still
/// gets the mouse while it is over the console, and what the user types into
/// it, but nothing that belongs to the desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureSettings {
    /// Gives all input to the VM, or takes it back. There always is one, or
    /// the user would be stuck.
    pub capture: KeyCombo,
    /// Only keeps the mouse inside the console, or frees it.
    pub mouse_lock: Option<KeyCombo>,
    /// Whether Alt+Tab and the like go to the guest while it has all input.
    pub system_shortcuts: bool,
}

impl CaptureSettings {
    /// Ctrl+Alt.
    pub const CAPTURE: KeyCombo = KeyCombo {
        modifiers: gdk::ModifierType::CONTROL_MASK.union(gdk::ModifierType::ALT_MASK),
        key: None,
    };
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            capture: Self::CAPTURE,
            mouse_lock: KeyCombo::parse("<Control>g"),
            system_shortcuts: true,
        }
    }
}

mod imp {
    use std::sync::OnceLock;

    use super::*;

    #[derive(Default)]
    pub struct ConsoleView {
        pub(super) state: RefCell<ConsoleState>,
        pub(super) features: Cell<ConsoleFeatures>,
        /// For the next connection.
        pub(super) login: RefCell<Option<ConsoleLogin>>,
        pub(super) guest_size: Cell<(u32, u32)>,
        pub(super) scaling: Cell<Scaling>,
        pub(super) resizes_guest: Cell<bool>,
        pub(super) capture: RefCell<CaptureSettings>,
        /// Shortcuts of the app that work even while the input is captured.
        pub(super) reserved: RefCell<Vec<KeyCombo>>,
        pub(super) grab: Cell<Grab>,
        /// The window lost the focus, and capturing goes on when it is back.
        pub(super) suspended: Cell<Option<Grab>>,
        pub(super) has_pointer: Cell<bool>,
        pub(super) pointer: gtk::EventControllerMotion,
        /// What had the focus before the pointer came.
        pub(super) old_focus: glib::WeakRef<gtk::Widget>,
        /// The keys that the guest believes are held down.
        pub(super) pressed: RefCell<Vec<u32>>,
        pub(super) modifiers: RefCell<ModifierTracker>,
        /// Counts what was typed for the user, so that a new text or closing
        /// the console stops the one before.
        pub(super) typing: Cell<u32>,
        /// While a text is typed, Caps Lock is off in the guest. This says
        /// whether it gets turned on again after the text.
        pub(super) caps_lock_after: Cell<Option<bool>>,
    }

    /// What only the VM gets.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Grab {
        pub keyboard: bool,
        /// The pointer cannot leave the console.
        pub mouse: bool,
    }

    /// The functions that each console has to bring.
    #[repr(C)]
    pub struct ConsoleViewClass {
        parent_class: gtk::ffi::GtkWidgetClass,
        pub(super) open: fn(&super::ConsoleView, ConsoleSource),
        pub(super) close: fn(&super::ConsoleView),
        pub(super) key: fn(&super::ConsoleView, u32, bool),
        pub(super) has_caps_lock: fn(&super::ConsoleView) -> bool,
        pub(super) grab_changed: fn(&super::ConsoleView),
        pub(super) pointer_crossed: fn(&super::ConsoleView),
        pub(super) layout_changed: fn(&super::ConsoleView),
        pub(super) screenshot: fn(&super::ConsoleView) -> Option<gdk::Texture>,
        pub(super) show_picture: fn(&super::ConsoleView, Option<&gdk::Texture>),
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
            class.has_caps_lock = |_| false;
            class.grab_changed = |_| {};
            class.pointer_crossed = |_| {};
            class.layout_changed = |_| {};
            class.screenshot = |_| None;
            class.show_picture = |_, _| {};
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
                    if let Some(grab) = view.imp().suspended.take() {
                        view.set_grab(grab);
                    }
                }
            ));
            focus.connect_leave(glib::clone!(
                #[weak]
                view,
                move |_| view.imp().focus_left()
            ));
            view.add_controller(focus);
            let motion = &self.pointer;
            motion.connect_enter(glib::clone!(
                #[weak]
                view,
                move |_, _, _| view.pointer_came()
            ));
            // It can be there already when a menu closes.
            motion.connect_motion(glib::clone!(
                #[weak]
                view,
                move |_, _, _| view.pointer_came()
            ));
            motion.connect_leave(glib::clone!(
                #[weak]
                view,
                move |_| view.pointer_left()
            ));
            view.add_controller(motion.clone());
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
            self.obj().end_grab();
            self.has_pointer.set(false);
            self.old_focus.set(None);
            self.parent_unmap();
        }
    }

    impl ConsoleView {
        fn focus_left(&self) {
            self.modifiers.borrow_mut().reset();
            let view = self.obj();
            let grab = self.grab.get();
            view.end_grab();
            if grab == Grab::default() {
                return;
            }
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
                    let has_it_again = view.imp().grab.get() != Grab::default();
                    if (!is_active || in_popover) && view.is_mapped() && !has_it_again {
                        view.imp().suspended.set(Some(grab));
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
    /// Whether Caps Lock is on in the guest, which can differ from the desktop.
    fn has_caps_lock(&self) -> bool;
    /// See `is_grabbed` and `is_mouse_locked`.
    fn grab_changed(&self);
    /// See `has_pointer`.
    fn pointer_crossed(&self);
    /// The space or the settings for it are different.
    fn layout_changed(&self);
    fn screenshot(&self) -> Option<gdk::Texture>;
    /// See `show_picture` and `clear_picture`. The size is set already.
    fn show_picture(&self, picture: Option<&gdk::Texture>);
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
        class.has_caps_lock = |view| imp::<T>(view).has_caps_lock();
        class.grab_changed = |view| imp::<T>(view).grab_changed();
        class.pointer_crossed = |view| imp::<T>(view).pointer_crossed();
        class.layout_changed = |view| imp::<T>(view).layout_changed();
        class.screenshot = |view| imp::<T>(view).screenshot();
        class.show_picture = |view, picture| imp::<T>(view).show_picture(picture);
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

    /// Shows a picture from before, until there is a new one.
    pub fn show_picture(&self, picture: &gdk::Texture) {
        self.set_guest_size(picture.width() as u32, picture.height() as u32);
        (self.class().as_ref().show_picture)(self, Some(picture));
        self.queue_draw();
    }

    /// Leaves nothing but the background.
    pub fn clear_picture(&self) {
        self.set_guest_size(0, 0);
        (self.class().as_ref().show_picture)(self, None);
        self.queue_draw();
    }

    /// The password for the next `open`, if the display has one.
    pub fn set_login(&self, login: Option<ConsoleLogin>) {
        self.imp().login.replace(login);
    }

    pub(crate) fn login(&self) -> Option<ConsoleLogin> {
        self.imp().login.borrow().clone()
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

    /// Whether the VM has all input.
    pub fn is_grabbed(&self) -> bool {
        self.imp().grab.get().keyboard
    }

    /// Whether the pointer cannot leave the console.
    pub fn is_mouse_locked(&self) -> bool {
        self.imp().grab.get().mouse
    }

    /// Whether the pointer is over the console.
    pub(crate) fn has_pointer(&self) -> bool {
        self.imp().has_pointer.get()
    }

    /// Gives all input to the VM.
    pub fn grab_input(&self) {
        self.set_grab(Grab {
            keyboard: true,
            mouse: true,
        });
    }

    /// The VM still gets the mouse and the keyboard, but the desktop comes
    /// first.
    pub fn release_input(&self) {
        self.end_grab();
        if !self.imp().has_pointer.get() {
            self.give_focus_back();
        }
    }

    /// Leaves the focus alone, because it may be moving right now.
    fn end_grab(&self) {
        self.imp().suspended.take();
        self.release_keys();
        self.set_grab(Grab::default());
    }

    /// The keyboard follows the pointer, so that nobody has to click first.
    fn pointer_came(&self) {
        let imp = self.imp();
        if !imp.has_pointer.replace(true) {
            (self.class().as_ref().pointer_crossed)(self);
        }
        let Some(root) = self.root() else { return };
        let old = root.focus();
        let in_popover = old
            .as_ref()
            .is_some_and(|old| old.ancestor(gtk::Popover::static_type()).is_some());
        if in_popover || old.as_ref() == Some(self.upcast_ref()) {
            return;
        }
        imp.old_focus.set(old.as_ref());
        self.grab_focus();
    }

    fn pointer_left(&self) {
        let imp = self.imp();
        if imp.has_pointer.replace(false) {
            (self.class().as_ref().pointer_crossed)(self);
        }
        if imp.grab.get() == Grab::default() && imp.suspended.get().is_none() {
            self.give_focus_back();
        }
    }

    /// The app gets the keys again.
    fn give_focus_back(&self) {
        // GTK finds a new focus itself when a widget disappears.
        let Some(root) = self.root().filter(|_| self.is_mapped()) else {
            return;
        };
        let old = self.imp().old_focus.upgrade();
        self.imp().old_focus.set(None);
        if root.focus().as_ref() == Some(self.upcast_ref()) {
            let old = old.filter(|old| old.is_mapped() && old.root().as_ref() == Some(&root));
            root.set_focus(old.as_ref());
        }
    }

    /// Keeps the pointer inside the console, or frees it.
    pub fn lock_mouse(&self, is_locked: bool) {
        self.set_grab(Grab {
            mouse: is_locked,
            ..self.imp().grab.get()
        });
    }

    fn set_grab(&self, grab: Grab) {
        let imp = self.imp();
        let old = imp.grab.get();
        let is_possible = self.is_connected() && self.is_mapped();
        if grab == old || (grab != Grab::default() && !is_possible) {
            return;
        }
        imp.grab.set(grab);
        if grab != Grab::default() {
            imp.suspended.take();
            self.grab_focus();
        }
        if grab.keyboard != old.keyboard
            && let Some(toplevel) = self.toplevel()
        {
            if !grab.keyboard {
                toplevel.restore_system_shortcuts();
            } else if imp.capture.borrow().system_shortcuts {
                toplevel.inhibit_system_shortcuts(gdk::Event::NONE);
            }
        }
        (self.class().as_ref().grab_changed)(self);
        self.emit_by_name::<()>("grab-changed", &[]);
    }

    /// Returns whether `combo` is one of the shortcuts for capturing.
    fn run_shortcut(&self, is_combo: impl Fn(KeyCombo) -> bool) -> bool {
        let settings = self.capture_settings();
        if is_combo(settings.capture) {
            // Something has to free a mouse that a click locked.
            let is_stuck = self.is_mouse_locked() && settings.mouse_lock.is_none();
            if self.is_grabbed() || is_stuck {
                self.release_input();
            } else {
                self.grab_input();
            }
        } else if settings.mouse_lock.is_some_and(is_combo) {
            self.lock_mouse(!self.is_mouse_locked());
        } else {
            return false;
        }
        true
    }

    /// Whether the VM gets what the user types.
    pub fn has_keyboard(&self) -> bool {
        self.is_grabbed() || (self.has_focus() && self.imp().has_pointer.get())
    }

    /// Whether the VM gets a key that is pressed. Without capturing, Super
    /// stays with the desktop.
    fn takes_key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let held = modifiers | combo::modifier(key).unwrap_or(gdk::ModifierType::empty());
        let is_super = held.contains(gdk::ModifierType::SUPER_MASK);
        self.has_keyboard() && (self.is_grabbed() || !is_super)
    }

    /// The window has to call this for all of its keys, before it handles them
    /// itself, because the VM comes first.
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
        let modifiers = modifiers_of(state);
        let code = keys::from_gtk(keycode);
        if is_pressed {
            if modifiers.is_empty() {
                // Another widget may have got the last releases.
                imp.modifiers.borrow_mut().reset();
            }
            imp.modifiers.borrow_mut().press(keycode, key);
            let display = self.display();
            // What the key types comes first, if two shortcuts are on one key.
            if self.run_shortcut(|combo| combo.is_pressed(key, modifiers))
                || self.run_shortcut(|combo| {
                    combo.is_pressed_in_other_layout(&display, keycode, modifiers)
                })
            {
                return glib::Propagation::Stop;
            }
            let mut reserved = imp.reserved.borrow().clone().into_iter();
            if reserved
                .any(|combo| combo.is_pressed_in_any_layout(&display, key, keycode, modifiers))
                || !self.takes_key(key, modifiers)
            {
                return glib::Propagation::Proceed;
            }
            if code == keys::KEY_CAPSLOCK
                && let Some(is_on) = imp.caps_lock_after.get()
            {
                // It would change the rest of the text that is being typed.
                imp.caps_lock_after.set(Some(!is_on));
                return glib::Propagation::Stop;
            }
            self.key(code, true);
            return glib::Propagation::Stop;
        }

        let combo = imp.modifiers.borrow_mut().release(keycode);
        // Also if it was pressed before the input was released.
        let is_for_guest = imp.pressed.borrow().contains(&code);
        if is_for_guest {
            self.key(code, false);
        }
        if let Some(combo) = combo {
            self.run_shortcut(|shortcut| shortcut == combo);
        }
        if is_for_guest {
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

    /// Types a text as if the VM had the keyboard layout that is active on this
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
                let is_current = || view.imp().typing.get() == typing && view.is_connected();
                if !is_current() {
                    return;
                }
                let caps_lock_after = &view.imp().caps_lock_after;
                // If this text replaces another one, it is off already.
                if caps_lock_after.get().is_none() {
                    let is_on = (view.class().as_ref().has_caps_lock)(&view);
                    caps_lock_after.set(Some(is_on));
                    if is_on {
                        view.type_keys(&[keys::KEY_CAPSLOCK]).await;
                    }
                }
                for stroke in strokes {
                    if !is_current() {
                        return;
                    }
                    view.type_keys(&stroke).await;
                }
                if is_current() && caps_lock_after.take() == Some(true) {
                    view.type_keys(&[keys::KEY_CAPSLOCK]).await;
                }
            }
        ));
        missing
    }

    async fn type_keys(&self, keys: &[u32]) {
        for key in keys {
            self.key(*key, true);
        }
        glib::timeout_future(TYPING_PAUSE).await;
        for key in keys.iter().rev() {
            self.key(*key, false);
        }
        glib::timeout_future(TYPING_PAUSE).await;
    }

    /// While a text is typed, Caps Lock only gets the state of the desktop
    /// after it. Returns whether that is so.
    pub(crate) fn sets_caps_lock_later(&self, is_on: bool) -> bool {
        let after = &self.imp().caps_lock_after;
        let is_typing = after.get().is_some();
        if is_typing {
            after.set(Some(is_on));
        }
        is_typing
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
        self.imp().caps_lock_after.set(None);
        self.end_grab();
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

    /// Tells about the pointer over the console, for as long as the console
    /// exists.
    pub(crate) fn pointer_controller(&self) -> gtk::EventControllerMotion {
        self.imp().pointer.clone()
    }

    /// The size that the guest's screen should have now, if it has to follow
    /// the widget.
    pub(crate) fn size_for_guest(&self) -> Option<(i32, i32)> {
        let follows = self.is_connected()
            && self.is_mapped()
            && self.resizes_guest()
            && self.features().resize_guest
            && self.scaling() == Scaling::Fit;
        let scale = self.pixel_scale();
        // One pixel too many, and the picture would be made smaller.
        follows.then(|| {
            (
                whole_pixels(self.width(), scale).max(SMALLEST_GUEST.0),
                whole_pixels(self.height(), scale).max(SMALLEST_GUEST.1),
            )
        })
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

    /// The part that is not scrolled out of view, in the window's surface.
    pub(crate) fn visible_area(&self) -> Option<graphene::Rect> {
        let native = self.native()?;
        let mut area = self.compute_bounds(&native)?;
        let mut parent = self.parent();
        while let Some(widget) = parent {
            area = area.intersection(&widget.compute_bounds(&native)?)?;
            parent = widget.parent();
        }
        let (x, y) = native.surface_transform();
        Some(area.offset_r(x as f32, y as f32))
    }

    /// The user clicked into the picture.
    pub(crate) fn clicked(&self) {
        self.imp().modifiers.borrow_mut().spoil();
        self.grab_focus();
        if !self.features().free_pointer {
            // It is of no use without that.
            self.lock_mouse(true);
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

pub(crate) fn connection_failed(detail: Option<ErrorDetail>) -> VcError {
    let error = VcError::new(
        ErrorKind::ConnectionFailed,
        gettext("The connection to the screen of the virtual machine failed"),
    );
    match detail {
        Some(detail) => error.with_detail(detail),
        None => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod guest {
        use super::*;

        /// Has a US keyboard with only A and B.
        #[derive(Default)]
        pub struct Guest {
            pub caps_lock: Cell<bool>,
            pub shift: Cell<bool>,
            pub text: RefCell<String>,
        }

        #[glib::object_subclass]
        impl ObjectSubclass for Guest {
            const NAME: &'static str = "VcTestGuest";
            type Type = super::Guest;
            type ParentType = ConsoleView;
        }

        impl ObjectImpl for Guest {}
        impl WidgetImpl for Guest {}

        impl ConsoleViewImpl for Guest {
            fn open(&self, _: ConsoleSource) {}
            fn close(&self) {}
            fn show_picture(&self, _: Option<&gdk::Texture>) {}
            fn key(&self, key: u32, is_pressed: bool) {
                let letter = match key {
                    keys::KEY_LEFTSHIFT => return self.shift.set(is_pressed),
                    _ if !is_pressed => return,
                    keys::KEY_CAPSLOCK => return self.caps_lock.set(!self.caps_lock.get()),
                    30 => 'a',
                    48 => 'b',
                    _ => '?',
                };
                let is_upper = self.shift.get() != self.caps_lock.get();
                self.text.borrow_mut().push(match is_upper {
                    true => letter.to_ascii_uppercase(),
                    false => letter,
                });
            }
            fn has_caps_lock(&self) -> bool {
                self.caps_lock.get()
            }
            fn grab_changed(&self) {}
            fn pointer_crossed(&self) {}
            fn layout_changed(&self) {}
            fn screenshot(&self) -> Option<gdk::Texture> {
                None
            }
        }
    }

    glib::wrapper! {
        pub struct Guest(ObjectSubclass<guest::Guest>)
            @extends ConsoleView, gtk::Widget,
            @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
    }

    fn wait(pauses: u32) {
        glib::MainContext::default().block_on(glib::timeout_future(TYPING_PAUSE * pauses));
    }

    #[gtk::test]
    fn caps_lock_does_not_change_a_typed_text() {
        let guest: Guest = glib::Object::new();
        let view = guest.upcast_ref::<ConsoleView>();
        let window = gtk::Window::builder().child(&guest).build();
        window.present();
        view.set_state(ConsoleState::Connected);
        while !view.is_mapped() {
            wait(1);
        }
        let finish = || {
            while view.imp().caps_lock_after.get().is_some() {
                wait(1);
            }
            wait(4);
            (guest.imp().text.take(), guest.imp().caps_lock.get())
        };
        let start = |text: &str| {
            assert_eq!(view.type_text(text), 0);
            wait(3);
        };

        // The guest gets back what it had.
        for is_on in [false, true] {
            guest.imp().caps_lock.set(is_on);
            start("aBAb");
            assert_eq!(finish(), ("aBAb".into(), is_on));
        }

        // Also if the user stops the text, or types another one instead.
        start(&"a".repeat(100));
        start("");
        let (text, is_on) = finish();
        assert!(text.len() < 100 && is_on);
        start(&"a".repeat(100));
        start("B");
        let (text, is_on) = finish();
        assert!(text.trim_start_matches('a') == "B" && is_on);

        // What the user or the desktop changes meanwhile counts after it.
        view.grab_input();
        start("aBaBaB");
        view.handle_key(
            true,
            gdk::Key::Caps_Lock,
            keys::KEY_CAPSLOCK + 8,
            gdk::ModifierType::empty(),
        );
        assert_eq!(finish(), ("aBaBaB".into(), false));
        start("aBaBaB");
        assert!(view.sets_caps_lock_later(true));
        assert_eq!(finish(), ("aBaBaB".into(), true));
        assert!(!view.sets_caps_lock_later(true));

        // The next connection starts without a text.
        start(&"a".repeat(100));
        view.set_state(ConsoleState::Disconnected(None));
        assert_eq!(view.imp().caps_lock_after.get(), None);
        window.destroy();
    }
}
