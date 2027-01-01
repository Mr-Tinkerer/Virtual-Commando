// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;

use async_channel::Receiver;

use crate::job::JobHandle;
use crate::{
    AppMetadata, AuthBroker, Autostart, Capabilities, ConsoleKind, ConsoleSource, DeletePlan,
    DeviceActivity, GuestAddresses, HostInfo, ModelUpdate, NewName, PowerAction, RenameFile,
    StatsRequest, Uri, Usage, VcError, VmFile, VmId, VmStats, VmSummary,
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

    fn set_autostart(
        &self,
        vm: &VmId,
        autostart: Autostart,
    ) -> BoxFuture<'static, Result<(), VcError>>;

    /// Remembers something about a VM, in the VM itself where that is possible.
    fn set_app_metadata(
        &self,
        vm: &VmId,
        change: AppMetadata,
    ) -> BoxFuture<'static, Result<(), VcError>>;

    /// Gives the VM a display of this kind next to those that it has, if it has
    /// none yet. A running VM only gets it after it was off. Some VMs can only
    /// have one display, and then nothing changes.
    fn add_display(&self, vm: &VmId, kind: ConsoleKind) -> BoxFuture<'static, Result<(), VcError>>;

    /// The files that can change with the internal name of a VM. Leaves out
    /// those that something else needs, and those the app cannot reach.
    fn rename_plan(
        &self,
        vm: &VmId,
        name: &str,
    ) -> BoxFuture<'static, Result<Vec<RenameFile>, VcError>>;

    /// Shows a new name at once. `name` is the new internal one. That and the
    /// files can only change while the VM is off, so it is stored as
    /// `VmSummary::pending_rename` and takes a `finish_rename`. With `None`,
    /// the internal name stays, and forgets an older pending one.
    fn rename(
        &self,
        vm: &VmId,
        display_name: &str,
        name: Option<NewName>,
    ) -> BoxFuture<'static, Result<(), VcError>>;

    /// Changes the internal name to the pending one, and then the files. If the
    /// name does not work, the VM keeps its old one.
    fn finish_rename(&self, vm: &VmSummary) -> JobHandle;

    /// What `delete` can remove, and what should better stay.
    fn delete_plan(&self, vm: &VmId) -> BoxFuture<'static, Result<DeletePlan, VcError>>;

    /// Deletes a VM that is off, together with these files of its plan. Fails
    /// before deleting anything if there is a new reason to keep one of them.
    fn delete(&self, vm: &VmSummary, files: Vec<VmFile>) -> JobHandle;

    /// Reads the IP addresses of a VM, or `None` if the host knows none. There
    /// are no events for this, so the UI asks again while it shows them.
    fn guest_addresses(
        &self,
        vm: &VmId,
    ) -> BoxFuture<'static, Result<Option<GuestAddresses>, VcError>>;

    /// How to reach a running VM's screen.
    fn console_source(
        &self,
        vm: &VmId,
        kind: ConsoleKind,
    ) -> BoxFuture<'static, Result<ConsoleSource, VcError>>;

    /// Reads how much a running VM's devices did so far. There are no events for
    /// this, so the UI asks again while it shows it.
    fn device_activity(&self, vm: &VmId) -> BoxFuture<'static, Result<DeviceActivity, VcError>>;

    /// Measures all running VMs at once. There are no events for this, so the UI
    /// asks again while it shows it.
    fn stats(
        &self,
        request: StatsRequest,
    ) -> BoxFuture<'static, Result<BTreeMap<VmId, VmStats>, VcError>>;

    /// What all disks of a VM take up on the host, and how large they can get.
    /// `None` if it has none that the host can measure.
    fn disk_usage(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<Usage>, VcError>>;

    /// Reads which part of a VM that is being suspended is on the disk, as a
    /// number between 0 and 1, or `None` if nobody knows. There are no events
    /// for this, so the UI asks again while it shows it.
    fn save_progress(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<f64>, VcError>>;

    /// Reads how busy the host is. There are no events for this, so the UI asks
    /// again while it shows it.
    fn host_info(&self) -> BoxFuture<'static, Result<HostInfo, VcError>>;

    /// Lets a provider's own UI reach the methods that only it has.
    fn as_any(&self) -> &dyn Any;
}
