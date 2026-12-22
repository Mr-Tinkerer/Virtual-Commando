// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Our own event loop for libvirt.
//!
//! libvirt's default one runs GLib's default main context, which is also
//! GTK's. Its thread would sometimes run the app's own callbacks, and GTK's
//! thread would run libvirt's. This one shares nothing with GLib.
//!
//! libvirt can call the functions it registers from any thread, also from
//! inside a callback, so no callback may run while the state is locked.
#![allow(unsafe_code)]

use std::ffi::{c_int, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use virt::sys;

type HandleCallback = unsafe extern "C" fn(c_int, c_int, c_int, *mut c_void);
type TimerCallback = unsafe extern "C" fn(c_int, *mut c_void);

static LOOP: OnceLock<EventLoop> = OnceLock::new();

/// Starts the loop on its own thread, for every connection of the app. libvirt
/// only accepts one event loop, so this must be called once.
pub fn start() -> io::Result<()> {
    let event_loop = EventLoop::new()?;
    assert!(LOOP.set(event_loop).is_ok(), "started twice");
    // SAFETY: the functions have the signatures libvirt expects, and use a loop
    // that is never freed.
    unsafe {
        sys::virEventRegisterImpl(
            Some(add_handle),
            Some(update_handle),
            Some(remove_handle),
            Some(add_timer),
            Some(update_timer),
            Some(remove_timer),
        );
    }
    thread::Builder::new()
        .name("vc-libvirt-events".into())
        .spawn(|| {
            loop {
                if let Err(error) = registered().run_once() {
                    tracing::error!("libvirt's event loop failed: {error}");
                    // Do not use a whole CPU core if it keeps failing.
                    thread::sleep(Duration::from_millis(100));
                }
            }
        })?;
    Ok(())
}

fn registered() -> &'static EventLoop {
    LOOP.get().expect("set before libvirt knows the functions")
}

struct EventLoop {
    state: Mutex<State>,
    /// An eventfd that interrupts the wait after a change.
    wake: File,
}

#[derive(Default)]
struct State {
    last_id: c_int,
    handles: Vec<Handle>,
    timers: Vec<Timer>,
    /// Data of what was removed. Only `run_once` frees it, so it stays valid
    /// during a callback, and libvirt never sees it freed inside its call to
    /// remove something, which could deadlock.
    removed: Vec<Data>,
}

/// What libvirt gave us for its callback, and how to free it.
#[derive(Clone, Copy)]
struct Data {
    opaque: *mut c_void,
    free: sys::virFreeCallback,
}

// SAFETY: libvirt expects the thread of the event loop to use and free it.
unsafe impl Send for Data {}

struct Handle {
    id: c_int,
    fd: c_int,
    /// `virEventHandleType` flags. 0 pauses it.
    events: c_int,
    callback: HandleCallback,
    data: Data,
}

struct Timer {
    id: c_int,
    /// `None` pauses it.
    interval: Option<Duration>,
    due: Instant,
    callback: TimerCallback,
    data: Data,
}

impl Timer {
    fn set_interval(&mut self, milliseconds: c_int) {
        let interval = u64::try_from(milliseconds).ok();
        self.interval = interval.map(Duration::from_millis);
        self.restart();
    }

    fn restart(&mut self) {
        self.due = Instant::now() + self.interval.unwrap_or_default();
    }
}

impl State {
    fn next_id(&mut self) -> c_int {
        self.last_id += 1;
        self.last_id
    }
}

