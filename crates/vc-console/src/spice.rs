// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The console for SPICE (doc 04, section 7.3). spice-gtk speaks the protocol,
//! and everything that the user sees is done here.

use std::cell::{Cell, RefCell};
use std::os::fd::IntoRawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use spice_client_glib as spice;
use spice_client_glib::prelude::ChannelExt;
use virtual_commando_core::{
    ConsoleKind, ConsoleLogin, ConsoleSource, ErrorDetail, ErrorKind, OpenFd, VcError,
};

use crate::Scaling;
use crate::frames::{Frames, PixelFormat, Surface};
use crate::graphics_card::GraphicsCard;
use crate::keys;
use crate::layout::whole_pixels;
use crate::pointer_lock::{LockKind, PointerLock};
use crate::scanout::{self, Buffer, Layout};
use crate::view::{ConsoleFeatures, ConsoleState, ConsoleView, ConsoleViewImpl};

/// While the user still drags the window, the guest does not have to follow.
const RESIZE_AFTER: Duration = Duration::from_millis(250);
/// Some guests stop working with less.
const SMALLEST_GUEST: (i32, i32) = (320, 200);
/// How far a touchpad scrolls for one step of a mouse wheel.
const SCROLL_STEP: f64 = 40.0;

mod imp {
    use super::*;

    /// What belongs to one connection.
    #[derive(Default)]
    pub struct Channels {
        pub session: Option<spice::Session>,
        pub main: Option<spice::MainChannel>,
        pub display: Option<spice::DisplayChannel>,
        pub inputs: Option<spice::InputsChannel>,
        pub cursor: Option<spice::CursorChannel>,
    }

    /// A picture that is in the memory of the graphics card.
    pub struct Scanout {
        pub texture: gdk::Texture,
        /// The first line is at the bottom.
        pub is_flipped: bool,
    }

    /// The guest's own mouse pointer.
    pub struct Pointer {
        pub texture: gdk::Texture,
        pub hotspot: (i32, i32),
    }

    #[derive(Default)]
    pub struct SpiceConsole {
        pub(super) channels: RefCell<Channels>,
        /// For the next connection.
        pub(super) login: RefCell<Option<ConsoleLogin>>,
        /// Tells the signals of an old connection from those of this one.
        pub(super) generation: Cell<u32>,
        pub(super) frames: RefCell<Frames>,
        /// The last picture. It stays when the connection is gone.
        pub(super) picture: RefCell<Option<gdk::Texture>>,
        pub(super) scanout: RefCell<Option<Scanout>>,
        /// The guest waits until its picture is on the screen.
        pub(super) draw_is_pending: Cell<bool>,
        /// The guest drew something while nobody could see it.
        pub(super) scanout_is_old: Cell<bool>,
        pub(super) graphics_card: RefCell<Option<GraphicsCard>>,
        /// A picture is copied from the graphics card right now.
        pub(super) is_reading: Cell<bool>,
        /// Tells the picture that is wanted from older ones.
        pub(super) reading: Cell<u32>,
        pub(super) scanout_is_logged: Cell<bool>,
        /// GTK is known to show pictures of this kind.
        pub(super) shown_layout: RefCell<Option<Layout>>,
        /// The part of the picture that the first monitor shows.
        pub(super) monitor: Cell<Option<(u32, u32, u32, u32)>>,
        pub(super) pointer: RefCell<Option<Pointer>>,
        pub(super) pointer_is_hidden: Cell<bool>,
        pub(super) pointer_at: Cell<(i32, i32)>,
        /// The guest takes positions and not only motions.
        pub(super) is_absolute: Cell<bool>,
        pub(super) lock: RefCell<Option<(LockKind, PointerLock)>>,
        /// The rest of a motion that was less than a pixel.
        pub(super) motion_rest: Cell<(f64, f64)>,
        pub(super) buttons: Cell<i32>,
        pub(super) scrolled: Cell<(f64, f64)>,
        pub(super) resize: RefCell<Option<glib::SourceId>>,
        pub(super) asked_size: Cell<(i32, i32)>,
        pub(super) after_paint: RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpiceConsole {
        const NAME: &'static str = "VcSpiceConsole";
        type Type = super::SpiceConsole;
        type ParentType = ConsoleView;
    }

    impl ObjectImpl for SpiceConsole {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().add_controllers();
        }

        fn dispose(&self) {
            self.close();
        }
    }

    impl WidgetImpl for SpiceConsole {
        fn realize(&self) {
            self.parent_realize();
            let clock = self.obj().frame_clock().expect("a realized widget has one");
            let handler = clock.connect_after_paint(glib::clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| imp.draw_done()
            ));
            self.after_paint.replace(Some((clock, handler)));
        }

        fn unrealize(&self) {
            self.draw_done();
            if let Some((clock, handler)) = self.after_paint.take() {
                clock.disconnect(handler);
            }
            self.parent_unrealize();
        }

