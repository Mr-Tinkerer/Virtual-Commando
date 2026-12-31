// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Keeps the pointer inside the console, or holds it in place and tells how far
//! the mouse moved. Guests without an absolute pointer need the latter. GTK has
//! nothing for either, so this talks to the compositor or the X server itself.

use std::cell::{Cell, RefCell};
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::time::Duration;

use gdk_wayland::prelude::*;
use gdk_wayland::{WaylandDevice, WaylandDisplay, WaylandSurface};
use gdk_x11::X11Surface;
use gtk::prelude::*;
use gtk::{gio, glib, graphene};
use wayland_client::protocol::{
    wl_callback, wl_compositor, wl_pointer, wl_region, wl_registry, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::pointer_constraints::zv1::client::{
    zwp_confined_pointer_v1::{self, ZwpConfinedPointerV1},
    zwp_locked_pointer_v1::{self, ZwpLockedPointerV1},
    zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
};
use wayland_protocols::wp::relative_pointer::zv1::client::{
    zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
    zwp_relative_pointer_v1::{self, ZwpRelativePointerV1},
};
use x11rb::connection::Connection as _;
use x11rb::protocol::xfixes::{BarrierDirections, ConnectionExt as _};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::view::ConsoleView;

/// How long GTK may need to give the console its place in a resized window.
const LAYOUT_TIME: Duration = Duration::from_millis(100);

type OnMotion = Rc<dyn Fn(f64, f64)>;
type OnFree = Rc<dyn Fn()>;

/// The pointer is free again when this is dropped.
pub struct PointerLock(Backend);

/// How much the pointer can still do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LockKind {
    /// It moves inside this part of the window's surface. Some Wayland
    /// compositors then also leave mouse buttons with a modifier to the
    /// window, such as Super and the left button, which otherwise move the
    /// window itself.
    Confined(graphene::Rect),
    /// It stays in place, and only the distance is known. On Wayland, that
    /// starts when it is in this part of the window's surface.
    Locked(graphene::Rect),
}

enum Backend {
    Wayland {
        source: Option<glib::SourceId>,
        connection: Connection,
        state: Rc<RefCell<(EventQueue<Wayland>, Wayland)>>,
    },
    X11 {
        motion: gtk::EventControllerMotion,
        handlers: Vec<glib::SignalHandlerId>,
    },
    /// The X server removes the barriers when the connection ends.
    X11Barriers {
        _connection: Rc<RefCell<Option<RustConnection>>>,
    },
}

impl PointerLock {
    /// `on_motion` gets the distance that the mouse moved. `on_free` runs when
    /// a Wayland compositor stops holding the pointer by itself, and may drop
    /// the lock.
    pub fn new(
        view: &ConsoleView,
        kind: LockKind,
        on_motion: impl Fn(f64, f64) + 'static,
        on_free: impl Fn() + 'static,
    ) -> Option<Self> {
        let surface = view.native()?.surface()?;
        let on_motion: OnMotion = Rc::new(on_motion);
        if let Some(surface) = surface.downcast_ref::<WaylandSurface>() {
            wayland_lock(surface, kind, on_motion, Rc::new(on_free)).map(Self)
        } else {
            let surface = surface.downcast_ref::<X11Surface>()?;
            Some(Self(match kind {
                LockKind::Confined(area) => x11_confine(surface, area),
                LockKind::Locked(_) => x11_lock(view, surface, on_motion),
            }))
        }
    }

    /// Whether the pointer has to be over the console first. A Wayland
    /// compositor may hold a pointer that is somewhere else in the window, and
    /// does not say where. A click would press the button of the app there.
    pub fn needs_pointer(view: &ConsoleView) -> bool {
        let surface = view.native().and_then(|native| native.surface());
        surface.is_some_and(|surface| surface.is::<WaylandSurface>())
    }

    /// Whether a Wayland compositor holds the pointer right now. It rounds the
    /// position, so the pointer can then still be up to half a pixel outside of
    /// the console, where GTK says that it left.
    pub fn is_held(&self) -> bool {
        match &self.0 {
            Backend::Wayland { state, .. } => state.try_borrow().is_ok_and(|state| state.1.is_held),
            Backend::X11 { .. } | Backend::X11Barriers { .. } => false,
        }
    }

