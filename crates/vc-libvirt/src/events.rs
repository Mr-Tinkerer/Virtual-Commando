// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Safe wrappers for libvirt's events, which the `virt` crate does not have.
//!
//! Each callback only
//! turns its arguments into an `Event` and hands it to the sink, because
//! libvirt drops the connection if its event thread is held up.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_longlong, c_uint, c_ulonglong, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Once};

use virt::connect::Connect;
use virt::error::Error;
use virt::sys;

use crate::{event_loop, raw};

/// Something that happened on the host. It only says what to read again,
/// except for `Closed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Domain { uuid: String, kind: DomainEvent },
    Network { uuid: String },
    StoragePool { uuid: String },
    NodeDevice { name: String },
    Secret { uuid: String },
    Closed(CloseReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DomainEvent {
    Defined,
    Undefined,
    Started,
    Suspended,
    Resumed,
    Stopped,
    ShuttingDown,
    Asleep,
    Crashed,
    /// A lifecycle event newer than this code.
    UnknownLifecycle(c_int),
    Rebooted,
    ClockChanged,
    Watchdog,
    IoError,
    Graphics,
    BlockJob,
    DiskChanged,
    TrayChanged,
    WokeUp,
    MemoryChanged,
    DeviceAdded,
    DeviceRemoved,
    DeviceRemovalFailed,
    TunableChanged,
    AgentChanged,
    JobCompleted,
    MetadataChanged,
    MemoryFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// We closed it ourselves.
    Client,
    /// The service stopped or restarted.
    Ended,
    /// The host stopped answering.
    TimedOut,
    Error,
}

/// Receives events on libvirt's event thread, so it must never block.
pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// Starts the thread that delivers the events of every connection. Must be
/// called before opening a connection. Later calls do nothing.
pub fn start_event_loop() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        // Otherwise libvirt prints every error, besides returning it.
        raw::follow_messages();
        event_loop::start().expect("could not start the libvirt event loop");
    });
}

/// The registered callbacks of one connection. Dropping it removes them, which
/// can talk to the host, so do not drop it on the GTK thread.
pub struct Subscription {
    connect: Connect,
    callbacks: Vec<(Source, c_int)>,
    has_close_callback: bool,
}

#[derive(Clone, Copy, Debug)]
enum Source {
    Domain,
    Network,
    StoragePool,
    NodeDevice,
    Secret,
}

impl Subscription {
    /// Fails if the connection cannot report VMs starting and stopping. Other
    /// kinds of events are skipped when the host does not have them.
    pub fn new(connect: &Connect, sink: Sink) -> Result<Self, Error> {
        let mut subscription = Self {
            connect: connect.clone(),
            callbacks: Vec::new(),
            has_close_callback: false,
        };
        for (id, callback) in domain_callbacks() {
            let result = subscription.register(Source::Domain, id as c_int, callback, &sink);
            if id == sys::VIR_DOMAIN_EVENT_ID_LIFECYCLE {
                result?;
            }
        }
        for (source, id, callback) in other_callbacks() {
            let _ = subscription.register(source, id as c_int, callback, &sink);
        }
        // libvirt accepts this callback on the test driver, but neither keeps
        // nor frees it.
        if connect.driver_type()? != "TEST" {
            subscription.register_close(&sink)?;
        }
        Ok(subscription)
    }

