// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The console for libmks (Beta), which gets the screen from QEMU over D-Bus
//! (doc 04, section 7.2). Like with SPICE, libmks only brings the connection
//! and the pictures, so that both consoles work the same for the user.

use std::cell::{Cell, RefCell};
use std::os::fd::OwnedFd;
use std::time::Duration;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk};
use libmks as mks;
use virtual_commando_core::{ConsoleKind, ConsoleSource, ErrorDetail, OpenFd, VcError};

use crate::keys;
use crate::pointer::{Button, Pointer, PointerView, Shape};
use crate::view::{ConsoleFeatures, ConsoleState, ConsoleView, ConsoleViewImpl, connection_failed};

/// While the user still drags the window, the guest does not have to follow.
const RESIZE_AFTER: Duration = Duration::from_millis(250);

mod imp {
    use super::*;

    /// What belongs to one connection.
    #[derive(Default)]
    pub struct Session {
        pub connection: Option<gio::DBusConnection>,
        pub session: Option<mks::Session>,
        pub screen: Option<mks::Screen>,
        /// What the guest shows right now.
        pub paintable: Option<gdk::Paintable>,
    }

    #[derive(Default)]
    pub struct MksConsole {
        pub(super) session: RefCell<Session>,
        /// Tells the signals of an old connection from those of this one.
        pub(super) generation: Cell<u32>,
        /// The last picture, in the guest's pixels. It stays when the
        /// connection is gone.
        pub(super) picture: RefCell<Option<gsk::RenderNode>>,
        pub(super) pointer: Pointer,
        pub(super) resize: RefCell<Option<glib::SourceId>>,
        pub(super) asked_size: Cell<(i32, i32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MksConsole {
        const NAME: &'static str = "VcMksConsole";
        type Type = super::MksConsole;
        type ParentType = ConsoleView;
    }

    impl ObjectImpl for MksConsole {
        fn constructed(&self) {
            self.parent_constructed();
            let view = self.obj();
            view.add_pointer_controllers();
            view.connect_has_focus_notify(|view| {
                // The user can start typing, and another window may have
                // changed Caps Lock.
                if view.has_focus() {
                    view.sync_locks();
                }
            });
        }

        fn dispose(&self) {
            self.close();
        }
    }

    impl WidgetImpl for MksConsole {
        fn map(&self) {
            self.parent_map();
            // The guest may not have been asked for the size meanwhile.
            self.layout_changed();
        }

        fn unmap(&self) {
            self.obj().release_buttons();
            self.parent_unmap();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let view = self.obj();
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

    impl MksConsole {
        /// What the guest shows, if it drew something already.
        fn paintable(&self) -> Option<gdk::Paintable> {
            let paintable = self.session.borrow().paintable.clone();
            paintable.filter(|paintable| size_of(paintable) != (0, 0))
        }

        /// Draws the guest's screen into `area`.
        fn draw(&self, snapshot: &gtk::Snapshot, area: &graphene::Rect, factor: f64) {
            snapshot.push_clip(area);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(area.x(), area.y()));
            if let Some(paintable) = self.paintable() {
                let (width, height) = size_of(&paintable);
                let (width, height) = (f64::from(width) * factor, f64::from(height) * factor);
                // libmks uses `append_scaled_texture` for frames in memory. That
                // draws in the units of GTK and then enlarges the result, so
                // details are lost if a unit is more than a pixel.
                if let Some(texture) = texture_of(&paintable) {
                    let area = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
                    snapshot.append_texture(&texture, &area);
                } else {
                    paintable.snapshot(snapshot, width, height);
                }
            } else if let Some(picture) = &*self.picture.borrow() {
                snapshot.scale(factor as f32, factor as f32);
                snapshot.append_node(picture);
            }
            snapshot.restore();
            let origin = (area.x(), area.y());
            self.obj().draw_pointer(snapshot, origin, factor as f32);
            snapshot.pop();
        }

        fn node(&self) -> Option<gsk::RenderNode> {
            let (width, height) = self.obj().guest_size();
            let area = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
            let snapshot = gtk::Snapshot::new();
            self.draw(&snapshot, &area, 1.0);
            snapshot.to_node()
        }

        pub(super) fn screen(&self) -> Option<mks::Screen> {
            self.session.borrow().screen.clone()
        }

        /// Asks the guest for a screen of the size of the widget.
        pub(super) fn ask_for_size(&self) {
            let Some((width, height)) = self.obj().size_for_guest() else {
                return;
            };
            // A guest that rounds it must not be asked again and again.
            if self.asked_size.replace((width, height)) == (width, height) {
                return;
            }
            let Some(screen) = self.screen() else { return };
            tracing::debug!("Asking the guest for a screen of {width}×{height}");
            let mut attributes = mks::ScreenAttributes::new();
            attributes.set_width(width as u32);
            attributes.set_height(height as u32);
            screen.configure(&attributes);
        }

        /// Ends the connection and tells why.
        pub(super) fn finish(&self, error: Option<VcError>) {
            self.close();
            let view = self.obj();
            view.set_features(ConsoleFeatures::default());
            view.set_state(ConsoleState::Disconnected(error));
        }
    }

    impl ConsoleViewImpl for MksConsole {
        fn open(&self, source: ConsoleSource) {
            let ConsoleSource::Fd {
                kind: ConsoleKind::DBus,
                open,
                ..
            } = source
            else {
                return self.finish(Some(VcError::unsupported()));
            };
            let generation = self.generation.get();
            glib::spawn_future_local(glib::clone!(
                #[weak(rename_to = view)]
                self.obj(),
                async move {
                    let result = view.connect(open, generation).await;
                    if let Err(error) = result
                        && view.imp().generation.get() == generation
                    {
                        view.imp().finish(Some(error));
                    }
                }
            ));
        }

        fn close(&self) {
            self.generation.set(self.generation.get().wrapping_add(1));
            if self.paintable().is_some() {
                self.picture.replace(self.node());
            }
            self.pointer.reset();
            self.asked_size.set((0, 0));
            if let Some(resize) = self.resize.take() {
                resize.remove();
            }
            if let Some(connection) = self.session.take().connection {
                connection.close(gio::Cancellable::NONE, |_| {});
            }
            self.obj().set_cursor(None);
        }

        fn key(&self, key: u32, is_pressed: bool) {
            let keyboard = self.screen().and_then(|screen| screen.keyboard());
            if let (Some(keyboard), Some(code)) = (keyboard, keys::qnum(key)) {
                if is_pressed {
                    keyboard.press_async(code, gio::Cancellable::NONE, log_failure);
                } else {
                    keyboard.release_async(code, gio::Cancellable::NONE, log_failure);
                }
            }
            if keys::moves_windows(&key) {
                self.obj().update_lock();
            }
        }

        fn has_caps_lock(&self) -> bool {
            // What the guest shows with the light of the keyboard.
            self.screen()
                .and_then(|screen| screen.keyboard())
                .is_some_and(|keyboard| {
                    keyboard
                        .modifiers()
                        .contains(mks::KeyboardModifier::CAPS_LOCK)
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
            let (width, height) = self.obj().guest_size();
            let area = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
            let renderer = self.obj().native()?.renderer()?;
            Some(renderer.render_texture(self.node()?, Some(&area)))
        }

        fn show_picture(&self, picture: Option<&gdk::Texture>) {
            let node = picture.and_then(|picture| {
                let (width, height) = (picture.width() as f32, picture.height() as f32);
                let snapshot = gtk::Snapshot::new();
                snapshot.append_texture(picture, &graphene::Rect::new(0.0, 0.0, width, height));
                snapshot.to_node()
            });
            self.picture.replace(node);
        }
    }
}

glib::wrapper! {
    pub struct MksConsole(ObjectSubclass<imp::MksConsole>)
        @extends ConsoleView, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for MksConsole {
    fn default() -> Self {
        glib::Object::new()
    }
}

/// The methods of the parent, without `upcast_ref` everywhere.
impl std::ops::Deref for MksConsole {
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

impl MksConsole {
    async fn connect(&self, open: OpenFd, generation: u32) -> Result<(), VcError> {
        let is_current = || self.imp().generation.get() == generation;
        let fd = open().await?;
        if !is_current() {
            return Ok(());
        }
        mks::init();
        let connection = bus(fd).await.map_err(|error| failed(&error))?;
        if !is_current() {
            connection.close(gio::Cancellable::NONE, |_| {});
            return Ok(());
        }
        let view = self;
        // QEMU is gone, or another program opened the screen.
        connection.connect_local(
            "closed",
            false,
            glib::clone!(
                #[weak]
                view,
                #[upgrade_or]
                None,
                move |_| {
                    if view.imp().generation.get() == generation {
                        view.imp().finish(None);
                    }
                    None
                }
            ),
        );
        self.imp().session.borrow_mut().connection = Some(connection.clone());
        let transport = mks::DBusTransport::new(&connection, None);
        let session = mks::Session::new_future(&transport)
            .await
            .map_err(|error| failed(&error))?;
        if !is_current() {
            return Ok(());
        }
        session.connect_primary_screen_notify(current!(view, |_| view.screen_changed()));
        self.imp().session.borrow_mut().session = Some(session);
        self.set_state(ConsoleState::Connected);
        self.screen_changed();
        Ok(())
    }

    /// Shows the screen that the guest uses.
    fn screen_changed(&self) {
        let imp = self.imp();
        let session = imp.session.borrow().session.clone();
        let screen = session.and_then(|session| session.dup_primary_screen());
        if screen == imp.screen() {
            return;
        }
        imp.session.borrow_mut().screen = screen.clone();
        let Some(screen) = screen else { return };
        tracing::debug!(
            number = screen.number(),
            width = screen.width(),
            height = screen.height(),
            "libmks shows a screen"
        );
        let view = self;
        if let Some(mouse) = screen.mouse() {
            mouse.connect_notify_local(
                Some("is-absolute"),
                current!(view, |_, _| view.mouse_changed()),
            );
        }
        self.mouse_changed();
        if self.has_focus() {
            self.sync_locks();
        }
        let display = self.display();
        let generation = imp.generation.get();
        glib::spawn_future_local(glib::clone!(
            #[weak]
            view,
            async move {
                let paintable = screen.attach_future(&display).await;
                let imp = view.imp();
                if imp.generation.get() != generation || imp.screen() != Some(screen) {
                    return;
                }
                match paintable {
                    Ok(Some(paintable)) => view.watch_paintable(paintable),
                    Ok(None) => {}
                    Err(error) => imp.finish(Some(failed(&error))),
                }
            }
        ));
    }

    fn mouse_changed(&self) {
        let mouse = self.imp().screen().and_then(|screen| screen.mouse());
        let is_absolute = mouse.is_some_and(|mouse| mouse.is_absolute());
        tracing::debug!("The guest's pointer is absolute: {is_absolute}");
        self.set_absolute(is_absolute);
        self.set_features(ConsoleFeatures {
            free_pointer: is_absolute,
            // QEMU tells the graphics card, which needs no agent.
            resize_guest: true,
            ..ConsoleFeatures::default()
        });
    }

    fn watch_paintable(&self, paintable: gdk::Paintable) {
        let view = self;
        paintable.connect_invalidate_contents(current!(view, |_| view.queue_draw()));
        paintable.connect_invalidate_size(current!(view, |_| view.size_changed()));
        paintable.connect_notify_local(
            Some("cursor"),
            current!(view, |paintable, _| {
                let cursor = paintable.property::<Option<gdk::Cursor>>("cursor");
                view.set_shape(cursor.as_ref().and_then(shape_of));
            }),
        );
        paintable.connect_closure(
            "mouse-set",
            false,
            glib::closure_local!(
                #[weak]
                view,
                move |_: gdk::Paintable, x: i32, y: i32| view.set_pointer_at(x, y)
            ),
        );
        self.imp().session.borrow_mut().paintable = Some(paintable);
        self.size_changed();
        // The widget may be larger than the guest's screen from the start.
        self.imp().layout_changed();
    }

    fn size_changed(&self) {
        let paintable = self.imp().session.borrow().paintable.clone();
        if let Some(paintable) = paintable {
            let (width, height) = size_of(&paintable);
            if width > 0 && height > 0 {
                self.set_guest_size(width as u32, height as u32);
            }
            self.queue_draw();
        }
    }

    /// Caps Lock and Num Lock are the same in the guest as on the desktop.
    fn sync_locks(&self) {
        let imp = self.imp();
        let guest = imp.screen().and_then(|screen| screen.keyboard());
        let desktop = self
            .display()
            .default_seat()
            .and_then(|seat| seat.keyboard());
        let (Some(guest), Some(desktop)) = (guest, desktop) else {
            return;
        };
        let locks = guest.modifiers();
        for (lock, is_on, key) in [
            (
                mks::KeyboardModifier::CAPS_LOCK,
                desktop.is_caps_locked(),
                keys::KEY_CAPSLOCK,
            ),
            (
                mks::KeyboardModifier::NUM_LOCK,
                desktop.is_num_locked(),
                keys::KEY_NUMLOCK,
            ),
            (
                mks::KeyboardModifier::SCROLL_LOCK,
                desktop.is_scroll_locked(),
                keys::KEY_SCROLLLOCK,
            ),
        ] {
            let is_later = key == keys::KEY_CAPSLOCK && self.sets_caps_lock_later(is_on);
            if locks.contains(lock) != is_on && !is_later {
                imp.key(key, true);
                imp.key(key, false);
            }
        }
    }

    fn mouse(&self) -> Option<mks::Mouse> {
        self.imp().screen().and_then(|screen| screen.mouse())
    }
}

impl PointerView for MksConsole {
    fn pointer(&self) -> &Pointer {
        &self.imp().pointer
    }

    fn send_position(&self, x: i32, y: i32) {
        if let Some(mouse) = self.mouse() {
            let (x, y) = (x.max(0) as u32, y.max(0) as u32);
            mouse.move_to_async(x, y, gio::Cancellable::NONE, log_failure);
        }
    }

    fn send_motion(&self, x: i32, y: i32) {
        if let Some(mouse) = self.mouse() {
            mouse.move_by_async(x, y, gio::Cancellable::NONE, log_failure);
        }
    }

    fn send_button(&self, button: Button, is_pressed: bool) {
        let Some(mouse) = self.mouse() else { return };
        let button = match button {
            Button::Left => mks::MouseButton::Left,
            Button::Middle => mks::MouseButton::Middle,
            Button::Right => mks::MouseButton::Right,
            Button::Up => mks::MouseButton::WheelUp,
            Button::Down => mks::MouseButton::WheelDown,
            Button::Side => mks::MouseButton::Side,
            Button::Extra => mks::MouseButton::Extra,
        };
        if is_pressed {
            mouse.press_async(button, gio::Cancellable::NONE, log_failure);
        } else {
            mouse.release_async(button, gio::Cancellable::NONE, log_failure);
        }
    }
}

/// Speaks D-Bus with QEMU over a socket, without a bus between them.
async fn bus(fd: OwnedFd) -> Result<gio::DBusConnection, glib::Error> {
    let socket = gio::Socket::from_fd(fd)?;
    let stream = socket.connection_factory_create_connection();
    gio::DBusConnection::new_future(
        &stream,
        None,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT,
        None,
    )
    .await
}

fn size_of(paintable: &gdk::Paintable) -> (i32, i32) {
    (paintable.intrinsic_width(), paintable.intrinsic_height())
}

/// The frame, if it is in memory and not in the graphics card.
fn texture_of(paintable: &gdk::Paintable) -> Option<gdk::Texture> {
    let snapshot = gtk::Snapshot::new();
    let (width, height) = size_of(paintable);
    paintable.snapshot(&snapshot, width.into(), height.into());
    let node = snapshot.to_node()?;
    let node = node.downcast::<gsk::TextureScaleNode>().ok()?;
    Some(node.texture())
}

fn shape_of(cursor: &gdk::Cursor) -> Option<Shape> {
    Some(Shape {
        texture: cursor.texture()?,
        hotspot: (cursor.hotspot_x(), cursor.hotspot_y()),
    })
}

/// The user sees it when a key or a click does nothing.
fn log_failure(result: Result<(), glib::Error>) {
    if let Err(error) = result {
        tracing::debug!("QEMU did not take the input: {error}");
    }
}

fn failed(error: &glib::Error) -> VcError {
    connection_failed(Some(ErrorDetail {
        message: error.message().to_string(),
        source: "libmks".into(),
        code: format!("{}:{}", error.domain().as_str(), error.code()),
    }))
}
