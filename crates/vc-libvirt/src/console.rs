// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

#![allow(unsafe_code)]

use std::os::fd::{FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use virt::sys;
use virtual_commando_core::{BoxFuture, ConsoleKind, ConsoleSource, VcError, VmId};

use crate::call::Call;
use crate::connection::call_on;
use crate::domain::lookup;
use crate::error::from_virt;
use crate::sync::Shared;

/// A console that asks libvirt for a new connection to the VM's display each
/// time. Holds the connection weakly, so an open console does not keep it.
pub fn source(
    shared: Weak<Shared>,
    id: VmId,
    kind: ConsoleKind,
    index: u32,
    graphics_card: Option<PathBuf>,
) -> ConsoleSource {
    let open = move || -> BoxFuture<'static, Result<OwnedFd, VcError>> {
        let Some(shared) = shared.upgrade() else {
            return Box::pin(std::future::ready(Err(VcError::connection_lost())));
        };
        let id = id.clone();
        let call = Call::change("open display").vm(shared.name_of(&id), id.as_str());
        call_on(&shared, call, move |connect| {
            // Whoever may use the libvirt connection does not need the
            // display's password.
            let fd = lookup(connect, &id)
                .and_then(|domain| {
                    domain.open_graphics_fd(index, sys::VIR_DOMAIN_OPEN_GRAPHICS_SKIPAUTH)
                })
                .map_err(|error| from_virt(&error))?;
            // SAFETY: libvirt has just opened it for us and keeps no copy.
            Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
        })
    };
    ConsoleSource::Fd {
        kind,
        open: Arc::new(open),
        graphics_card,
    }
}
