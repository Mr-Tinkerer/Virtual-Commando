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
use virtual_commando_core::{ConsoleKind, ConsoleSource, ErrorDetail, ErrorKind, OpenFd, VcError};

use crate::frames::{Frames, PixelFormat, Surface};
use crate::graphics_card::GraphicsCard;
use crate::keys;
use crate::pointer::{Button, Pointer, PointerView, Shape};
use crate::scanout::{self, Buffer, Layout};
use crate::view::{ConsoleFeatures, ConsoleState, ConsoleView, ConsoleViewImpl, connection_failed};

/// While the user still drags the window, the guest does not have to follow.
const RESIZE_AFTER: Duration = Duration::from_millis(250);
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

    #[derive(Default)]
    pub struct SpiceConsole {
        pub(super) channels: RefCell<Channels>,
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
        pub(super) pointer: Pointer,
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
            self.obj().release_buttons();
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
            let origin = (whole.x(), whole.y());
            self.obj().draw_pointer(snapshot, origin, factor);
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

        pub(super) fn inputs(&self) -> Option<spice::InputsChannel> {
            let is_connected = self.obj().is_connected();
            is_connected
                .then(|| self.channels.borrow().inputs.clone())
                .flatten()
        }

        /// Asks the guest for a screen of the size of the widget.
        fn ask_for_size(&self) {
            let view = self.obj();
            let Some((width, height)) = view.size_for_guest() else {
                return;
            };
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
            self.stop_reading();
            self.graphics_card.take();
            self.scanout_is_logged.set(false);
            self.shown_layout.take();
            self.draw_is_pending.set(false);
            self.asked_size.set((0, 0));
            self.pointer.reset();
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
                self.obj().update_lock();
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
                view.release_buttons();
            }
            view.update_lock();
        }

        fn pointer_crossed(&self) {
            self.obj().update_lock();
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
                        imp.obj().update_lock();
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

        fn show_picture(&self, picture: Option<&gdk::Texture>) {
            self.scanout.take();
            self.monitor.set(None);
            self.picture.replace(picture.cloned());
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
    fn open_session(&self, open: OpenFd, graphics_card: Option<PathBuf>) {
        let graphics_card = graphics_card.map(GraphicsCard::new);
        self.imp().graphics_card.replace(graphics_card);
        let session = spice::Session::new();
        session.set_enable_audio(false);
        session.set_enable_usbredir(false);
        session.set_enable_smartcard(false);
        if let Some(login) = self.login() {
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
            view.set_absolute(is_absolute);
            view.set_features(ConsoleFeatures {
                free_pointer: is_absolute,
                ..view.features()
            });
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
                view.set_shape(cursor.cursor().as_ref().and_then(shape_of));
            }),
        );
        cursor.connect_cursor_hide(current!(view, |_| view.set_pointer_hidden(true)));
        cursor.connect_cursor_reset(current!(view, |_| view.set_shape(None)));
        cursor.connect_cursor_move(current!(view, |_, x, y| view.set_pointer_at(x, y)));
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
        self.add_pointer_controllers();
    }
}

impl PointerView for SpiceConsole {
    fn pointer(&self) -> &Pointer {
        &self.imp().pointer
    }

    fn send_position(&self, x: i32, y: i32) {
        if let Some(inputs) = self.imp().inputs() {
            inputs.position(x, y, 0, self.pointer().buttons());
        }
    }

    fn send_motion(&self, x: i32, y: i32) {
        if let Some(inputs) = self.imp().inputs() {
            inputs.motion(x, y, self.pointer().buttons());
        }
    }

    fn send_button(&self, button: Button, is_pressed: bool) {
        let Some(inputs) = self.imp().inputs() else {
            return;
        };
        let buttons = self.pointer().buttons();
        if is_pressed {
            inputs.button_press(button as i32, buttons);
        } else {
            inputs.button_release(button as i32, buttons);
        }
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

fn shape_of(shape: &spice::CursorShape) -> Option<Shape> {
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
    Some(Shape {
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