        fn map(&self) {
            self.parent_map();
            // Showing it can end the connection, so nothing may be borrowed.
            let display = self.channels.borrow().display.clone();
            if let Some(display) = display
                && self.scanout_is_old.take()
            {
                self.obj().take_scanout(&display);
            }
            // The guest may not have been asked for the size meanwhile.
            self.layout_changed();
        }

        fn unmap(&self) {
            self.release_buttons();
            self.parent_unmap();
            // Nobody will see it, and the guest must not wait.
            self.draw_done();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.update_picture();
            let view = self.obj();
            let view = view.upcast_ref::<ConsoleView>();
            let (Some(place), Some(area)) = (view.placement(), view.picture_area()) else {
                return;
            };
            let area = if place.is_sharp {
                view.on_whole_pixels(area)
            } else {
                area
            };
            self.draw(snapshot, &area, place.factor);
        }
    }

    impl SpiceConsole {
        /// Draws the guest's screen into `area`.
        fn draw(&self, snapshot: &gtk::Snapshot, area: &graphene::Rect, factor: f64) {
            let scanout = self.scanout.borrow();
            let picture = self.picture.borrow();
            let (texture, is_flipped) = match (&*scanout, &*picture) {
                (Some(scanout), _) => (&scanout.texture, scanout.is_flipped),
                (None, Some(picture)) => (picture, false),
                (None, None) => return,
            };
            let factor = factor as f32;
            let (width, height) = (texture.width() as f32, texture.height() as f32);
            let (x, y) = self.monitor.get().map_or((0, 0), |(x, y, ..)| (x, y));
            let whole = graphene::Rect::new(
                area.x() - x as f32 * factor,
                area.y() - y as f32 * factor,
                width * factor,
                height * factor,
            );
            // Not `append_scaled_texture`: it draws in the units of GTK and then
            // enlarges that, so details are lost if a unit is more than a pixel.
            snapshot.push_clip(area);
            if is_flipped {
                snapshot.save();
                let middle = 2.0 * whole.y() + whole.height();
                snapshot.translate(&graphene::Point::new(0.0, middle));
                snapshot.scale(1.0, -1.0);
                snapshot.append_texture(texture, &whole);
                snapshot.restore();
            } else {
                snapshot.append_texture(texture, &whole);
            }
            // With an absolute pointer, the desktop draws it.
            if let Some(pointer) = &*self.pointer.borrow()
                && !self.is_absolute.get()
                && !self.pointer_is_hidden.get()
                && self.obj().is_connected()
            {
                let at = self.pointer_at.get();
                let area = graphene::Rect::new(
                    whole.x() + (at.0 - pointer.hotspot.0) as f32 * factor,
                    whole.y() + (at.1 - pointer.hotspot.1) as f32 * factor,
                    pointer.texture.width() as f32 * factor,
                    pointer.texture.height() as f32 * factor,
                );
                snapshot.append_texture(&pointer.texture, &area);
            }
            snapshot.pop();
        }

        /// Takes over what the guest drew since the last picture.
        fn update_picture(&self) {
            let mut frames = self.frames.borrow_mut();
            if !frames.has_changes() {
                return;
            }
            let Some(display) = self.channels.borrow().display.clone() else {
                return;
            };
            let Some(primary) = display.primary(0) else {
                return;
            };
            let format = match primary.format() {
                Ok(spice::SurfaceFormat::_32XRGB | spice::SurfaceFormat::_32ARGB) => {
                    PixelFormat::Bgrx
                }
                Ok(spice::SurfaceFormat::_16_555) => PixelFormat::Rgb555,
                Ok(spice::SurfaceFormat::_16_565) => PixelFormat::Rgb565,
                _ => return,
            };
            let picture = frames.texture(&Surface {
                format,
                width: primary.width(),
                height: primary.height(),
                stride: primary.stride(),
                data: primary.data(),
            });
            if picture.is_some() {
                self.picture.replace(picture);
            }
        }

        pub(super) fn draw_done(&self) {
            if !self.is_reading.get()
                && self.draw_is_pending.take()
                && let Some(display) = &self.channels.borrow().display
            {
                display.gl_draw_done();
            }
        }

        /// The picture that is being copied is not wanted any more.
        pub(super) fn stop_reading(&self) {
            self.reading.set(self.reading.get().wrapping_add(1));
            self.is_reading.set(false);
            self.scanout_is_old.set(false);
        }

        fn inputs(&self) -> Option<spice::InputsChannel> {
            let is_connected = self.obj().is_connected();
            is_connected
                .then(|| self.channels.borrow().inputs.clone())
                .flatten()
        }

        pub(super) fn send_position(&self, x: f64, y: f64) {
            if let Some(inputs) = self.inputs()
                && self.is_absolute.get()
                && let Some(place) = self.obj().upcast_ref::<ConsoleView>().placement()
            {
                let (x, y) = place.to_guest(x, y);
                inputs.position(x, y, 0, self.buttons.get());
            }
        }

        fn send_motion(&self, x: f64, y: f64) {
            let rest = self.motion_rest.get();
            let (x, y) = (x + rest.0, y + rest.1);
            self.motion_rest.set((x.fract(), y.fract()));
            let (x, y) = (x.trunc() as i32, y.trunc() as i32);
            if (x, y) != (0, 0)
                && let Some(inputs) = self.inputs()
            {
                inputs.motion(x, y, self.buttons.get());
            }
        }

        /// `button` is a number of SPICE.
        pub(super) fn send_button(&self, button: i32, is_pressed: bool) {
            let Some(inputs) = self.inputs() else { return };
            let mask = 1 << (button - 1);
            let buttons = self.buttons.get();
            if is_pressed {
                self.buttons.set(buttons | mask);
                inputs.button_press(button, buttons | mask);
            } else if buttons & mask != 0 {
                self.buttons.set(buttons & !mask);
                inputs.button_release(button, buttons & !mask);
            }
        }

        fn release_buttons(&self) {
            for button in 1..=7 {
                if self.buttons.get() & (1 << (button - 1)) != 0 {
                    self.send_button(button, false);
                }
            }
        }

        /// Holds the pointer if the guest only understands motions.
        pub(super) fn update_lock(&self) {
            let view = self.obj();
            // Without a lock, it only is one while the desktop could move the
            // window with the mouse.
            let takes_drags = || {
                view.is_grabbed()
                    && view.capture_settings().system_shortcuts
                    && view.holds_window_key()
            };
            // The hold starts when the pointer comes in, and only ends with the
            // capture or when the compositor ends it.
            let is_held = self
                .lock
                .borrow()
                .as_ref()
                .is_some_and(|(_, lock)| lock.is_held());
            let is_away =
                !view.has_pointer() && !is_held && PointerLock::needs_pointer(view.upcast_ref());
            let needed = if is_away {
                None
            } else if view.is_mouse_locked() && !self.is_absolute.get() {
                view.visible_area().map(LockKind::Locked)
            } else if view.is_mouse_locked() || takes_drags() {
                view.visible_area().map(LockKind::Confined)
            } else {
                None
            };
            let is_right = match (needed, &*self.lock.borrow()) {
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
            self.lock.take();
            if let Some(kind) = needed {
                let lock = PointerLock::new(
                    view.upcast_ref(),
                    kind,
                    glib::clone!(
                        #[weak(rename_to = imp)]
                        self,
                        move |x, y| imp.send_motion(x, y)
                    ),
                    glib::clone!(
                        #[weak(rename_to = imp)]
                        self,
                        move || imp.update_lock()
                    ),
                );
                if lock.is_none() && matches!(kind, LockKind::Locked(_)) {
                    tracing::warn!("This display cannot lock the pointer");
                }
                self.lock.replace(lock.map(|lock| (kind, lock)));
            }
            self.update_cursor();
        }

        /// Gives the pointer of the desktop the shape of the guest's.
        pub(super) fn update_cursor(&self) {
            let view = self.obj();
            let cursor = if !view.is_connected() {
                None
            } else if !self.is_absolute.get() {
                view.is_mouse_locked().then(no_cursor).flatten()
            } else if self.pointer_is_hidden.get() {
                no_cursor()
            } else {
                self.pointer
                    .borrow()
                    .as_ref()
                    .and_then(|pointer| cursor_of(pointer, view.pixel_scale()))
            };
            view.set_cursor(cursor.as_ref());
        }

        /// Asks the guest for a screen of the size of the widget.
        fn ask_for_size(&self) {
            let view = self.obj();
            if !view.is_connected()
                || !view.is_mapped()
                || !view.resizes_guest()
                || !view.features().resize_guest
                || view.scaling() != Scaling::Fit
            {
                return;
            }
            let scale = view.pixel_scale();
            // One pixel too many, and the picture would be made smaller.
            let width = whole_pixels(view.width(), scale).max(SMALLEST_GUEST.0);
            let height = whole_pixels(view.height(), scale).max(SMALLEST_GUEST.1);
            // A guest that rounds it must not be asked again and again.
            if self.asked_size.replace((width, height)) == (width, height) {
                return;
            }
            let Some(main) = self.channels.borrow().main.clone() else {
                return;
            };
            tracing::debug!("Asking the guest for a screen of {width}×{height}");
            main.update_display_enabled(0, true, false);
            main.update_display(0, 0, 0, width, height, false);
            main.send_monitor_config();
        }

        /// Ends the connection and tells why.
        pub(super) fn finish(&self, error: Option<VcError>) {
            self.finish_with(ConsoleState::Disconnected(error));
        }

        pub(super) fn finish_with(&self, state: ConsoleState) {
            self.close();
            let view = self.obj();
            let view = view.upcast_ref::<ConsoleView>();
            view.set_features(ConsoleFeatures::default());
            view.set_state(state);
        }
    }

    impl ConsoleViewImpl for SpiceConsole {
        fn open(&self, source: ConsoleSource) {
            match source {
                ConsoleSource::Fd {
                    kind: ConsoleKind::Spice,
                    open,
                    graphics_card,
                } => self.obj().open_session(open, graphics_card),
                // Arrives with remote connections.
                _ => self.finish(Some(VcError::unsupported())),
            }
        }

        fn close(&self) {
            // Before the channels go away, so that the last picture is new.
            self.update_picture();
            self.generation.set(self.generation.get().wrapping_add(1));
            self.lock.take();
            self.stop_reading();
            self.graphics_card.take();
            self.scanout_is_logged.set(false);
            self.shown_layout.take();
            self.draw_is_pending.set(false);
            self.buttons.set(0);
            self.asked_size.set((0, 0));
            self.pointer.take();
            self.pointer_is_hidden.set(false);
            self.is_absolute.set(false);
            if let Some(resize) = self.resize.take() {
                resize.remove();
            }
            if let Some(session) = self.channels.take().session {
                // This can be one of its own signals, which must end first.
                glib::idle_add_local_once(move || session.disconnect());
            }
            self.obj().set_cursor(None);
        }

        fn key(&self, key: u32, is_pressed: bool) {
            if let (Some(inputs), Some(code)) = (self.inputs(), keys::scancode(key)) {
                if is_pressed {
                    inputs.key_press(code);
                } else {
                    inputs.key_release(code);
                }
            }
            if keys::moves_windows(&key) {
                self.update_lock();
            }
        }

        fn has_caps_lock(&self) -> bool {
            // What the guest shows with the light of the keyboard.
            self.inputs().is_some_and(|inputs| {
                let locks =
                    spice::KeyboardModifiersFlags::from_bits_truncate(inputs.key_modifiers());
                locks.contains(spice::KeyboardModifiersFlags::CAPS)
            })
        }

        fn grab_changed(&self) {
            let view = self.obj();
            if !view.is_grabbed() && !view.is_mouse_locked() {
                self.release_buttons();
            }
            self.update_lock();
        }

        fn pointer_crossed(&self) {
            self.update_lock();
        }

        fn layout_changed(&self) {
            let resize = glib::timeout_add_local_once(
                RESIZE_AFTER,
                glib::clone!(
                    #[weak(rename_to = imp)]
                    self,
                    move || {
                        imp.resize.take();
                        imp.ask_for_size();
                        // The pointer may have more or less space now.
                        imp.update_lock();
                    }
                ),
            );
            if let Some(old) = self.resize.replace(Some(resize)) {
                old.remove();
            }
            if !self.obj().resizes_guest() {
                self.asked_size.set((0, 0));
            }
        }

        fn screenshot(&self) -> Option<gdk::Texture> {
            self.update_picture();
            let view = self.obj();
            let (width, height) = view.guest_size();
            let area = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
            let snapshot = gtk::Snapshot::new();
            self.draw(&snapshot, &area, 1.0);
            let node = snapshot.to_node()?;
            let renderer = view.native()?.renderer()?;
            Some(renderer.render_texture(node, Some(&area)))
        }
    }
}