impl EventLoop {
    fn new() -> io::Result<Self> {
        // SAFETY: it has no pointers. The result is checked before it is owned.
        let wake = unsafe {
            let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            File::from_raw_fd(fd)
        };
        Ok(Self {
            state: Mutex::default(),
            wake,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the state, and makes the loop look at it again.
    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let result = change(&mut self.state());
        // It can only fail if the loop is already due to wake up.
        let _ = (&self.wake).write(&1u64.to_ne_bytes());
        result
    }

    fn add_handle(&self, fd: c_int, events: c_int, callback: HandleCallback, data: Data) -> c_int {
        self.change(|state| {
            let id = state.next_id();
            state.handles.push(Handle {
                id,
                fd,
                events,
                callback,
                data,
            });
            id
        })
    }

    fn update_handle(&self, id: c_int, events: c_int) {
        self.change(|state| {
            if let Some(handle) = state.handles.iter_mut().find(|handle| handle.id == id) {
                handle.events = events;
            }
        });
    }

    fn remove_handle(&self, id: c_int) -> bool {
        self.change(|state| {
            let index = state.handles.iter().position(|handle| handle.id == id);
            let removed = index.map(|index| state.handles.remove(index).data);
            state.removed.extend(removed);
            removed.is_some()
        })
    }

    fn add_timer(&self, interval: c_int, callback: TimerCallback, data: Data) -> c_int {
        self.change(|state| {
            let id = state.next_id();
            let mut timer = Timer {
                id,
                interval: None,
                due: Instant::now(),
                callback,
                data,
            };
            timer.set_interval(interval);
            state.timers.push(timer);
            id
        })
    }

    fn update_timer(&self, id: c_int, interval: c_int) {
        self.change(|state| {
            if let Some(timer) = state.timers.iter_mut().find(|timer| timer.id == id) {
                timer.set_interval(interval);
            }
        });
    }

    fn remove_timer(&self, id: c_int) -> bool {
        self.change(|state| {
            let index = state.timers.iter().position(|timer| timer.id == id);
            let removed = index.map(|index| state.timers.remove(index).data);
            state.removed.extend(removed);
            removed.is_some()
        })
    }

    /// Waits until something happens, and runs the callbacks for it. Only one
    /// thread may call this.
    fn run_once(&self) -> io::Result<()> {
        self.free_removed();

        let (ids, mut fds, timeout) = self.what_to_wait_for();
        // SAFETY: the pointer and length are of the same live vector.
        let count = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if count < 0 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::Interrupted => Ok(()),
                _ => Err(error),
            };
        }
        // Reading resets it. It fails when there was nothing to read.
        let _ = (&self.wake).read(&mut [0; 8]);

        self.run_timers();
        for (id, fd) in ids.into_iter().zip(&fds[1..]) {
            self.run_handle(id, from_poll(fd.revents));
        }
        Ok(())
    }

    fn free_removed(&self) {
        let removed = std::mem::take(&mut self.state().removed);
        for Data { opaque, free } in removed {
            if let Some(free) = free {
                // SAFETY: libvirt gave us both for this. Nothing uses the data
                // anymore, because this is the thread that runs the callbacks.
                unsafe { free(opaque) };
            }
        }
    }

