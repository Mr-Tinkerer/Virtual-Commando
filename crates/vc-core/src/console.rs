// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::fmt;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;

use crate::{BoxFuture, VcError, auth::Secret};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConsoleKind {
    Spice,
    /// QEMU's D-Bus display, used by libmks (Beta).
    DBus,
    Vnc,
}

/// Opens one new connection to the VM's display.
pub type OpenFd = Arc<dyn Fn() -> BoxFuture<'static, Result<OwnedFd, VcError>> + Send + Sync>;

/// What a display wants to know before it shows the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleLogin {
    /// Only for hosts that check the users themselves (SASL).
    pub user_name: Option<String>,
    pub password: Secret,
}

/// How the console widgets reach a VM's screen.
#[derive(Clone)]
pub enum ConsoleSource {
    /// SPICE calls `open` once for each of its channels.
    Fd {
        kind: ConsoleKind,
        open: OpenFd,
        /// The render node that the VM draws on, such as `/dev/dri/renderD128`.
        graphics_card: Option<PathBuf>,
    },
    Spice {
        host: String,
        port: Option<u16>,
        tls_port: Option<u16>,
        password: Option<Secret>,
        proxy: Option<String>,
        /// PEM certificates to trust.
        ca: Option<Vec<u8>>,
        /// Checked instead of `host`, which can be a ticket and not a real name.
        cert_subject: Option<String>,
    },
    Vnc {
        host: String,
        port: u16,
        password: Option<Secret>,
    },
}

impl ConsoleSource {
    pub fn kind(&self) -> ConsoleKind {
        match self {
            Self::Fd { kind, .. } => *kind,
            Self::Spice { .. } => ConsoleKind::Spice,
            Self::Vnc { .. } => ConsoleKind::Vnc,
        }
    }
}

/// Leaves out the address, because it can be a login ticket.
impl fmt::Debug for ConsoleSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConsoleSource({:?})", self.kind())
    }
}