    fn register(
        &mut self,
        source: Source,
        id: c_int,
        callback: Callback,
        sink: &Sink,
    ) -> Result<(), Error> {
        let opaque = into_opaque(sink);
        // SAFETY: the connection is valid while `self.connect` exists. Each
        // callback's real signature is the one libvirt documents for its ID,
        // and libvirt calls it with those arguments. It passes `opaque` to
        // `free_sink` exactly once, after it stops calling the callback.
        let callback_id = unsafe {
            let connect = self.connect.as_ptr();
            let free = Some(free_sink as Free);
            match source {
                Source::Domain => sys::virConnectDomainEventRegisterAny(
                    connect,
                    std::ptr::null_mut(),
                    id,
                    Some(std::mem::transmute::<Callback, DomainCallback>(callback)),
                    opaque,
                    free,
                ),
                Source::Network => sys::virConnectNetworkEventRegisterAny(
                    connect,
                    std::ptr::null_mut(),
                    id,
                    Some(std::mem::transmute::<Callback, NetworkCallback>(callback)),
                    opaque,
                    free,
                ),
                Source::StoragePool => sys::virConnectStoragePoolEventRegisterAny(
                    connect,
                    std::ptr::null_mut(),
                    id,
                    Some(std::mem::transmute::<Callback, StoragePoolCallback>(
                        callback,
                    )),
                    opaque,
                    free,
                ),
                Source::NodeDevice => sys::virConnectNodeDeviceEventRegisterAny(
                    connect,
                    std::ptr::null_mut(),
                    id,
                    Some(std::mem::transmute::<Callback, NodeDeviceCallback>(
                        callback,
                    )),
                    opaque,
                    free,
                ),
                Source::Secret => sys::virConnectSecretEventRegisterAny(
                    connect,
                    std::ptr::null_mut(),
                    id,
                    Some(std::mem::transmute::<Callback, SecretCallback>(callback)),
                    opaque,
                    free,
                ),
            }
        };
        if callback_id < 0 {
            let error = Error::last_error();
            // SAFETY: libvirt only takes over `opaque` when it succeeds.
            unsafe { free_sink(opaque) };
            tracing::debug!("No {source:?} events with ID {id}: {error}");
            return Err(error);
        }
        self.callbacks.push((source, callback_id));
        Ok(())
    }

    fn register_close(&mut self, sink: &Sink) -> Result<(), Error> {
        let opaque = into_opaque(sink);
        // SAFETY: as in `register`.
        let result = unsafe {
            sys::virConnectRegisterCloseCallback(
                self.connect.as_ptr(),
                Some(on_close),
                opaque,
                Some(free_sink),
            )
        };
        if result < 0 {
            let error = Error::last_error();
            // SAFETY: as in `register`.
            unsafe { free_sink(opaque) };
            return Err(error);
        }
        self.has_close_callback = true;
        Ok(())
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // SAFETY: the connection is valid, and the IDs came from it. Failures
        // are normal when the connection is already lost.
        unsafe {
            let connect = self.connect.as_ptr();
            for &(source, id) in &self.callbacks {
                match source {
                    Source::Domain => sys::virConnectDomainEventDeregisterAny(connect, id),
                    Source::Network => sys::virConnectNetworkEventDeregisterAny(connect, id),
                    Source::StoragePool => {
                        sys::virConnectStoragePoolEventDeregisterAny(connect, id)
                    }
                    Source::NodeDevice => sys::virConnectNodeDeviceEventDeregisterAny(connect, id),
                    Source::Secret => sys::virConnectSecretEventDeregisterAny(connect, id),
                };
            }
            if self.has_close_callback {
                sys::virConnectUnregisterCloseCallback(connect, Some(on_close));
            }
        }
    }
}

type Free = unsafe extern "C" fn(*mut c_void);
type DomainCallback = unsafe extern "C" fn(sys::virConnectPtr, sys::virDomainPtr, *mut c_void);
type NetworkCallback = unsafe extern "C" fn(sys::virConnectPtr, sys::virNetworkPtr, *mut c_void);
type StoragePoolCallback =
    unsafe extern "C" fn(sys::virConnectPtr, sys::virStoragePoolPtr, *mut c_void);
type NodeDeviceCallback =
    unsafe extern "C" fn(sys::virConnectPtr, sys::virNodeDevicePtr, *mut c_void);
type SecretCallback = unsafe extern "C" fn(sys::virConnectPtr, sys::virSecretPtr, *mut c_void);

/// A callback with its real signature erased. Only for `register`.
type Callback = unsafe extern "C" fn();

fn into_opaque(sink: &Sink) -> *mut c_void {
    Box::into_raw(Box::new(Arc::clone(sink))).cast()
}

/// # Safety
///
/// `opaque` must come from `into_opaque`, and must not be used afterwards.
unsafe extern "C" fn free_sink(opaque: *mut c_void) {
    // SAFETY: promised by the caller.
    let sink = unsafe { Box::from_raw(opaque.cast::<Sink>()) };
    let _ = catch_unwind(AssertUnwindSafe(|| drop(sink)));
}

