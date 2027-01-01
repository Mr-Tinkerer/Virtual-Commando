// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! A connection in the sidebar, and the task that keeps its VMs up to date.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gettextrs::gettext;
use gtk::subclass::prelude::*;
use gtk::{gio, glib, prelude::*};
use virtual_commando_core::{
    AuthBroker, Capabilities, Connection, CpuTime, ErrorKind, HostInfo, ModelUpdate, ObjectKind,
    ProviderId, ProviderRegistry, Uri, VcError, VmId, VmSummary,
};

use super::pictures::{self, Kind};
use super::{ActivityLog, Status, VcVm, items};
use crate::logging::steps;

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionState {
    /// Not tried yet.
    #[default]
    Closed,
    Connecting,
    /// The list of VMs is complete.
    Connected,
    /// It was connected, and is trying again by itself. The VMs keep their
    /// last known state.
    Lost,
    /// It did not work, and only tries again when the user asks.
    Failed,
}

mod imp {
    use super::*;

    pub struct VcConnection {
        pub(super) uri: OnceCell<Uri>,
        pub(super) registry: OnceCell<Rc<ProviderRegistry>>,
        pub(super) activity: OnceCell<Rc<ActivityLog>>,
        /// Kept from the first success on, because it can reconnect.
        pub(super) connection: RefCell<Option<Arc<dyn Connection>>>,
        pub(super) state: Cell<ConnectionState>,
        pub(super) error: RefCell<Option<VcError>>,
        pub(super) vms: gio::ListStore,
        pub(super) next_retry: Cell<Duration>,
        /// Waits for the next automatic attempt.
        pub(super) retry: RefCell<Option<glib::JoinHandle<()>>>,
        pub(super) host: RefCell<HostInfo>,
        pub(super) cpu_load: Cell<Option<f64>>,
        pub(super) reading_host: Cell<bool>,
        /// The VMs whose screens somebody wants to see, oldest first.
        pub(super) screens: RefCell<VecDeque<glib::WeakRef<VcVm>>>,
        pub(super) reading_screens: Cell<bool>,
    }

    impl Default for VcConnection {
        fn default() -> Self {
            Self {
                uri: OnceCell::new(),
                registry: OnceCell::new(),
                activity: OnceCell::new(),
                connection: RefCell::default(),
                state: Cell::default(),
                error: RefCell::default(),
                vms: gio::ListStore::new::<VcVm>(),
                next_retry: Cell::new(FIRST_RETRY),
                retry: RefCell::default(),
                host: RefCell::default(),
                cpu_load: Cell::default(),
                reading_host: Cell::default(),
                screens: RefCell::default(),
                reading_screens: Cell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcConnection {
        const NAME: &'static str = "VcConnection";
        type Type = super::VcConnection;
    }

    impl ObjectImpl for VcConnection {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                [
                    "changed",
                    "vms-changed",
                    "host-changed",
                    "networks-changed",
                    "storage-changed",
                ]
                .map(|name| glib::subclass::Signal::builder(name).build())
                .into()
            })
        }

        fn dispose(&self) {
            if let Some(retry) = self.retry.take() {
                retry.abort();
            }
        }
    }
}

glib::wrapper! {
    pub struct VcConnection(ObjectSubclass<imp::VcConnection>);
}

impl VcConnection {
    pub(super) fn new(uri: Uri, registry: Rc<ProviderRegistry>, activity: Rc<ActivityLog>) -> Self {
        let connection: Self = glib::Object::new();
        let imp = connection.imp();
        let _ = imp.uri.set(uri);
        let _ = imp.registry.set(registry);
        let _ = imp.activity.set(activity);
        connection
    }

    fn uri_ref(&self) -> &Uri {
        self.imp().uri.get().expect("set by new()")
    }

    pub fn uri(&self) -> &str {
        self.uri_ref().as_str()
    }

    /// Such as "This Computer".
    pub fn label(&self) -> String {
        let (transport, host, path) = self.uri_parts();
        match (host, path) {
            ("", "/system") => gettext("This Computer"),
            ("", "/session") => gettext("User VMs"),
            ("", _) if transport == "test" => gettext("Test Host"),
            ("", _) => self.uri().into(),
            (host, _) => host.into(),
        }
    }

