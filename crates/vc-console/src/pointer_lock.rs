// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Keeps the pointer in the window, or holds it in place and tells how far the mouse moved. Guests without
//! an absolute pointer need that. GTK has nothing for it, so this talks to the
//! compositor or the X server itself.

use std::cell::{Cell, RefCell};
use std::os::fd::AsRawFd;
use std::rc::Rc;

use gdk_wayland::prelude::*;
use gdk_wayland::{WaylandDevice, WaylandDisplay, WaylandSurface};
use gdk_x11::X11Surface;
use gtk::prelude::*;
use gtk::{gio, glib, graphene};
use wayland_client::protocol::{wl_callback, wl_pointer, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::pointer_constraints::zv1::client::{
    zwp_confined_pointer_v1::ZwpConfinedPointerV1,
    zwp_locked_pointer_v1::ZwpLockedPointerV1,
    zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
};
use wayland_protocols::wp::relative_pointer::zv1::client::{
    zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
    zwp_relative_pointer_v1::{self, ZwpRelativePointerV1},
};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::ConnectionExt;
use x11rb::rust_connection::RustConnection;

type OnMotion = Rc<dyn Fn(f64, f64)>;

/// The pointer is free again when this is dropped.
pub struct PointerLock(Backend);

/// How much the pointer can still do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKind {
    /// It moves in the window. Compositors then leave mouse buttons with a
    /// modifier to the window, such as Super and the left button, which
    /// otherwise move the window itself. Only on Wayland.
    Confined,
    /// It stays in place, and only the distance is known.
    Locked,
}

enum Backend {
    Wayland {
        source: Option<glib::SourceId>,
        connection: Connection,
        state: Rc<RefCell<(EventQueue<Wayland>, Wayland)>>,
    },
    X11 {
        motion: gtk::EventControllerMotion,
        widget: glib::WeakRef<gtk::Widget>,
    },
}

impl PointerLock {
    /// `on_motion` gets the distance that the mouse moved.
    pub fn new(
        widget: &gtk::Widget,
        kind: LockKind,
        on_motion: impl Fn(f64, f64) + 'static,
    ) -> Option<Self> {
        let surface = widget.native()?.surface()?;
        let on_motion: OnMotion = Rc::new(on_motion);
        if let Some(surface) = surface.downcast_ref::<WaylandSurface>() {
            wayland_lock(surface, kind, on_motion).map(Self)
        } else if kind == LockKind::Confined {
            None
        } else {
            let surface = surface.downcast_ref::<X11Surface>()?;
            Some(Self(x11_lock(widget, surface, on_motion)))
        }
    }
}

impl Drop for PointerLock {
    fn drop(&mut self) {
        match &mut self.0 {
            Backend::Wayland {
                source,
                connection,
                state,
            } => {
                if let Some(source) = source.take() {
                    source.remove();
                }
                // It is only borrowed while a motion is handled, and then the
                // compositor ends the lock when the window loses the pointer.
                if let Ok(mut state) = state.try_borrow_mut() {
                    state.1.release();
                }
                let _ = connection.flush();
            }
            Backend::X11 { motion, widget } => {
                if let Some(widget) = widget.upgrade() {
                    widget.remove_controller(motion);
                }
            }
        }
    }
}

struct Wayland {
    kind: LockKind,
    surface: wl_surface::WlSurface,
    pointer: wl_pointer::WlPointer,
    constraints: Option<ZwpPointerConstraintsV1>,
    relative: Option<ZwpRelativePointerManagerV1>,
    lock: Option<ZwpLockedPointerV1>,
    confinement: Option<ZwpConfinedPointerV1>,
    motion: Option<ZwpRelativePointerV1>,
    /// Given out after the queue is free again.
    moved: (f64, f64),
}

impl Wayland {
    fn release(&mut self) {
        if let Some(motion) = self.motion.take() {
            motion.destroy();
        }
        if let Some(lock) = self.lock.take() {
            lock.destroy();
        }
        if let Some(confinement) = self.confinement.take() {
            confinement.destroy();
        }
        if let Some(relative) = self.relative.take() {
            relative.destroy();
        }
        if let Some(constraints) = self.constraints.take() {
            constraints.destroy();
        }
    }
}