/// Builds an event and hands it over. Panics must not reach libvirt's C code.
///
/// # Safety
///
/// `opaque` must come from `into_opaque` and not be freed yet.
unsafe fn deliver(opaque: *mut c_void, event: impl FnOnce() -> Option<Event>) {
    // SAFETY: promised by the caller.
    let sink = unsafe { &*opaque.cast::<Sink>() };
    let result = catch_unwind(AssertUnwindSafe(|| {
        if let Some(event) = event() {
            sink(event);
        }
    }));
    if result.is_err() {
        tracing::error!("A libvirt event handler panicked");
    }
}

const UUID_SIZE: usize = sys::VIR_UUID_STRING_BUFLEN as usize;

fn read_uuid(read: impl FnOnce(*mut c_char) -> c_int) -> Option<String> {
    let mut buffer = [0 as c_char; UUID_SIZE];
    if read(buffer.as_mut_ptr()) < 0 {
        return None;
    }
    let bytes = buffer.map(|byte| byte as u8);
    Some(
        CStr::from_bytes_until_nul(&bytes)
            .ok()?
            .to_str()
            .ok()?
            .into(),
    )
}

/// # Safety
///
/// `domain` must be valid, and `opaque` as for `deliver`.
unsafe fn deliver_domain(domain: sys::virDomainPtr, kind: DomainEvent, opaque: *mut c_void) {
    // SAFETY: promised by the caller. The buffer has the size libvirt needs.
    unsafe {
        deliver(opaque, || {
            let uuid = read_uuid(|buffer| sys::virDomainGetUUIDString(domain, buffer))?;
            Some(Event::Domain { uuid, kind })
        });
    }
}

unsafe extern "C" fn on_domain_lifecycle(
    _connect: sys::virConnectPtr,
    domain: sys::virDomainPtr,
    event: c_int,
    _detail: c_int,
    opaque: *mut c_void,
) -> c_int {
    let kind = match event as sys::virDomainEventType {
        sys::VIR_DOMAIN_EVENT_DEFINED => DomainEvent::Defined,
        sys::VIR_DOMAIN_EVENT_UNDEFINED => DomainEvent::Undefined,
        sys::VIR_DOMAIN_EVENT_STARTED => DomainEvent::Started,
        sys::VIR_DOMAIN_EVENT_SUSPENDED => DomainEvent::Suspended,
        sys::VIR_DOMAIN_EVENT_RESUMED => DomainEvent::Resumed,
        sys::VIR_DOMAIN_EVENT_STOPPED => DomainEvent::Stopped,
        sys::VIR_DOMAIN_EVENT_SHUTDOWN => DomainEvent::ShuttingDown,
        sys::VIR_DOMAIN_EVENT_PMSUSPENDED => DomainEvent::Asleep,
        sys::VIR_DOMAIN_EVENT_CRASHED => DomainEvent::Crashed,
        _ => DomainEvent::UnknownLifecycle(event),
    };
    // SAFETY: libvirt passes a valid domain and our own `opaque`.
    unsafe { deliver_domain(domain, kind, opaque) };
    0
}

/// Defines a callback for a domain event whose arguments are not needed. The
/// types between the domain and `opaque` must match libvirt's, or `opaque`
/// would be read from the wrong place.
macro_rules! domain_callback {
    ($name:ident => $kind:ident, ($($argument:ty),*)) => {
        unsafe extern "C" fn $name(
            _connect: sys::virConnectPtr,
            domain: sys::virDomainPtr,
            $(_: $argument,)*
            opaque: *mut c_void,
        ) {
            // SAFETY: libvirt passes a valid domain and our own `opaque`.
            unsafe { deliver_domain(domain, DomainEvent::$kind, opaque) };
        }
    };
}

type Text = *const c_char;
type Address = *const sys::virDomainEventGraphicsAddress;
type Subject = *const sys::virDomainEventGraphicsSubject;

domain_callback!(on_reboot => Rebooted, ());
domain_callback!(on_clock => ClockChanged, (c_longlong));
domain_callback!(on_watchdog => Watchdog, (c_int));
domain_callback!(on_graphics => Graphics, (c_int, Address, Address, Text, Subject));
domain_callback!(on_block_job => BlockJob, (Text, c_int, c_int));
domain_callback!(on_disk_change => DiskChanged, (Text, Text, Text, c_int));
domain_callback!(on_tray_change => TrayChanged, (Text, c_int));
domain_callback!(on_wakeup => WokeUp, (c_int));
domain_callback!(on_sleep => Asleep, (c_int));
domain_callback!(on_balloon => MemoryChanged, (c_ulonglong));
domain_callback!(on_device_added => DeviceAdded, (Text));
domain_callback!(on_device_removed => DeviceRemoved, (Text));
domain_callback!(on_device_removal_failed => DeviceRemovalFailed, (Text));
domain_callback!(on_tunable => TunableChanged, (sys::virTypedParameterPtr, c_int));
domain_callback!(on_agent => AgentChanged, (c_int, c_int));
domain_callback!(on_job_completed => JobCompleted, (sys::virTypedParameterPtr, c_int));
domain_callback!(on_metadata => MetadataChanged, (c_int, Text));