    /// Whether a lock finds out itself where the console is.
    pub fn follows_view(&self) -> bool {
        matches!(self.0, Backend::X11 { .. })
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
            Backend::X11 { motion, handlers } => {
                for handler in handlers.drain(..) {
                    motion.disconnect(handler);
                }
            }
            Backend::X11Barriers { .. } => {}
        }
    }
}

struct Wayland {
    kind: LockKind,
    surface: wl_surface::WlSurface,
    pointer: wl_pointer::WlPointer,
    compositor: Option<wl_compositor::WlCompositor>,
    constraints: Option<ZwpPointerConstraintsV1>,
    relative: Option<ZwpRelativePointerManagerV1>,
    lock: Option<ZwpLockedPointerV1>,
    confinement: Option<ZwpConfinedPointerV1>,
    motion: Option<ZwpRelativePointerV1>,
    /// Motions also come before that.
    is_held: bool,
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

fn wayland_lock(
    surface: &WaylandSurface,
    kind: LockKind,
    on_motion: OnMotion,
    on_free: OnFree,
) -> Option<Backend> {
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
            compositor: None,
            constraints: None,
            relative: None,
            lock: None,
            confinement: None,
            motion: None,
            is_held: false,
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
                let (moved, was_freed) = {
                    let Ok(mut state) = state.try_borrow_mut() else {
                        return glib::ControlFlow::Continue;
                    };
                    let (queue, wayland) = &mut *state;
                    let was_held = wayland.is_held;
                    if let Err(error) = queue.dispatch_pending(wayland) {
                        tracing::warn!("The pointer lock failed: {error}");
                        return glib::ControlFlow::Break;
                    }
                    let moved = std::mem::take(&mut wayland.moved);
                    (moved, was_held && !wayland.is_held)
                };
                let _ = connection.flush();
                if moved != (0.0, 0.0) {
                    on_motion(moved.0, moved.1);
                }
                if was_freed {
                    on_free();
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
        } else if interface == wl_compositor::WlCompositor::interface().name {
            state.compositor = Some(registry.bind(name, 1, queue, ()));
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
        let (LockKind::Confined(area) | LockKind::Locked(area)) = state.kind;
        let region = state.compositor.as_ref().map(|compositor| {
            let region = compositor.create_region(queue, ());
            let (left, top, right, bottom) = edges(&area, 1.0);
            region.add(left, top, right - left, bottom - top);
            region
        });
        let confines = matches!(state.kind, LockKind::Confined(_));
        if confines {
            let confined =
                constraints.confine_pointer(surface, pointer, region.as_ref(), lifetime, queue, ());
            state.confinement = Some(confined);
        } else {
            let locked =
                constraints.lock_pointer(surface, pointer, region.as_ref(), lifetime, queue, ());
            state.lock = Some(locked);
        }
        if let Some(region) = region {
            region.destroy();
        }
        if confines {
            return;
        }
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
        if let zwp_relative_pointer_v1::Event::RelativeMotion { dx, dy, .. } = event
            && state.is_held
        {
            state.moved.0 += dx;
            state.moved.1 += dy;
        }
    }
}

impl Dispatch<ZwpLockedPointerV1, ()> for Wayland {
    fn event(
        state: &mut Self,
        _: &ZwpLockedPointerV1,
        event: zwp_locked_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_locked_pointer_v1::Event::Locked => state.is_held = true,
            zwp_locked_pointer_v1::Event::Unlocked => state.is_held = false,
            _ => {}
        }
    }
}