glib::wrapper! {
    pub struct SpiceConsole(ObjectSubclass<imp::SpiceConsole>)
        @extends ConsoleView, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for SpiceConsole {
    fn default() -> Self {
        glib::Object::new()
    }
}

/// The methods of the parent, without `upcast_ref` everywhere.
impl std::ops::Deref for SpiceConsole {
    type Target = ConsoleView;

    fn deref(&self) -> &ConsoleView {
        self.upcast_ref()
    }
}

/// Runs a handler only as long as its connection is the current one.
macro_rules! current {
    ($view:ident, |$($argument:pat_param),*| $body:expr) => {{
        let generation = $view.imp().generation.get();
        glib::clone!(
            #[weak]
            $view,
            move |$($argument),*| {
                if $view.imp().generation.get() == generation {
                    $body
                }
            }
        )
    }};
}

impl SpiceConsole {
    /// Shows a picture from before, until there is a new one.
    pub fn show_picture(&self, picture: &gdk::Texture) {
        let imp = self.imp();
        imp.scanout.take();
        imp.monitor.set(None);
        imp.picture.replace(Some(picture.clone()));
        self.set_guest_size(picture.width() as u32, picture.height() as u32);
        self.queue_draw();
    }

    /// Leaves nothing but the background.
    pub fn clear_picture(&self) {
        let imp = self.imp();
        imp.scanout.take();
        imp.picture.take();
        imp.monitor.set(None);
        self.set_guest_size(0, 0);
        self.queue_draw();
    }

    /// The password for the next `open`, if the display has one.
    pub fn set_login(&self, login: Option<ConsoleLogin>) {
        self.imp().login.replace(login);
    }

    fn open_session(&self, open: OpenFd, graphics_card: Option<PathBuf>) {
        let graphics_card = graphics_card.map(GraphicsCard::new);
        self.imp().graphics_card.replace(graphics_card);
        let session = spice::Session::new();
        session.set_enable_audio(false);
        session.set_enable_usbredir(false);
        session.set_enable_smartcard(false);
        if let Some(login) = &*self.imp().login.borrow() {
            session.set_username(login.user_name.as_deref());
            session.set_password(Some(login.password.reveal()));
        }
        let view = self;
        session.connect_channel_new(current!(view, |_, channel| {
            view.add_channel(channel, &open);
        }));
        session.connect_disconnected(current!(view, |_| view.imp().finish(None)));
        self.imp().channels.borrow_mut().session = Some(session.clone());
        // Without a socket of its own, it asks for one with `open-fd`.
        if !session.open_fd(-1) {
            self.imp().finish(Some(connection_failed(None)));
        }
    }

    fn add_channel(&self, channel: &spice::Channel, open: &OpenFd) {
        let mut channels = self.imp().channels.borrow_mut();
        let mut is_wanted = true;
        if let Some(main) = channel.downcast_ref::<spice::MainChannel>() {
            channels.main = Some(main.clone());
            self.watch_main(main);
        } else if let Some(display) = channel.downcast_ref::<spice::DisplayChannel>()
            && channel.channel_id() == 0
        {
            channels.display = Some(display.clone());
            self.watch_display(display);
        } else if let Some(inputs) = channel.downcast_ref::<spice::InputsChannel>() {
            channels.inputs = Some(inputs.clone());
        } else if let Some(cursor) = channel.downcast_ref::<spice::CursorChannel>()
            && channel.channel_id() == 0
        {
            channels.cursor = Some(cursor.clone());
            self.watch_cursor(cursor);
        } else {
            is_wanted = false;
        }
        drop(channels);
        if !is_wanted {
            return;
        }

        let view = self;
        channel.connect_channel_event(current!(view, |channel, event| {
            view.channel_event(channel, event);
        }));
        let open = open.clone();
        channel.connect_open_fd(current!(view, |channel, _| {
            let fd = open();
            let generation = view.imp().generation.get();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                view,
                #[strong]
                channel,
                async move {
                    let fd = fd.await;
                    if view.imp().generation.get() != generation {
                        return;
                    }
                    match fd {
                        Ok(fd) => {
                            channel.open_fd(fd.into_raw_fd());
                        }
                        Err(error) => view.imp().finish(Some(error)),
                    }
                }
            ));
        }));
        // The session connects the main channel itself.
        if !channel.is::<spice::MainChannel>() {
            ChannelExt::connect(channel);
        }
    }

    fn channel_event(&self, channel: &spice::Channel, event: spice::ChannelEvent) {
        use spice::ChannelEvent as Event;
        let is_main = channel.is::<spice::MainChannel>();
        let name = spice::Channel::type_to_string(channel.channel_type()).unwrap_or_default();
        tracing::debug!("SPICE channel {name}: {event:?}");
        match event {
            Event::Opened if is_main => self.set_state(ConsoleState::Connected),
            Event::Opened if channel.is::<spice::InputsChannel>() && self.has_focus() => {
                self.sync_locks();
            }
            Event::Closed if is_main => self.imp().finish(None),
            Event::ErrorConnect
            | Event::ErrorTls
            | Event::ErrorLink
            | Event::ErrorAuth
            | Event::ErrorIo => {
                // Only the picture of the pointer is missing then.
                if channel.is::<spice::CursorChannel>() {
                    tracing::warn!("SPICE channel {name} failed: {event:?}");
                    return;
                }
                let error = channel.error();
                if let Some(user_name) = error.as_ref().and_then(asks_for_user) {
                    let state = ConsoleState::NeedsPassword { user_name };
                    return self.imp().finish_with(state);
                }
                let message = error.map(|error| error.message().to_string());
                let detail = ErrorDetail {
                    message: message.unwrap_or_else(|| format!("{event:?}")),
                    source: format!("SPICE {name}"),
                    code: format!("{event:?}"),
                };
                self.imp().finish(Some(connection_failed(Some(detail))));
            }
            _ => {}
        }
    }

    fn watch_main(&self, main: &spice::MainChannel) {
        let view = self;
        main.connect_main_agent_update(current!(view, |main| {
            let agent = main.is_agent_connected();
            view.imp().asked_size.set((0, 0));
            view.set_features(ConsoleFeatures {
                agent,
                resize_guest: agent,
                ..view.features()
            });
        }));
        main.connect_main_mouse_update(current!(view, |main| {
            let is_absolute = main.mouse_mode() & spice::MouseMode::CLIENT.bits() != 0;
            tracing::debug!("The guest's pointer is absolute: {is_absolute}");
            view.imp().is_absolute.set(is_absolute);
            view.imp().update_lock();
            view.set_features(ConsoleFeatures {
                free_pointer: is_absolute,
                ..view.features()
            });
            view.queue_draw();
        }));
    }

    fn watch_display(&self, display: &spice::DisplayChannel) {
        let view = self;
        display.connect_display_primary_create(current!(view, |_| {
            let imp = view.imp();
            imp.stop_reading();
            imp.scanout.take();
            imp.monitor.set(None);
            imp.frames.borrow_mut().invalidate(0, 0, i32::MAX, i32::MAX);
            view.update_guest_size();
        }));
        display.connect_display_invalidate(current!(view, |_, x, y, width, height| {
            view.imp()
                .frames
                .borrow_mut()
                .invalidate(x, y, width, height);
            view.queue_draw();
        }));
        display.connect_notify_local(
            Some("monitors"),
            current!(view, |_, _| view.update_guest_size()),
        );
        display.connect_gl_draw(current!(view, |display, _, _, _, _| {
            view.take_scanout(display);
        }));
    }

    /// The guest drew a picture on the graphics card.
    fn take_scanout(&self, display: &spice::DisplayChannel) {
        let imp = self.imp();
        imp.draw_is_pending.set(true);
        if imp.is_reading.get() || !self.is_mapped() {
            imp.scanout_is_old.set(true);
            imp.draw_done();
            return;
        }
        let (buffer, is_flipped) = match scanout::of(display) {
            Some(Ok(scanout)) => scanout,
            Some(Err(error)) => return self.cannot_show("", error.to_string()),
            None => return imp.draw_done(),
        };
        if !imp.scanout_is_logged.replace(true) {
            log_first(&buffer.layout);
        }
        let buffer = Arc::new(buffer);
        let Some(card) = imp.graphics_card.borrow().clone() else {
            return self.show_directly(&buffer, is_flipped, None);
        };
        imp.stop_reading();
        imp.is_reading.set(true);
        let reading = imp.reading.get();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[strong]
            display,
            async move {
                let node = card.node().display().to_string();
                let read = gio::spawn_blocking(glib::clone!(
                    #[strong]
                    buffer,
                    move || card.read(&buffer)
                ))
                .await;
                let imp = view.imp();
                if imp.reading.get() != reading {
                    return;
                }
                imp.is_reading.set(false);
                match read {
                    Ok(Ok(texture)) => {
                        view.log_shown(&buffer.layout, &node);
                        view.show_scanout(texture, is_flipped);
                    }
                    failed => {
                        let (step, error) = match failed {
                            Ok(Err(failed)) => (failed.step, failed.error.to_string()),
                            _ => ("thread", "it stopped".into()),
                        };
                        tracing::warn!(
                            node,
                            step,
                            error,
                            mesa = scanout::mesa_version(),
                            "Could not read the picture"
                        );
                        // GTK may still be able to show it.
                        imp.graphics_card.take();
                        imp.shown_layout.take();
                        let before = format!("{node}: {step}: {error}");
                        view.show_directly(&buffer, is_flipped, Some(before));
                    }
                }
                if view.is_mapped() && imp.scanout_is_old.take() {
                    view.take_scanout(&display);
                }
            }
        ));
    }

    /// Without a copy. That only works if GTK can use the memory of the graphics
    /// card that the VM draws on. `before` is why the copy failed.
    fn show_directly(&self, buffer: &Arc<Buffer>, is_flipped: bool, before: Option<String>) {
        let imp = self.imp();
        let layout = &buffer.layout;
        let shown = scanout::texture(&self.display(), buffer).and_then(|texture| {
            // This takes a while, so not for every picture.
            let is_known = imp.shown_layout.borrow().as_ref() == Some(layout);
            if is_known || scanout::is_readable(&texture) {
                Ok(texture)
            } else {
                Err("cannot read the picture".into())
            }
        });
        match shown {
            Ok(texture) => {
                self.log_shown(layout, "");
                self.show_scanout(texture, is_flipped);
            }
            Err(error) => {
                tracing::warn!(
                    error,
                    mesa = scanout::mesa_version(),
                    "GTK could not show the picture"
                );
                let mut message = before.map_or_else(String::new, |before| before + "\n");
                message += &format!("GTK: {error}\n{layout}");
                self.cannot_show(&layout.format_name(), message);
            }
        }
    }

    fn show_scanout(&self, texture: gdk::Texture, is_flipped: bool) {
        let imp = self.imp();
        imp.scanout.replace(Some(imp::Scanout {
            texture,
            is_flipped,
        }));
        self.update_guest_size();
        self.queue_draw();
        if !self.is_mapped() {
            imp.draw_done();
        }
    }

    fn cannot_show(&self, format: &str, message: String) {
        let imp = self.imp();
        imp.draw_done();
        imp.finish(Some(
            VcError::new(
                ErrorKind::Failed,
                gettext(
                    "This computer’s graphics card cannot show the picture of this virtual machine. Turn off OpenGL in its display settings.",
                ),
            )
            .with_detail(ErrorDetail {
                message,
                source: "dmabuf".into(),
                code: format.into(),
            }),
        ));
    }

    /// Only the first picture of its kind. `node` is empty if it was not copied.
    fn log_shown(&self, layout: &Layout, node: &str) {
        let is_new = self.imp().shown_layout.borrow().as_ref() != Some(layout);
        if is_new {
            self.imp().shown_layout.replace(Some(layout.clone()));
            tracing::info!(
                copied_from = node,
                width = layout.width,
                height = layout.height,
                mesa = scanout::mesa_version(),
                "The picture from the graphics card is shown"
            );
        }
    }

    /// The size of the first monitor, or of everything the guest draws.
    fn update_guest_size(&self) {
        let imp = self.imp();
        let channels = imp.channels.borrow();
        let Some(display) = &channels.display else {
            return;
        };
        let whole = match &*imp.scanout.borrow() {
            Some(scanout) => (
                scanout.texture.width() as u32,
                scanout.texture.height() as u32,
            ),
            None => match display.primary(0) {
                Some(primary) => (primary.width() as u32, primary.height() as u32),
                None => return,
            },
        };
        let monitor = display
            .monitors()
            .and_then(|monitors| monitors.first().map(|monitor| monitor.geometry()))
            .map(|(x, y, width, height)| (x as u32, y as u32, width as u32, height as u32))
            // The guest can tell about its monitors before or after it changed
            // the size of the picture.
            .filter(|(x, y, width, height)| {
                *width > 0
                    && *height > 0
                    && x.saturating_add(*width) <= whole.0
                    && y.saturating_add(*height) <= whole.1
            });
        drop(channels);
        imp.monitor.set(monitor);
        let (width, height) = monitor.map_or(whole, |(_, _, width, height)| (width, height));
        self.set_guest_size(width, height);
        self.queue_draw();
    }

    fn watch_cursor(&self, cursor: &spice::CursorChannel) {
        let view = self;
        cursor.connect_notify_local(
            Some("cursor"),
            current!(view, |cursor, _| {
                view.imp()
                    .pointer
                    .replace(cursor.cursor().as_ref().and_then(pointer_of));
                view.imp().pointer_is_hidden.set(false);
                view.imp().update_cursor();
                view.queue_draw();
            }),
        );
        cursor.connect_cursor_hide(current!(view, |_| {
            view.imp().pointer_is_hidden.set(true);
            view.imp().update_cursor();
            view.queue_draw();
        }));
        cursor.connect_cursor_reset(current!(view, |_| {
            view.imp().pointer.take();
            view.imp().pointer_is_hidden.set(false);
            view.imp().update_cursor();
            view.queue_draw();
        }));
        cursor.connect_cursor_move(current!(view, |_, x, y| {
            view.imp().pointer_at.set((x, y));
            view.imp().pointer_is_hidden.set(false);
            view.queue_draw();
        }));
    }

    /// Caps Lock and Num Lock are the same in the guest as on the desktop.
    fn sync_locks(&self) {
        let Some(inputs) = self.imp().channels.borrow().inputs.clone() else {
            return;
        };
        let Some(keyboard) = self
            .display()
            .default_seat()
            .and_then(|seat| seat.keyboard())
        else {
            return;
        };
        let mut caps_lock = keyboard.is_caps_locked();
        if self.sets_caps_lock_later(caps_lock) {
            caps_lock = self.imp().has_caps_lock();
        }
        let mut locks = spice::KeyboardModifiersFlags::empty();
        for (is_on, lock) in [
            (caps_lock, spice::KeyboardModifiersFlags::CAPS),
            (keyboard.is_num_locked(), spice::KeyboardModifiersFlags::NUM),
            (
                keyboard.is_scroll_locked(),
                spice::KeyboardModifiersFlags::SCROLL,
            ),
        ] {
            locks.set(lock, is_on);
        }
        if inputs.key_modifiers() != locks.bits() {
            inputs.set_key_locks(locks.bits() as u32);
        }
    }

    fn add_controllers(&self) {
        let view = self;
        view.connect_has_focus_notify(|view| {
            // The user can start typing, and another window may have changed
            // Caps Lock.
            if view.has_focus() {
                view.sync_locks();
            }
        });
        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(glib::clone!(
            #[weak]
            view,
            move |_, x, y| view.imp().send_position(x, y)
        ));
        motion.connect_motion(glib::clone!(
            #[weak]
            view,
            move |_, x, y| view.imp().send_position(x, y)
        ));
        self.add_controller(motion);

        // A gesture would give up when the pointer moves too far.
        let buttons = gtk::EventControllerLegacy::new();
        buttons.connect_event(glib::clone!(
            #[weak]
            view,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| view.button_event(event)
        ));
        self.add_controller(buttons);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.connect_scroll(glib::clone!(
            #[weak]
            view,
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

    /// An absolute pointer works without locking it.
    fn takes_pointer(&self) -> bool {
        self.is_connected() && (self.imp().is_absolute.get() || self.is_mouse_locked())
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
            Some(1) => spice::MouseButton::Left,
            Some(2) => spice::MouseButton::Middle,
            Some(3) => spice::MouseButton::Right,
            Some(8) => spice::MouseButton::Side,
            Some(9) => spice::MouseButton::Extra,
            _ => return glib::Propagation::Proceed,
        };
        if !self.is_connected() {
            return glib::Propagation::Proceed;
        }
        let had_pointer = self.takes_pointer();
        if is_pressed {
            self.clicked();
        }
        // The click that locks a pointer without a position means nothing
        // to the guest.
        if had_pointer {
            self.imp().send_button(button as i32, is_pressed);
        }
        glib::Propagation::Stop
    }

    fn scroll(&self, steps: f64) {
        let imp = self.imp();
        let mut total = imp.scrolled.get().1 + steps;
        // Changing the direction must not have to undo the rest first.
        if imp.scrolled.get().1 * steps < 0.0 {
            total = steps;
        }
        while total.abs() >= 1.0 {
            let button = if total < 0.0 {
                spice::MouseButton::Up
            } else {
                spice::MouseButton::Down
            };
            imp.send_button(button as i32, true);
            imp.send_button(button as i32, false);
            total -= total.signum();
        }
        imp.scrolled.set((0.0, total));
    }
}

/// Whether the display also wants the name of a user, if `error` is that it
/// wants a password.
fn asks_for_user(error: &glib::Error) -> Option<bool> {
    match error.kind::<spice::ClientError>()? {
        spice::ClientError::AuthNeedsPassword => Some(false),
        spice::ClientError::AuthNeedsUsername
        | spice::ClientError::AuthNeedsPasswordAndUsername => Some(true),
        _ => None,
    }
}

fn connection_failed(detail: Option<ErrorDetail>) -> VcError {
    let error = VcError::new(
        ErrorKind::ConnectionFailed,
        gettext("The connection to the screen of the virtual machine failed"),
    );
    match detail {
        Some(detail) => error.with_detail(detail),
        None => error,
    }
}

fn no_cursor() -> Option<gdk::Cursor> {
    gdk::Cursor::from_name("none", None)
}

/// The guest's pointer has the size that it has on the guest's screen.
fn cursor_of(pointer: &imp::Pointer, scale: f64) -> Option<gdk::Cursor> {
    let (x, y) = pointer.hotspot;
    let fallback = gdk::Cursor::from_name("default", None);
    if scale == 1.0 {
        let cursor = gdk::Cursor::from_texture(&pointer.texture, x, y, fallback.as_ref());
        return Some(cursor);
    }
    let texture = pointer.texture.clone();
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

fn pointer_of(shape: &spice::CursorShape) -> Option<imp::Pointer> {
    let (width, height) = (shape.width(), shape.height());
    if width <= 0 || height <= 0 {
        return None;
    }
    let length = width as usize * height as usize * 4;
    // SAFETY: spice-gtk turns every kind of pointer into four bytes for each
    // pixel before it gives it out. The bindings do not know that, so their
    // `data` refuses those with two colours. The bytes belong to `shape`, and
    // are copied while it is borrowed.
    #[allow(unsafe_code)]
    let bytes = unsafe {
        let data = (*shape.as_ptr()).data.cast::<u8>().cast_const();
        if data.is_null() {
            return None;
        }
        glib::Bytes::from(std::slice::from_raw_parts(data, length))
    };
    let texture = gdk::MemoryTexture::new(
        width,
        height,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        width as usize * 4,
    );
    let clamp = |at: i32, size: i32| at.clamp(0, size - 1);
    Some(imp::Pointer {
        texture: texture.upcast(),
        hotspot: (clamp(shape.hot_x(), width), clamp(shape.hot_y(), height)),
    })
}

/// Before anything is done with it, because the driver could crash on it.
fn log_first(layout: &Layout) {
    tracing::info!(
        format = %layout.format_name(),
        modifier = %layout.modifier_name(),
        width = layout.width,
        height = layout.height,
        planes = layout.planes.len(),
        strides = ?layout.planes.iter().map(|plane| plane.stride).collect::<Vec<_>>(),
        offsets = ?layout.planes.iter().map(|plane| plane.offset).collect::<Vec<_>>(),
        spice_gtk = spice::version().as_deref(),
        "The guest draws with OpenGL"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The size may have been wanted while nobody saw the console.
    #[gtk::test]
    fn the_guest_is_asked_for_the_size_when_the_console_comes_back() {
        let console = SpiceConsole::default();
        let stack = gtk::Stack::new();
        stack.add_named(&console, Some("console"));
        stack.add_named(&gtk::Label::new(None), Some("other"));
        let window = gtk::Window::builder().child(&stack).build();
        window.present();
        let context = glib::MainContext::default();
        let wait_until = |done: &dyn Fn() -> bool| {
            for _ in 0..200 {
                if done() {
                    return;
                }
                context.block_on(glib::timeout_future(Duration::from_millis(20)));
            }
            panic!("it takes too long");
        };
        let is_waiting = || console.imp().resize.borrow().is_some();
        wait_until(&|| console.is_mapped() && !is_waiting());
        stack.set_visible_child_name("other");
        wait_until(&|| !console.is_mapped() && !is_waiting());
        // GTK does not give it a new size.
        stack.set_visible_child_name("console");
        assert!(console.is_mapped() && is_waiting());
        window.destroy();
    }
}