fn wayland_lock(surface: &WaylandSurface, kind: LockKind, on_motion: OnMotion) -> Option<Backend> {
    let display = surface.display().downcast::<WaylandDisplay>().ok()?;
    let pointer = display
        .default_seat()?
        .pointer()?
        .downcast::<WaylandDevice>()
        .ok()?
        .wl_pointer()?;
    let wl_display = display.wl_display()?;
    let connection = Connection::from_backend(wl_display.backend().upgrade()?);
    let queue = connection.new_event_queue();
    let handle = queue.handle();
    // The answers come later, so that nothing has to wait for them here.
    wl_display.get_registry(&handle, ());
    wl_display.sync(&handle, ());
    let _ = connection.flush();

    let state = Rc::new(RefCell::new((
        queue,
        Wayland {
            kind,
            surface: surface.wl_surface()?,
            pointer,
            constraints: None,
            relative: None,
            lock: None,
            confinement: None,
            motion: None,
            moved: (0.0, 0.0),
        },
    )));
    let fd = connection.backend().poll_fd().as_raw_fd();
    // GDK reads all events, also those for this queue, and wakes up for the
    // same ones.
    let source = glib_unix::unix_fd_add_local(
        fd,
        glib::IOCondition::IN,
        glib::clone!(
            #[strong]
            state,
            #[strong]
            connection,
            move |_, _| {
                let moved = {
                    let Ok(mut state) = state.try_borrow_mut() else {
                        return glib::ControlFlow::Continue;
                    };
                    let (queue, wayland) = &mut *state;
                    if let Err(error) = queue.dispatch_pending(wayland) {
                        tracing::warn!("The pointer lock failed: {error}");
                        return glib::ControlFlow::Break;
                    }
                    std::mem::take(&mut wayland.moved)
                };
                let _ = connection.flush();
                if moved != (0.0, 0.0) {
                    on_motion(moved.0, moved.1);
                }
                glib::ControlFlow::Continue
            }
        ),
    );
    Some(Backend::Wayland {
        source: Some(source),
        connection,
        state,
    })
}

impl Dispatch<wl_registry::WlRegistry, ()> for Wayland {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name, interface, ..
        } = event
        else {
            return;
        };
        if interface == ZwpPointerConstraintsV1::interface().name {
            state.constraints = Some(registry.bind(name, 1, queue, ()));
        } else if interface == ZwpRelativePointerManagerV1::interface().name {
            state.relative = Some(registry.bind(name, 1, queue, ()));
        }
    }
}

/// All globals are known now.
impl Dispatch<wl_callback::WlCallback, ()> for Wayland {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let (Some(constraints), Some(relative)) = (&state.constraints, &state.relative) else {
            tracing::warn!("The compositor cannot lock the pointer");
            return;
        };
        let (surface, pointer) = (&state.surface, &state.pointer);
        let lifetime = Lifetime::Persistent;
        if state.kind == LockKind::Confined {
            let confined = constraints.confine_pointer(surface, pointer, None, lifetime, queue, ());
            state.confinement = Some(confined);
            return;
        }
        state.lock = Some(constraints.lock_pointer(surface, pointer, None, lifetime, queue, ()));
        state.motion = Some(relative.get_relative_pointer(pointer, queue, ()));
    }
}

impl Dispatch<ZwpRelativePointerV1, ()> for Wayland {
    fn event(
        state: &mut Self,
        _: &ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion { dx, dy, .. } = event {
            state.moved.0 += dx;
            state.moved.1 += dy;
        }
    }
}

wayland_client::delegate_noop!(Wayland: ignore ZwpPointerConstraintsV1);
wayland_client::delegate_noop!(Wayland: ignore ZwpRelativePointerManagerV1);
wayland_client::delegate_noop!(Wayland: ignore ZwpLockedPointerV1);
wayland_client::delegate_noop!(Wayland: ignore ZwpConfinedPointerV1);