/// The name of a VM, for the log.
///
/// # Safety
///
/// `domain` must be valid.
unsafe fn domain_name(domain: sys::virDomainPtr) -> Option<String> {
    // SAFETY: promised by the caller. The name is valid as long as the domain.
    unsafe {
        let name = sys::virDomainGetName(domain);
        (!name.is_null()).then(|| CStr::from_ptr(name).to_string_lossy().into_owned())
    }
}

/// The only word about a disk that does not work any more comes with this.
unsafe extern "C" fn on_io_error(
    _connect: sys::virConnectPtr,
    domain: sys::virDomainPtr,
    path: Text,
    device: Text,
    action: c_int,
    reason: Text,
    opaque: *mut c_void,
) {
    // SAFETY: libvirt passes texts that are valid until this returns, or null.
    let text = |text: Text| unsafe {
        let text = (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy());
        text.filter(|text| !text.is_empty())
            .map(|text| text.into_owned())
    };
    let (path, device, reason) = (text(path), text(device), text(reason));
    let action = match action as sys::virDomainEventIOErrorAction {
        sys::VIR_DOMAIN_EVENT_IO_ERROR_NONE => "ignored",
        sys::VIR_DOMAIN_EVENT_IO_ERROR_PAUSE => "VM paused",
        sys::VIR_DOMAIN_EVENT_IO_ERROR_REPORT => "reported to the guest",
        _ => "unknown",
    };
    // SAFETY: libvirt passes a valid domain and our own `opaque`.
    unsafe {
        let vm = domain_name(domain);
        deliver(opaque, || {
            tracing::error!(
                target: "virtual_commando::qemu", vm, device, path, reason, action, "disk error"
            );
            None
        });
        deliver_domain(domain, DomainEvent::IoError, opaque);
    }
}

/// The host's memory is broken.
unsafe extern "C" fn on_memory_failure(
    _connect: sys::virConnectPtr,
    domain: sys::virDomainPtr,
    recipient: c_int,
    action: c_int,
    flags: c_uint,
    opaque: *mut c_void,
) {
    // SAFETY: libvirt passes a valid domain and our own `opaque`.
    unsafe {
        let vm = domain_name(domain);
        deliver(opaque, || {
            tracing::error!(
                target: "virtual_commando::qemu", vm, recipient, action, flags,
                "hardware memory error"
            );
            None
        });
        deliver_domain(domain, DomainEvent::MemoryFailure, opaque);
    }
}

/// Defines a callback for something else than a domain. The rules are the same.
macro_rules! object_callback {
    (
        $name:ident, $pointer:ty, ($($argument:ty),*),
        $event:ident { $field:ident: $read:expr }
    ) => {
        unsafe extern "C" fn $name(
            _connect: sys::virConnectPtr,
            object: $pointer,
            $(_: $argument,)*
            opaque: *mut c_void,
        ) {
            // SAFETY: libvirt passes a valid object and our own `opaque`.
            unsafe {
                deliver(opaque, || Some(Event::$event { $field: $read(object)? }));
            }
        }
    };
}

unsafe fn network_uuid(network: sys::virNetworkPtr) -> Option<String> {
    // SAFETY: the caller passes a valid network.
    read_uuid(|buffer| unsafe { sys::virNetworkGetUUIDString(network, buffer) })
}

unsafe fn pool_uuid(pool: sys::virStoragePoolPtr) -> Option<String> {
    // SAFETY: the caller passes a valid pool.
    read_uuid(|buffer| unsafe { sys::virStoragePoolGetUUIDString(pool, buffer) })
}

unsafe fn secret_uuid(secret: sys::virSecretPtr) -> Option<String> {
    // SAFETY: the caller passes a valid secret.
    read_uuid(|buffer| unsafe { sys::virSecretGetUUIDString(secret, buffer) })
}