    /// The IDs of the handles, what to poll (`wake`, and then those handles),
    /// and the timeout for `poll` in milliseconds.
    fn what_to_wait_for(&self) -> (Vec<c_int>, Vec<libc::pollfd>, c_int) {
        let state = self.state();
        let mut ids = Vec::new();
        let mut fds = vec![libc::pollfd {
            fd: self.wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        for handle in state.handles.iter().filter(|handle| handle.events != 0) {
            ids.push(handle.id);
            fds.push(libc::pollfd {
                fd: handle.fd,
                events: to_poll(handle.events),
                revents: 0,
            });
        }
        let running = state.timers.iter().filter(|timer| timer.interval.is_some());
        let timeout = match running.map(|timer| timer.due).min() {
            // Rounded up, or it would wake up just too early.
            Some(due) => due
                .saturating_duration_since(Instant::now())
                .as_micros()
                .div_ceil(1000)
                .try_into()
                .unwrap_or(c_int::MAX),
            None => -1,
        };
        (ids, fds, timeout)
    }

    fn run_timers(&self) {
        let now = Instant::now();
        let is_due = |timer: &Timer| timer.interval.is_some() && timer.due <= now;
        let due: Vec<c_int> = {
            let state = self.state();
            let due = state.timers.iter().filter(|timer| is_due(timer));
            due.map(|timer| timer.id).collect()
        };
        for id in due {
            // An earlier callback can have changed or removed it.
            let found = {
                let mut state = self.state();
                let timer = state.timers.iter_mut().find(|timer| timer.id == id);
                timer.filter(|timer| is_due(timer)).map(|timer| {
                    timer.restart();
                    (timer.callback, timer.data)
                })
            };
            if let Some((callback, data)) = found {
                // SAFETY: libvirt gave us both for this, and the data is only
                // freed by this thread, later.
                unsafe { callback(id, data.opaque) };
            }
        }
    }

    fn run_handle(&self, id: c_int, events: c_int) {
        // As for timers.
        let found = {
            let state = self.state();
            let handle = state.handles.iter().find(|handle| handle.id == id);
            handle.and_then(|handle| {
                // These two are reported without asking for them.
                let always = sys::VIR_EVENT_HANDLE_ERROR | sys::VIR_EVENT_HANDLE_HANGUP;
                let events = events & (handle.events | always as c_int);
                (handle.events != 0 && events != 0).then_some((
                    handle.callback,
                    handle.fd,
                    events,
                    handle.data,
                ))
            })
        };
        if let Some((callback, fd, events, data)) = found {
            // SAFETY: as for timers.
            unsafe { callback(id, fd, events, data.opaque) };
        }
    }
}

const POLL_FLAGS: [(sys::virEventHandleType, i16); 5] = [
    (sys::VIR_EVENT_HANDLE_READABLE, libc::POLLIN),
    (sys::VIR_EVENT_HANDLE_WRITABLE, libc::POLLOUT),
    (sys::VIR_EVENT_HANDLE_ERROR, libc::POLLERR),
    // The file descriptor is not open.
    (sys::VIR_EVENT_HANDLE_ERROR, libc::POLLNVAL),
    (sys::VIR_EVENT_HANDLE_HANGUP, libc::POLLHUP),
];

fn to_poll(events: c_int) -> i16 {
    let set = POLL_FLAGS
        .iter()
        .filter(|(event, _)| events & *event as c_int != 0);
    set.fold(0, |flags, (_, flag)| flags | flag)
}

fn from_poll(flags: i16) -> c_int {
    let set = POLL_FLAGS.iter().filter(|(_, flag)| flags & flag != 0);
    set.fold(0, |events, (event, _)| events | *event as c_int)
}

// The functions that libvirt calls.

unsafe extern "C" fn add_handle(
    fd: c_int,
    events: c_int,
    callback: sys::virEventHandleCallback,
    opaque: *mut c_void,
    free: sys::virFreeCallback,
) -> c_int {
    match callback {
        Some(callback) => registered().add_handle(fd, events, callback, Data { opaque, free }),
        None => -1,
    }
}

unsafe extern "C" fn update_handle(id: c_int, events: c_int) {
    registered().update_handle(id, events);
}

unsafe extern "C" fn remove_handle(id: c_int) -> c_int {
    if registered().remove_handle(id) {
        0
    } else {
        -1
    }
}

unsafe extern "C" fn add_timer(
    interval: c_int,
    callback: sys::virEventTimeoutCallback,
    opaque: *mut c_void,
    free: sys::virFreeCallback,
) -> c_int {
    match callback {
        Some(callback) => registered().add_timer(interval, callback, Data { opaque, free }),
        None => -1,
    }
}

unsafe extern "C" fn update_timer(id: c_int, interval: c_int) {
    registered().update_timer(id, interval);
}

unsafe extern "C" fn remove_timer(id: c_int) -> c_int {
    if registered().remove_timer(id) { 0 } else { -1 }
}

#[cfg(test)]
mod tests {
    use std::io::{PipeReader, PipeWriter, pipe};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};

    use super::*;

    const READABLE: c_int = sys::VIR_EVENT_HANDLE_READABLE as c_int;
    const HANGUP: c_int = sys::VIR_EVENT_HANDLE_HANGUP as c_int;

    /// What the callbacks saw.
    struct Seen {
        event_loop: EventLoop,
        calls: AtomicI32,
        events: AtomicI32,
        is_freed: AtomicBool,
        /// Something the callback should remove.
        remove: AtomicI32,
    }

    impl Seen {
        fn new() -> Self {
            Self {
                event_loop: EventLoop::new().unwrap(),
                calls: AtomicI32::new(0),
                events: AtomicI32::new(0),
                is_freed: AtomicBool::new(false),
                remove: AtomicI32::new(0),
            }
        }

        fn data(&self) -> Data {
            Data {
                opaque: std::ptr::from_ref(self).cast_mut().cast(),
                free: Some(on_free),
            }
        }

        fn watch(&self, fd: &impl AsRawFd) -> c_int {
            self.event_loop
                .add_handle(fd.as_raw_fd(), READABLE, on_handle, self.data())
        }

        fn add_timer(&self, interval: c_int) -> c_int {
            self.event_loop.add_timer(interval, on_timer, self.data())
        }

        /// Runs what is ready, without waiting for more.
        fn run(&self) -> i32 {
            self.calls.store(0, SeqCst);
            self.event_loop.change(|_| ());
            self.event_loop.run_once().unwrap();
            self.calls.load(SeqCst)
        }

        fn called(&self) {
            assert!(!self.is_freed.load(SeqCst), "used after it was freed");
            self.calls.fetch_add(1, SeqCst);
            let id = self.remove.swap(0, SeqCst);
            if id != 0 {
                assert!(self.event_loop.remove_handle(id) || self.event_loop.remove_timer(id));
                assert!(!self.is_freed.load(SeqCst), "freed during the callback");
            }
        }
    }

    unsafe extern "C" fn on_handle(_: c_int, _: c_int, events: c_int, opaque: *mut c_void) {
        let seen = unsafe { &*opaque.cast::<Seen>() };
        seen.events.store(events, SeqCst);
        seen.called();
    }

    unsafe extern "C" fn on_timer(_: c_int, opaque: *mut c_void) {
        unsafe { &*opaque.cast::<Seen>() }.called();
    }

    unsafe extern "C" fn on_free(opaque: *mut c_void) {
        let seen = unsafe { &*opaque.cast::<Seen>() };
        assert!(!seen.is_freed.swap(true, SeqCst), "freed twice");
    }

    fn readable_pipe() -> (PipeReader, PipeWriter) {
        let (reader, mut writer) = pipe().unwrap();
        writer.write_all(b"x").unwrap();
        (reader, writer)
    }

    #[test]
    fn handles_report_only_what_is_asked_for() {
        let seen = Seen::new();
        let (reader, mut writer) = pipe().unwrap();
        let id = seen.watch(&reader);
        assert_eq!(seen.run(), 0);

        writer.write_all(b"x").unwrap();
        assert_eq!(seen.run(), 1);
        assert_eq!(seen.events.load(SeqCst), READABLE);

        seen.event_loop.update_handle(id, 0);
        assert_eq!(seen.run(), 0);
        seen.event_loop.update_handle(id, READABLE);
        drop(writer);
        assert_eq!(seen.run(), 1);
        assert_eq!(seen.events.load(SeqCst), READABLE | HANGUP);
    }

    #[test]
    fn removed_handles_are_freed_once_and_later() {
        let seen = Seen::new();
        let (reader, _writer) = readable_pipe();
        let id = seen.watch(&reader);
        assert!(seen.event_loop.remove_handle(id));
        assert!(!seen.event_loop.remove_handle(id));
        assert!(!seen.is_freed.load(SeqCst));
        assert_eq!(seen.run(), 0);
        assert!(seen.is_freed.load(SeqCst));
        assert_eq!(seen.run(), 0);
    }

    #[test]
    fn a_callback_can_remove_itself() {
        let seen = Seen::new();
        let (reader, _writer) = readable_pipe();
        seen.remove.store(seen.watch(&reader), SeqCst);
        assert_eq!(seen.run(), 1);
        assert_eq!(seen.run(), 0);
        assert!(seen.is_freed.load(SeqCst));
    }

    #[test]
    fn a_callback_can_remove_another_that_is_ready() {
        let seen = Seen::new();
        let (reader, _writer) = readable_pipe();
        seen.add_timer(0);
        seen.remove.store(seen.watch(&reader), SeqCst);
        assert_eq!(seen.run(), 1, "only the timer");
    }

    #[test]
    fn timers_repeat_until_they_are_paused() {
        let seen = Seen::new();
        let id = seen.add_timer(-1);
        assert_eq!(seen.run(), 0);

        seen.event_loop.update_timer(id, 0);
        assert_eq!(seen.run(), 1);
        assert_eq!(seen.run(), 1);

        seen.event_loop.update_timer(id, 3_600_000);
        assert_eq!(seen.run(), 0);
        assert!(seen.event_loop.remove_timer(id));
        assert_eq!(seen.run(), 0);
        assert!(seen.is_freed.load(SeqCst));
    }

    #[test]
    fn it_waits_for_the_next_timer() {
        let seen = Seen::new();
        let start = Instant::now();
        seen.add_timer(30);
        while seen.calls.load(SeqCst) == 0 {
            seen.event_loop.run_once().unwrap();
        }
        assert!(start.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn changes_from_another_thread_interrupt_the_wait() {
        let seen = Seen::new();
        thread::scope(|scope| {
            scope.spawn(|| {
                while seen.calls.load(SeqCst) == 0 {
                    seen.event_loop.run_once().unwrap();
                }
            });
            thread::sleep(Duration::from_millis(20));
            seen.add_timer(0);
        });
    }
}
