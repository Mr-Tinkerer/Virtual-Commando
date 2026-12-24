// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::sync::Arc;

use virtual_commando_core::{
    AuthBroker, BoxFuture, Connection, Provider, ProviderId, Uri, VcError,
};

use crate::call::Call;
use crate::connection::{LibvirtConnection, run_on_thread};
use crate::events::start_event_loop;

pub const PROVIDER_ID: ProviderId = ProviderId("libvirt");

/// Manages QEMU/KVM virtual machines, on this computer or another one.
#[derive(Debug, Default)]
pub struct LibvirtProvider;

impl Provider for LibvirtProvider {
    fn id(&self) -> ProviderId {
        PROVIDER_ID
    }

    fn display_name(&self) -> &str {
        "libvirt · QEMU/KVM"
    }

    fn schemes(&self) -> &[&str] {
        &[
            "qemu",
            "qemu+ext",
            "qemu+libssh",
            "qemu+libssh2",
            "qemu+ssh",
            "qemu+tcp",
            "qemu+tls",
            "qemu+unix",
            // libvirt's built-in fake hypervisor, for development.
            "test",
        ]
    }

    fn connect(
        &self,
        uri: &Uri,
        auth: AuthBroker,
    ) -> BoxFuture<'static, Result<Arc<dyn Connection>, VcError>> {
        let uri = uri.clone();
        run_on_thread(Call::read("connect"), move || {
            start_event_loop();
            let connection = LibvirtConnection::open_blocking(uri, auth)?;
            Ok(Arc::new(connection) as Arc<dyn Connection>)
        })
    }
}