unsafe fn device_name(device: sys::virNodeDevicePtr) -> Option<String> {
    // SAFETY: the caller passes a valid device. The name belongs to it, and is
    // copied before the callback returns.
    unsafe {
        let name = sys::virNodeDeviceGetName(device);
        (!name.is_null()).then(|| CStr::from_ptr(name).to_string_lossy().into_owned())
    }
}

object_callback!(
    on_network,
    sys::virNetworkPtr,
    (c_int, c_int),
    Network { uuid: network_uuid }
);
object_callback!(
    on_network_metadata,
    sys::virNetworkPtr,
    (c_int, Text),
    Network { uuid: network_uuid }
);
object_callback!(
    on_pool,
    sys::virStoragePoolPtr,
    (c_int, c_int),
    StoragePool { uuid: pool_uuid }
);
object_callback!(
    on_pool_refresh,
    sys::virStoragePoolPtr,
    (),
    StoragePool { uuid: pool_uuid }
);
object_callback!(
    on_device,
    sys::virNodeDevicePtr,
    (c_int, c_int),
    NodeDevice { name: device_name }
);
object_callback!(
    on_device_update,
    sys::virNodeDevicePtr,
    (),
    NodeDevice { name: device_name }
);
object_callback!(
    on_secret,
    sys::virSecretPtr,
    (c_int, c_int),
    Secret { uuid: secret_uuid }
);
object_callback!(
    on_secret_value,
    sys::virSecretPtr,
    (),
    Secret { uuid: secret_uuid }
);

unsafe extern "C" fn on_close(_connect: sys::virConnectPtr, reason: c_int, opaque: *mut c_void) {
    let reason = match reason as sys::virConnectCloseReason {
        sys::VIR_CONNECT_CLOSE_REASON_CLIENT => CloseReason::Client,
        sys::VIR_CONNECT_CLOSE_REASON_EOF => CloseReason::Ended,
        sys::VIR_CONNECT_CLOSE_REASON_KEEPALIVE => CloseReason::TimedOut,
        _ => CloseReason::Error,
    };
    // SAFETY: libvirt passes our own `opaque`.
    unsafe { deliver(opaque, || Some(Event::Closed(reason))) };
}

/// Erases a callback's signature, after checking it against the type that the
/// bindings generated from libvirt's headers.
macro_rules! checked {
    ($callback:expr, $signature:ident) => {{
        let callback: sys::$signature = Some($callback);
        // SAFETY: both are function pointers. `register` turns it back into a
        // type libvirt knows before anything calls it.
        unsafe { std::mem::transmute::<sys::$signature, Option<Callback>>(callback) }
            .expect("just set")
    }};
}