/// X11 has no lock. The pointer goes back to the middle before it gets out.
fn x11_lock(widget: &gtk::Widget, surface: &X11Surface, on_motion: OnMotion) -> Backend {
    let server: Rc<RefCell<Option<RustConnection>>> = Rc::default();
    let window = surface.xid() as u32;
    let connect = gio::spawn_blocking(|| x11rb::connect(None).map(|(connection, _)| connection));
    glib::spawn_future_local(glib::clone!(
        #[strong]
        server,
        async move {
            match connect.await {
                Ok(Ok(connection)) => {
                    server.replace(Some(connection));
                }
                Ok(Err(error)) => tracing::warn!("The pointer lock failed: {error}"),
                Err(_) => {}
            }
        }
    ));

    let tracker = Rc::new(Cell::new(Warp::default()));
    let motion = gtk::EventControllerMotion::new();
    motion.connect_motion(move |motion, x, y| {
        let Some(widget) = motion.widget() else {
            return;
        };
        let size = (f64::from(widget.width()), f64::from(widget.height()));
        let mut warp = tracker.get();
        let (moved, needs_warp) = warp.motion((x, y), size);
        if needs_warp
            && let Some(connection) = &*server.borrow()
            && let Some((x, y)) = in_window(&widget, size.0 / 2.0, size.1 / 2.0)
        {
            let sent = connection
                .warp_pointer(x11rb::NONE, window, 0, 0, 0, 0, x, y)
                .is_ok_and(|_| connection.flush().is_ok());
            warp.is_waiting = sent;
        }
        tracker.set(warp);
        if moved != (0.0, 0.0) {
            on_motion(moved.0, moved.1);
        }
    });
    widget.add_controller(motion.clone());
    Backend::X11 {
        motion,
        widget: widget.downgrade(),
    }
}

/// A point of a widget in the pixels of its window.
fn in_window(widget: &gtk::Widget, x: f64, y: f64) -> Option<(i16, i16)> {
    let native = widget.native()?;
    let point = graphene::Point::new(x as f32, y as f32);
    let point = widget.compute_point(&native, &point)?;
    let (left, top) = native.surface_transform();
    let scale = native.surface()?.scale();
    let pixel = |at: f32, edge: f64| ((f64::from(at) + edge) * scale).round() as i16;
    Some((pixel(point.x(), left), pixel(point.y(), top)))
}

#[derive(Clone, Copy, Debug, Default)]
struct Warp {
    last: Option<(f64, f64)>,
    /// The pointer was sent to the middle, but older events can come first.
    is_waiting: bool,
}

impl Warp {
    /// Returns how far the mouse moved, and whether the pointer has to go back
    /// to the middle.
    fn motion(&mut self, at: (f64, f64), size: (f64, f64)) -> ((f64, f64), bool) {
        let middle = (size.0 / 2.0, size.1 / 2.0);
        let distance = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
        let last = self.last.unwrap_or(at);
        let from = if self.is_waiting && distance(at, middle) < distance(at, last) {
            self.is_waiting = false;
            middle
        } else {
            last
        };
        self.last = Some(at);
        let is_far =
            (at.0 - middle.0).abs() > size.0 / 4.0 || (at.1 - middle.1).abs() > size.1 / 4.0;
        ((at.0 - from.0, at.1 - from.1), is_far && !self.is_waiting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_back_to_the_middle_is_not_a_motion() {
        let size = (400.0, 400.0);
        let mut warp = Warp::default();
        assert_eq!(warp.motion((200.0, 200.0), size), ((0.0, 0.0), false));
        assert_eq!(warp.motion((210.0, 195.0), size), ((10.0, -5.0), false));
        assert_eq!(warp.motion((350.0, 200.0), size), ((140.0, 5.0), true));
        warp.is_waiting = true;
        // Still on its way.
        assert_eq!(warp.motion((355.0, 200.0), size), ((5.0, 0.0), false));
        // It arrived, and moved a bit since then.
        assert_eq!(warp.motion((203.0, 200.0), size), ((3.0, 0.0), false));
        assert_eq!(warp.motion((200.0, 200.0), size), ((-3.0, 0.0), false));
    }
}