impl Dispatch<ZwpConfinedPointerV1, ()> for Wayland {
    fn event(
        state: &mut Self,
        _: &ZwpConfinedPointerV1,
        event: zwp_confined_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_confined_pointer_v1::Event::Confined => state.is_held = true,
            zwp_confined_pointer_v1::Event::Unconfined => state.is_held = false,
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(Wayland: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(Wayland: ignore wl_region::WlRegion);
wayland_client::delegate_noop!(Wayland: ignore ZwpPointerConstraintsV1);
wayland_client::delegate_noop!(Wayland: ignore ZwpRelativePointerManagerV1);

/// The whole pixels inside `area`: left, top, right and bottom.
fn edges(area: &graphene::Rect, scale: f64) -> (i32, i32, i32, i32) {
    let first = |at: f32| (f64::from(at) * scale).ceil() as i32;
    let end = |at: f32| (f64::from(at) * scale).floor() as i32;
    (
        first(area.x()),
        first(area.y()),
        end(area.x() + area.width()),
        end(area.y() + area.height()),
    )
}

/// Four walls that only let the pointer in. They stay where they are if
/// something moves the window meanwhile.
fn x11_confine(surface: &X11Surface, area: graphene::Rect) -> Backend {
    let window = surface.xid() as u32;
    let edges = edges(&area, surface.scale());
    let connection = Rc::new(RefCell::new(None));
    let building = gio::spawn_blocking(move || x11_barriers(window, edges));
    let place = Rc::downgrade(&connection);
    glib::spawn_future_local(async move {
        match building.await {
            Ok(Ok(barriers)) => {
                // It is over already if nobody waits for it.
                if let Some(place) = place.upgrade() {
                    place.replace(Some(barriers));
                }
            }
            Ok(Err(error)) => tracing::warn!("could not keep the pointer inside: {error}"),
            Err(_) => {}
        }
    });
    Backend::X11Barriers {
        _connection: connection,
    }
}

type X11Error = Box<dyn std::error::Error + Send + Sync>;

fn x11_barriers(
    window: u32,
    (left, top, right, bottom): (i32, i32, i32, i32),
) -> Result<RustConnection, X11Error> {
    let (connection, _) = x11rb::connect(None)?;
    connection.xfixes_query_version(5, 0)?.reply()?;
    let root = connection.get_geometry(window)?.reply()?.root;
    let origin = connection
        .translate_coordinates(window, root, 0, 0)?
        .reply()?;
    // Parts of the window can be outside the screen.
    let x = |at: i32| (i32::from(origin.dst_x) + at).clamp(0, i32::from(u16::MAX)) as u16;
    let y = |at: i32| (i32::from(origin.dst_y) + at).clamp(0, i32::from(u16::MAX)) as u16;
    let (left, top, right, bottom) = (x(left), y(top), x(right), y(bottom));
    for (x1, y1, x2, y2, way_in) in [
        (left, top, left, bottom, BarrierDirections::POSITIVE_X),
        (right, top, right, bottom, BarrierDirections::NEGATIVE_X),
        (left, top, right, top, BarrierDirections::POSITIVE_Y),
        (left, bottom, right, bottom, BarrierDirections::NEGATIVE_Y),
    ] {
        let barrier = connection.generate_id()?;
        connection
            .xfixes_create_pointer_barrier(barrier, window, x1, y1, x2, y2, way_in, &[])?
            .check()?;
    }
    Ok(connection)
}

/// X11 has no lock. The pointer goes back to the middle of what can be seen of
/// the console before it gets out.
fn x11_lock(view: &ConsoleView, surface: &X11Surface, on_motion: OnMotion) -> Backend {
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
    let send_to = Rc::new(glib::clone!(
        #[strong]
        tracker,
        move |view: &ConsoleView, target: (f64, f64)| {
            let scale = view.pixel_scale();
            let pixel = |at: f64| (at * scale).round() as i16;
            let (x, y) = (pixel(target.0), pixel(target.1));
            let is_sent = server.borrow().as_ref().is_some_and(|connection| {
                connection
                    .warp_pointer(x11rb::NONE, window, 0, 0, 0, 0, x, y)
                    .is_ok_and(|_| connection.flush().is_ok())
            });
            let mut warp = tracker.get();
            warp.sent_to = is_sent.then_some(target);
            tracker.set(warp);
        }
    ));
    // A new controller would not notice that a pointer which is there already
    // leaves.
    let motion = view.pointer_controller();
    let moves = motion.connect_motion(glib::clone!(
        #[strong]
        send_to,
        move |motion, x, y| {
            let Some(view) = motion.widget().and_downcast::<ConsoleView>() else {
                return;
            };
            let Some((at, area)) = in_window(&view, x, y).zip(view.visible_area()) else {
                return;
            };
            let mut warp = tracker.get();
            let (moved, target) = warp.motion(at, &area);
            tracker.set(warp);
            if let Some(target) = target {
                send_to(&view, target);
            }
            if moved != (0.0, 0.0) {
                on_motion(moved.0, moved.1);
            }
        }
    ));
    // A fast mouse can still get out, and the visible part can become smaller.
    // There are no motions outside.
    let leaves = motion.connect_leave(move |motion| {
        let Some(view) = motion.widget().and_downcast::<ConsoleView>() else {
            return;
        };
        let middle = |view: &ConsoleView| view.visible_area().map(|area| middle_of(&area));
        let old = middle(&view);
        if let Some(target) = old {
            send_to(&view, target);
        }
        // If the window became smaller, GTK does not know the new middle yet.
        glib::timeout_add_local_once(
            LAYOUT_TIME,
            glib::clone!(
                #[weak]
                view,
                #[weak]
                send_to,
                move || {
                    // This does not run if the lock ended meanwhile.
                    if let Some(target) = middle(&view).filter(|new| Some(*new) != old) {
                        send_to(&view, target);
                    }
                }
            ),
        );
    });
    Backend::X11 {
        motion,
        handlers: vec![moves, leaves],
    }
}

/// A point of the console in the window's surface. Unlike in the console, it
/// stays the same when the console is scrolled.
fn in_window(view: &ConsoleView, x: f64, y: f64) -> Option<(f64, f64)> {
    let native = view.native()?;
    let point = graphene::Point::new(x as f32, y as f32);
    let point = view.compute_point(&native, &point)?;
    let (left, top) = native.surface_transform();
    Some((f64::from(point.x()) + left, f64::from(point.y()) + top))
}

fn middle_of(area: &graphene::Rect) -> (f64, f64) {
    let middle = area.center();
    (f64::from(middle.x()), f64::from(middle.y()))
}

#[derive(Clone, Copy, Debug, Default)]
struct Warp {
    last: Option<(f64, f64)>,
    /// The pointer was sent there, but older events can come first.
    sent_to: Option<(f64, f64)>,
}

impl Warp {
    /// Returns how far the mouse moved, and where the pointer has to go if it
    /// comes close to the edge of `area`, the visible part of the console.
    fn motion(
        &mut self,
        at: (f64, f64),
        area: &graphene::Rect,
    ) -> ((f64, f64), Option<(f64, f64)>) {
        let distance = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
        let last = self.last.unwrap_or(at);
        let arrived = self
            .sent_to
            .take_if(|target| distance(at, *target) < distance(at, last));
        let from = arrived.unwrap_or(last);
        self.last = Some(at);
        let middle = middle_of(area);
        let is_far = (at.0 - middle.0).abs() > f64::from(area.width()) / 4.0
            || (at.1 - middle.1).abs() > f64::from(area.height()) / 4.0;
        let target = (is_far && self.sent_to.is_none()).then_some(middle);
        ((at.0 - from.0, at.1 - from.1), target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_back_to_the_middle_is_not_a_motion() {
        let area = graphene::Rect::new(0.0, 0.0, 400.0, 400.0);
        let middle = Some((200.0, 200.0));
        let mut warp = Warp::default();
        assert_eq!(warp.motion((200.0, 200.0), &area), ((0.0, 0.0), None));
        assert_eq!(warp.motion((210.0, 195.0), &area), ((10.0, -5.0), None));
        assert_eq!(warp.motion((350.0, 200.0), &area), ((140.0, 5.0), middle));
        warp.sent_to = middle;
        // Still on its way.
        assert_eq!(warp.motion((355.0, 200.0), &area), ((5.0, 0.0), None));
        // It arrived, and moved a bit since then.
        assert_eq!(warp.motion((203.0, 200.0), &area), ((3.0, 0.0), None));
        assert_eq!(warp.motion((200.0, 200.0), &area), ((-3.0, 0.0), None));
    }

    #[test]
    fn the_visible_part_can_change_while_the_pointer_goes_back() {
        let area = graphene::Rect::new(100.0, 50.0, 400.0, 200.0);
        let middle = Some((300.0, 150.0));
        let mut warp = Warp::default();
        assert_eq!(warp.motion((420.0, 150.0), &area), ((0.0, 0.0), middle));
        warp.sent_to = middle;
        let smaller = graphene::Rect::new(100.0, 50.0, 100.0, 100.0);
        // It arrives at the old middle, which is too far out now.
        let middle = Some((150.0, 100.0));
        assert_eq!(warp.motion((301.0, 150.0), &smaller), ((1.0, 0.0), middle));
        warp.sent_to = middle;
        assert_eq!(warp.motion((150.0, 102.0), &smaller), ((0.0, 2.0), None));
    }
}