#[rustfmt::skip]
fn domain_callbacks() -> [(sys::virDomainEventID, Callback); 21] {
    [
        (sys::VIR_DOMAIN_EVENT_ID_LIFECYCLE, checked!(on_domain_lifecycle, virConnectDomainEventCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_REBOOT, checked!(on_reboot, virConnectDomainEventGenericCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_RTC_CHANGE, checked!(on_clock, virConnectDomainEventRTCChangeCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_WATCHDOG, checked!(on_watchdog, virConnectDomainEventWatchdogCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_IO_ERROR_REASON, checked!(on_io_error, virConnectDomainEventIOErrorReasonCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_GRAPHICS, checked!(on_graphics, virConnectDomainEventGraphicsCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_BLOCK_JOB_2, checked!(on_block_job, virConnectDomainEventBlockJobCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_DISK_CHANGE, checked!(on_disk_change, virConnectDomainEventDiskChangeCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_TRAY_CHANGE, checked!(on_tray_change, virConnectDomainEventTrayChangeCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_PMWAKEUP, checked!(on_wakeup, virConnectDomainEventPMWakeupCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_PMSUSPEND, checked!(on_sleep, virConnectDomainEventPMSuspendCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_PMSUSPEND_DISK, checked!(on_sleep, virConnectDomainEventPMSuspendDiskCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_BALLOON_CHANGE, checked!(on_balloon, virConnectDomainEventBalloonChangeCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_DEVICE_ADDED, checked!(on_device_added, virConnectDomainEventDeviceAddedCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_DEVICE_REMOVED, checked!(on_device_removed, virConnectDomainEventDeviceRemovedCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_DEVICE_REMOVAL_FAILED, checked!(on_device_removal_failed, virConnectDomainEventDeviceRemovalFailedCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_TUNABLE, checked!(on_tunable, virConnectDomainEventTunableCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_AGENT_LIFECYCLE, checked!(on_agent, virConnectDomainEventAgentLifecycleCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_JOB_COMPLETED, checked!(on_job_completed, virConnectDomainEventJobCompletedCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_METADATA_CHANGE, checked!(on_metadata, virConnectDomainEventMetadataChangeCallback)),
        (sys::VIR_DOMAIN_EVENT_ID_MEMORY_FAILURE, checked!(on_memory_failure, virConnectDomainEventMemoryFailureCallback)),
    ]
}

#[rustfmt::skip]
fn other_callbacks() -> [(Source, c_uint, Callback); 8] {
    [
        (Source::Network, sys::VIR_NETWORK_EVENT_ID_LIFECYCLE, checked!(on_network, virConnectNetworkEventLifecycleCallback)),
        (Source::Network, sys::VIR_NETWORK_EVENT_ID_METADATA_CHANGE, checked!(on_network_metadata, virConnectNetworkEventMetadataChangeCallback)),
        (Source::StoragePool, sys::VIR_STORAGE_POOL_EVENT_ID_LIFECYCLE, checked!(on_pool, virConnectStoragePoolEventLifecycleCallback)),
        (Source::StoragePool, sys::VIR_STORAGE_POOL_EVENT_ID_REFRESH, checked!(on_pool_refresh, virConnectStoragePoolEventGenericCallback)),
        (Source::NodeDevice, sys::VIR_NODE_DEVICE_EVENT_ID_LIFECYCLE, checked!(on_device, virConnectNodeDeviceEventLifecycleCallback)),
        (Source::NodeDevice, sys::VIR_NODE_DEVICE_EVENT_ID_UPDATE, checked!(on_device_update, virConnectNodeDeviceEventGenericCallback)),
        (Source::Secret, sys::VIR_SECRET_EVENT_ID_LIFECYCLE, checked!(on_secret, virConnectSecretEventLifecycleCallback)),
        (Source::Secret, sys::VIR_SECRET_EVENT_ID_VALUE_CHANGED, checked!(on_secret_value, virConnectSecretEventGenericCallback)),
    ]
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(20);

    #[derive(Default)]
    struct Recorder(Mutex<Vec<Event>>);

    impl Recorder {
        fn sink(self: &Arc<Self>) -> Sink {
            let recorder = Arc::clone(self);
            Arc::new(move |event| recorder.0.lock().unwrap().push(event))
        }

        /// Waits until `count` events match, and returns those that do.
        fn wait<T>(&self, count: usize, matching: impl Fn(&Event) -> Option<T>) -> Vec<T> {
            let deadline = Instant::now() + TIMEOUT;
            loop {
                let found: Vec<T> = self
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .filter_map(&matching)
                    .collect();
                if found.len() >= count {
                    return found;
                }
                assert!(
                    Instant::now() < deadline,
                    "got {:?}",
                    self.0.lock().unwrap()
                );
                thread::sleep(Duration::from_millis(2));
            }
        }
    }

    fn open() -> Connect {
        start_event_loop();
        Connect::open(Some("test:///default")).unwrap()
    }

    fn domain_xml(name: &str) -> String {
        format!(
            "<domain type='test'><name>{name}</name><memory>1024</memory>\
             <os><type>hvm</type></os></domain>"
        )
    }

    #[test]
    fn domain_events_arrive_in_order() {
        let connect = open();
        let recorder = Arc::new(Recorder::default());
        let _subscription = Subscription::new(&connect, recorder.sink()).unwrap();

        let domain = connect.define_domain_xml(&domain_xml("ordered")).unwrap();
        let id = domain.uuid_string().unwrap();
        domain.create().unwrap();
        domain.suspend().unwrap();
        domain.resume().unwrap();
        domain.destroy().unwrap();
        domain.undefine().unwrap();

        let kinds = recorder.wait(6, |event| match event {
            Event::Domain { uuid, kind } if *uuid == id => Some(*kind),
            _ => None,
        });
        assert_eq!(
            kinds,
            [
                DomainEvent::Defined,
                DomainEvent::Started,
                DomainEvent::Suspended,
                DomainEvent::Resumed,
                DomainEvent::Stopped,
                DomainEvent::Undefined,
            ]
        );
    }

    #[test]
    fn metadata_changes_are_reported() {
        let connect = open();
        let recorder = Arc::new(Recorder::default());
        let _subscription = Subscription::new(&connect, recorder.sink()).unwrap();
        let domain = connect.define_domain_xml(&domain_xml("titled")).unwrap();
        let id = domain.uuid_string().unwrap();
        domain
            .set_metadata(
                sys::VIR_DOMAIN_METADATA_TITLE as c_int,
                Some("A title"),
                None,
                None,
                sys::VIR_DOMAIN_AFFECT_CONFIG,
            )
            .unwrap();
        recorder.wait(1, |event| {
            let changed = Event::Domain {
                uuid: id.clone(),
                kind: DomainEvent::MetadataChanged,
            };
            (*event == changed).then_some(())
        });
        domain.undefine().unwrap();
    }

    #[test]
    fn network_and_pool_events_arrive() {
        let connect = open();
        let recorder = Arc::new(Recorder::default());
        let _subscription = Subscription::new(&connect, recorder.sink()).unwrap();

        let network = connect
            .define_network_xml("<network><name>events</name></network>")
            .unwrap();
        let network_id = network.uuid_string().unwrap();
        network.create().unwrap();
        network.destroy().unwrap();
        network.undefine().unwrap();
        recorder.wait(4, |event| {
            matches!(event, Event::Network { uuid } if *uuid == network_id).then_some(())
        });

        let pool = connect
            .define_storage_pool_xml(
                "<pool type='dir'><name>events</name><target><path>/nowhere</path></target></pool>",
                0,
            )
            .unwrap();
        let pool_id = pool.uuid_string().unwrap();
        pool.create(0).unwrap();
        pool.refresh(0).unwrap();
        pool.destroy().unwrap();
        pool.undefine().unwrap();
        recorder.wait(5, |event| {
            matches!(event, Event::StoragePool { uuid } if *uuid == pool_id).then_some(())
        });
    }

    #[test]
    fn dropping_the_subscription_frees_the_sink() {
        let connect = open();
        let recorder = Arc::new(Recorder::default());
        let subscription = Subscription::new(&connect, recorder.sink()).unwrap();
        assert!(Arc::strong_count(&recorder) > 1);
        drop(subscription);

        // libvirt can wait for its event loop before it frees them.
        let deadline = Instant::now() + TIMEOUT;
        while Arc::strong_count(&recorder) > 1 {
            assert!(Instant::now() < deadline, "the callbacks were not freed");
            thread::sleep(Duration::from_millis(2));
        }
    }

    // These do not call libvirt, so Miri can check them.

    #[test]
    fn miri_events_reach_the_sink_until_it_is_freed() {
        let recorder = Arc::new(Recorder::default());
        let opaque = into_opaque(&recorder.sink());
        unsafe {
            on_close(
                std::ptr::null_mut(),
                sys::VIR_CONNECT_CLOSE_REASON_KEEPALIVE as c_int,
                opaque,
            );
            on_close(std::ptr::null_mut(), 1234, opaque);
            free_sink(opaque);
        }
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [
                Event::Closed(CloseReason::TimedOut),
                Event::Closed(CloseReason::Error)
            ]
        );
        assert_eq!(Arc::strong_count(&recorder), 1);
    }

    #[test]
    fn miri_a_panicking_sink_does_not_unwind_into_libvirt() {
        let sink: Sink = Arc::new(|event| panic!("{event:?} on purpose"));
        let opaque = into_opaque(&sink);
        unsafe {
            on_close(std::ptr::null_mut(), 0, opaque);
            free_sink(opaque);
        }
    }

    #[test]
    fn miri_uuids_are_read_from_the_buffer() {
        let write = |text: &'static CStr| {
            move |buffer: *mut c_char| {
                for (i, byte) in text.to_bytes_with_nul().iter().enumerate() {
                    unsafe { buffer.add(i).write(*byte as c_char) };
                }
                0
            }
        };
        let uuid = c"6695eb01-f6a4-8304-79aa-97f2502e193f";
        assert_eq!(read_uuid(write(uuid)).as_deref(), uuid.to_str().ok());
        assert_eq!(read_uuid(|_| -1), None);
    }
}