    /// The short text next to the label, such as "system" or "ssh".
    pub fn short_uri(&self) -> String {
        let (scheme, host, path) = self.uri_parts();
        match (scheme.split_once('+'), host) {
            (Some((_, transport)), host) if !host.is_empty() => transport.into(),
            _ if scheme == "test" => scheme.into(),
            _ => path.trim_start_matches('/').into(),
        }
    }

    pub fn is_user_session(&self) -> bool {
        let (_, host, path) = self.uri_parts();
        host.is_empty() && path == "/session"
    }

    pub fn icon(&self) -> &'static str {
        let (_, host, _) = self.uri_parts();
        if self.is_user_session() {
            "avatar-default-symbolic"
        } else if host.is_empty() {
            "computer-symbolic"
        } else {
            "network-server-symbolic"
        }
    }

    /// Scheme, host without the user name and port, and path.
    fn uri_parts(&self) -> (&str, &str, &str) {
        let scheme = self.uri_ref().scheme();
        let rest = self.uri()[scheme.len()..].trim_start_matches(':');
        let rest = rest.strip_prefix("//").unwrap_or(rest);
        let rest = rest.split('?').next().unwrap_or_default();
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let host = authority.rsplit('@').next().unwrap_or_default();
        // The colons of an IPv6 address are inside brackets.
        let host = match host.rfind(':') {
            Some(colon) if !host[colon..].contains(']') => &host[..colon],
            _ => host,
        };
        (scheme, host, path)
    }

    /// The badge of its provider, such as "libvirt · QEMU/KVM".
    pub fn provider_name(&self) -> String {
        let registry = self.imp().registry.get().expect("set by new()");
        registry
            .provider_for(self.uri_ref())
            .map(|provider| provider.display_name().to_owned())
            .unwrap_or_default()
    }

    /// The open connection, for calls to the host. `None` before the first
    /// success.
    pub fn provider(&self) -> Option<Arc<dyn Connection>> {
        self.imp().connection.borrow().clone()
    }

    /// `None` before the first success.
    pub fn provider_id(&self) -> Option<ProviderId> {
        let connection = self.imp().connection.borrow();
        connection.as_ref().map(|connection| connection.provider())
    }

    pub fn state(&self) -> ConnectionState {
        self.imp().state.get()
    }

    pub fn state_text(&self) -> String {
        match self.state() {
            ConnectionState::Closed => gettext("Not connected"),
            ConnectionState::Connecting => gettext("Connecting…"),
            ConnectionState::Connected => gettext("Connected"),
            ConnectionState::Lost => gettext("Connection lost"),
            ConnectionState::Failed => gettext("Could not connect"),
        }
    }

    /// Whether its VMs may have changed without us knowing.
    pub fn shows_old_state(&self) -> bool {
        self.was_open() && self.state() != ConnectionState::Connected && self.vms().n_items() > 0
    }

    /// For the banner while `shows_old_state`.
    pub fn banner_text(&self) -> String {
        match self.error() {
            Some(error) => format!("{} · {}", self.label(), error.summary()),
            None => gettext("Connecting to {host} again…").replace("{host}", &self.label()),
        }
    }

    /// Why it is `Lost` or `Failed`.
    pub fn error(&self) -> Option<VcError> {
        self.imp().error.borrow().clone()
    }

    /// Before the first success, it can do nothing.
    pub fn capabilities(&self) -> Arc<Capabilities> {
        let connection = self.imp().connection.borrow();
        connection
            .as_ref()
            .map_or_else(Arc::default, |connection| connection.capabilities())
    }

    /// A list of `VcVm`, in no particular order.
    pub fn vms(&self) -> &gio::ListStore {
        &self.imp().vms
    }

    pub fn vm(&self, id: &VmId) -> Option<VcVm> {
        self.position(id).map(|(_, vm)| vm)
    }

    fn position(&self, id: &VmId) -> Option<(u32, VcVm)> {
        let vms: Vec<VcVm> = items(self.vms());
        (0..).zip(vms).find(|(_, vm)| vm.with(|vm| vm.id == *id))
    }

    /// The last thing it told about the host.
    pub fn host(&self) -> HostInfo {
        self.imp().host.borrow().clone()
    }

    /// Between 0 and 1, measured between the last two `read_host` calls.
    pub fn cpu_load(&self) -> Option<f64> {
        self.imp().cpu_load.get()
    }

    /// Opens it, or opens it again. Does nothing while that is in progress or
    /// when it is open.
    pub fn open(&self) {
        let imp = self.imp();
        if matches!(
            imp.state.get(),
            ConnectionState::Connecting | ConnectionState::Connected
        ) {
            return;
        }
        if let Some(retry) = imp.retry.take() {
            retry.abort();
        }
        self.set_state(ConnectionState::Connecting, None);
        steps::spawn(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move { this.open_now().await }
        ));
    }

    async fn open_now(&self) {
        let imp = self.imp();
        let existing = imp.connection.borrow().clone();
        let result = match existing {
            // The VMs and `Synced` follow in the update stream.
            Some(connection) => connection.reconnect().await,
            None => {
                let registry = imp.registry.get().expect("set by new()");
                // Local connections ask for passwords through polkit. Remote
                // ones need a dialog here.
                let opening = registry.connect(self.uri_ref(), AuthBroker::unattended());
                opening.await.map(|connection| self.follow(connection))
            }
        };
        if let Err(error) = result {
            tracing::warn!(uri = self.uri(), "could not connect\n{}", error.log_text());
            if self.was_open() && can_retry(&error) {
                self.retry_later(error);
            } else {
                self.set_state(ConnectionState::Failed, Some(error));
            }
        }
    }

    /// Whether it has been open, so that its VMs are known.
    pub fn was_open(&self) -> bool {
        self.imp().connection.borrow().is_some()
    }

    /// Reads the update stream until this object is gone.
    fn follow(&self, connection: Arc<dyn Connection>) {
        let updates = connection.updates();
        self.imp().connection.replace(Some(connection));
        let this = self.downgrade();
        glib::spawn_future_local(async move {
            while let Ok(update) = updates.recv().await {
                let Some(this) = this.upgrade() else {
                    return;
                };
                this.apply(update);
            }
        });
    }

    fn apply(&self, update: ModelUpdate) {
        match update {
            ModelUpdate::Added(vm) => self.add_vm(vm),
            ModelUpdate::Changed(vm) => self.change_vm(vm),
            ModelUpdate::Removed(id) => self.remove_vm(&id),
            ModelUpdate::Rebooted(id) => {
                if let Some(vm) = self.vm(&id) {
                    vm.count_reboot();
                }
            }
            ModelUpdate::ObjectsChanged(kind) => {
                let signal = match kind {
                    ObjectKind::Network => "networks-changed",
                    ObjectKind::StoragePool => "storage-changed",
                    _ => return,
                };
                self.read_host();
                self.emit_by_name::<()>(signal, &[]);
            }
            ModelUpdate::Synced => {
                self.imp().next_retry.set(FIRST_RETRY);
                self.set_state(ConnectionState::Connected, None);
                let mut vms: Vec<VcVm> = items(self.vms());
                vms.retain(|vm| vm.status() == Status::Suspended);
                let suspended: Vec<VmId> = vms.iter().map(VcVm::id).collect();
                pictures::forget_others(Kind::Suspended, self.uri(), &suspended);
                let all: Vec<_> = items(self.vms()).iter().map(VcVm::id).collect();
                pictures::forget_others(Kind::Last, self.uri(), &all);
                self.read_host();
            }
            ModelUpdate::ConnectionLost(error) => {
                items::<VcVm>(self.vms()).iter().for_each(VcVm::count_run);
                if self.state() == ConnectionState::Connected {
                    let text = gettext("Lost the connection to {host}");
                    self.log(
                        "network-offline-symbolic",
                        &text.replace("{host}", &self.label()),
                    );
                }
                self.retry_later(error);
            }
        }
    }

    fn add_vm(&self, summary: VmSummary) {
        let name = summary.display_name().to_owned();
        self.vms().append(&VcVm::new(self, summary));
        self.log(
            "list-add-symbolic",
            &gettext("{vm} added").replace("{vm}", &name),
        );
        self.emit_by_name::<()>("vms-changed", &[]);
    }

    fn change_vm(&self, summary: VmSummary) {
        let Some(vm) = self.vm(&summary.id) else {
            return self.add_vm(summary);
        };
        let new = Status::of(&summary);
        let old = Status::of(&vm.update(summary));
        let is_news = old != new && !vm.is_at_snapshot();
        if is_news && self.state() == ConnectionState::Connected {
            let activity = self.imp().activity.get().expect("set by new()");
            activity.status_changed(self.uri(), &vm.display_name(), old, new);
        }
        self.emit_by_name::<()>("vms-changed", &[]);
    }

    fn remove_vm(&self, id: &VmId) {
        let Some((position, vm)) = self.position(id) else {
            return;
        };
        self.vms().remove(position);
        pictures::forget_vm(self.uri(), id);
        let text = gettext("{vm} removed").replace("{vm}", &vm.display_name());
        self.log("list-remove-symbolic", &text);
        vm.emit_removed();
        self.emit_by_name::<()>("vms-changed", &[]);
    }

    /// Leaves out the first list, and what happened while disconnected.
    pub fn log(&self, icon: &'static str, text: &str) {
        if self.state() == ConnectionState::Connected {
            let activity = self.imp().activity.get().expect("set by new()");
            activity.add(self.uri(), icon, text.into());
        }
    }

    fn set_state(&self, state: ConnectionState, error: Option<VcError>) {
        let imp = self.imp();
        imp.state.set(state);
        imp.error.replace(error);
        self.emit_by_name::<()>("changed", &[]);
    }

    fn retry_later(&self, error: VcError) {
        let imp = self.imp();
        let delay = imp.next_retry.get();
        imp.next_retry.set((delay * 2).min(LAST_RETRY));
        self.set_state(ConnectionState::Lost, Some(error));
        tracing::info!(
            uri = self.uri(),
            seconds = delay.as_secs(),
            "trying again later"
        );
        let retry = glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                glib::timeout_future(delay).await;
                // Not aborted by `open`, which would stop this very task.
                this.imp().retry.take();
                this.open();
            }
        ));
        if let Some(old) = imp.retry.replace(Some(retry)) {
            old.abort();
        }
    }

    /// Asks the host how busy it is. The answer comes with `host-changed`.
    pub fn read_host(&self) {
        let imp = self.imp();
        let Some(connection) = imp.connection.borrow().clone() else {
            return;
        };
        if self.state() != ConnectionState::Connected || imp.reading_host.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let result = connection.host_info().await;
                this.imp().reading_host.set(false);
                // The call logs it if it fails.
                if let Ok(host) = result {
                    this.set_host(host);
                }
            }
        ));
    }

    /// Reads the screen of `vm` when it has its turn. One at a time, so that
    /// many VMs or a slow one don't hold up what the user wants to do.
    pub(super) fn read_screen_of(&self, vm: &VcVm) {
        let imp = self.imp();
        imp.screens.borrow_mut().push_back(vm.downgrade());
        if imp.reading_screens.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let next = || this.imp().screens.borrow_mut().pop_front();
                while let Some(vm) = next() {
                    if let Some(vm) = vm.upgrade() {
                        vm.read_screen_now().await;
                    }
                }
                this.imp().reading_screens.set(false);
            }
        ));
    }

    fn set_host(&self, host: HostInfo) {
        let imp = self.imp();
        let new_time = host.cpu_time;
        let old_time: Option<CpuTime> = imp.host.replace(host).cpu_time;
        if let Some((new, old)) = new_time.zip(old_time)
            && let Some(load) = new.load_since(old)
        {
            imp.cpu_load.set(Some(load));
        }
        self.emit_by_name::<()>("host-changed", &[]);
    }
}

/// Trying again by itself must not open one password dialog after another.
fn can_retry(error: &VcError) -> bool {
    !matches!(error.kind(), ErrorKind::AccessDenied | ErrorKind::Cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(uri: &str) -> VcConnection {
        VcConnection::new(Uri::parse(uri).unwrap(), Rc::default(), Rc::default())
    }

    #[test]
    fn addresses_get_friendly_names() {
        for (uri, label, short, icon) in [
            (
                "qemu:///system",
                "This Computer",
                "system",
                "computer-symbolic",
            ),
            (
                "qemu:///session",
                "User VMs",
                "session",
                "avatar-default-symbolic",
            ),
            ("test:///default", "Test Host", "test", "computer-symbolic"),
            (
                "qemu+ssh://me@lab:2222/system?x=/y",
                "lab",
                "ssh",
                "network-server-symbolic",
            ),
            (
                "qemu+tls://[2001:db8::1]/system",
                "[2001:db8::1]",
                "tls",
                "network-server-symbolic",
            ),
        ] {
            let connection = connection(uri);
            assert_eq!(connection.label(), label);
            assert_eq!(connection.short_uri(), short);
            assert_eq!(connection.icon(), icon);
        }
    }
}
