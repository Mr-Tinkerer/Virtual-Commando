// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::any::Any;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;

use async_channel::Receiver;

use crate::{
    AuthBroker, Capabilities, ConsoleKind, ConsoleSource, HostInfo, ModelUpdate, PowerAction, Uri,
    VcError, VmId,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A stable name such as `libvirt`, stored with each saved connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProviderId(pub &'static str);

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// A VM platform the app can manage.
pub trait Provider: Send + Sync {
    fn id(&self) -> ProviderId;

    /// The name on badges, such as "libvirt · QEMU/KVM".
    fn display_name(&self) -> &str;

    /// The URI schemes it handles, in lower case.
    fn schemes(&self) -> &[&str];

    /// Resolves once the connection is open. The VMs follow in `updates()`.
    fn connect(
        &self,
        uri: &Uri,
        auth: AuthBroker,
    ) -> BoxFuture<'static, Result<Arc<dyn Connection>, VcError>>;
}

/// An open connection to a host.
///
/// Nothing here may block the caller. Work starts when the method is called
/// and not when the future is first polled, and dropping the future does not
/// stop it.
pub trait Connection: Send + Sync {
    fn provider(&self) -> ProviderId;

    fn uri(&self) -> &Uri;

    /// Can change when reconnecting, for example after the host was updated.
    fn capabilities(&self) -> Arc<Capabilities>;

    /// Every change to the VMs, starting with an `Added` for each one and a
    /// `Synced`. All receivers share one stream, so only one may read it.
    fn updates(&self) -> Receiver<ModelUpdate>;

    /// Opens the connection again after `ModelUpdate::ConnectionLost`, then
    /// sends what changed in between and a `Synced`.
    fn reconnect(&self) -> BoxFuture<'static, Result<(), VcError>>;

    /// Resolves when the provider has accepted or refused the action. The new
    /// state arrives in `updates()`.
    fn power(&self, vm: &VmId, action: PowerAction) -> BoxFuture<'static, Result<(), VcError>>;

    /// How to reach a running VM's screen.
    fn console_source(
        &self,
        vm: &VmId,
        kind: ConsoleKind,
    ) -> BoxFuture<'static, Result<ConsoleSource, VcError>>;

    /// Reads how busy the host is. There are no events for this, so the UI asks
    /// again while it shows it.
    fn host_info(&self) -> BoxFuture<'static, Result<HostInfo, VcError>>;

    /// Lets a provider's own UI reach the methods that only it has.
    fn as_any(&self) -> &dyn Any;
}
