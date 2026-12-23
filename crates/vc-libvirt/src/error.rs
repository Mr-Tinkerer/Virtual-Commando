// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use gettextrs::gettext;
use virt::error::{Error, ErrorNumber};
use virtual_commando_core::{ErrorDetail, ErrorKind, FixIt, Uri, VcError};

/// Add the user to the `libvirt` group.
pub const FIX_JOIN_GROUP: &str = "libvirt.join-group";
/// Enable and start libvirt's service or socket.
pub const FIX_START_SERVICE: &str = "libvirt.start-service";

/// Change the settings of the VM.
pub const FIX_SETTINGS: &str = "libvirt.settings";

pub fn detail(error: &Error) -> ErrorDetail {
    ErrorDetail {
        message: error.message().into(),
        source: format!("libvirt: {}", error.domain()),
        code: format!("{} {}", error.code().to_raw(), error.code()),
    }
}

pub fn invalid_state() -> VcError {
    VcError::new(
        ErrorKind::InvalidState,
        gettext("The virtual machine cannot do this in its current state"),
    )
}

/// An error from a call on an open connection.
pub fn from_virt(error: &Error) -> VcError {
    use ErrorNumber as E;
    let vc_error = match error.code().known() {
        Some(E::NoDomain) => VcError::vm_not_found(),
        Some(
            E::NoSupport | E::OperationUnsupported | E::ArgumentUnsupported | E::ConfigUnsupported,
        ) => VcError::unsupported(),
        Some(E::OperationInvalid) => invalid_state(),
        Some(E::OperationDenied | E::AccessDenied | E::AuthFailed | E::AuthUnavailable) => {
            VcError::new(
                ErrorKind::AccessDenied,
                gettext("You do not have permission to do this"),
            )
        }
        Some(E::AgentUnresponsive) => VcError::new(
            ErrorKind::Failed,
            gettext("The guest agent does not answer. The guest may be busy, or still starting."),
        ),
        Some(E::OperationTimeout) => VcError::new(
            ErrorKind::Failed,
            gettext("It took too long. Something else may be working on this virtual machine."),
        ),
        Some(E::ResourceBusy) => VcError::new(
            ErrorKind::Failed,
            gettext("Something else is using it right now"),
        ),
        Some(E::AuthCancelled | E::OperationAborted) => VcError::cancelled(),
        _ => VcError::new(
            ErrorKind::Failed,
            gettext("libvirt could not do this. “Copy Details” copies its reason."),
        ),
    };
    vc_error.with_detail(detail(error))
}

/// An error from opening `uri`. `errno` is the system error behind it, if any.
pub fn from_open(uri: &Uri, error: &Error, errno: Option<i32>) -> VcError {
    use ErrorNumber as E;
    let local = is_local(uri);
    let vc_error = match (error.code().known(), errno) {
        (_, Some(libc::EACCES | libc::EPERM))
        | (
            Some(
                E::AuthFailed
                | E::AuthUnavailable
                | E::AuthCancelled
                | E::AccessDenied
                | E::OperationDenied,
            ),
            _,
        ) => {
            let denied = VcError::new(
                ErrorKind::AccessDenied,
                gettext("You do not have permission to manage virtual machines on {uri}")
                    .replace("{uri}", uri.as_str()),
            );
            if local && uri.as_str().contains("/system") {
                denied.with_fix(FixIt {
                    id: FIX_JOIN_GROUP,
                    page: None,
                    text: gettext("Add yourself to the “libvirt” group, then log out and back in."),
                })
            } else {
                denied
            }
        }
        (_, Some(libc::ENOENT | libc::ECONNREFUSED)) if local => VcError::new(
            ErrorKind::ServiceNotRunning,
            gettext("libvirt is not running on this computer"),
        )
        .with_fix(FixIt {
            id: FIX_START_SERVICE,
            page: None,
            text: gettext("Install libvirt if it is missing, then start its service."),
        }),
        _ => VcError::new(
            ErrorKind::ConnectionFailed,
            gettext("Could not connect to {uri}").replace("{uri}", uri.as_str()),
        ),
    };
    vc_error.with_detail(detail(error))
}

/// Whether the address is of libvirt's service on this computer, such as
/// `qemu:///system`.
fn is_local(uri: &Uri) -> bool {
    matches!(uri.scheme(), "qemu" | "qemu+unix")
        && uri.as_str()[uri.scheme().len()..].starts_with(":///")
}

#[cfg(test)]
mod tests {
    use virt::connect::Connect;

    use super::*;

    /// Any real error will do where only `errno` matters.
    fn some_error() -> Error {
        crate::events::start_event_loop();
        Connect::open(Some("test:///does/not/exist.xml")).unwrap_err()
    }

    fn open_error(uri: &str, errno: Option<i32>) -> VcError {
        from_open(&Uri::parse(uri).unwrap(), &some_error(), errno)
    }

    #[test]
    fn denied_on_the_system_connection_explains_the_group() {
        let error = open_error("qemu:///system", Some(libc::EACCES));
        assert_eq!(error.kind(), ErrorKind::AccessDenied);
        assert_eq!(error.fix().unwrap().id, FIX_JOIN_GROUP);
        assert!(!error.detail().unwrap().message.is_empty());
    }

    #[test]
    fn the_group_is_not_suggested_where_it_cannot_help() {
        for uri in ["qemu:///session", "qemu+ssh://host/system"] {
            let error = open_error(uri, Some(libc::EACCES));
            assert_eq!(error.kind(), ErrorKind::AccessDenied);
            assert_eq!(error.fix(), None, "{uri}");
        }
    }

    #[test]
    fn a_missing_local_socket_means_libvirt_is_not_running() {
        for errno in [libc::ENOENT, libc::ECONNREFUSED] {
            let error = open_error("qemu:///system", Some(errno));
            assert_eq!(error.kind(), ErrorKind::ServiceNotRunning);
            assert_eq!(error.fix().unwrap().id, FIX_START_SERVICE);

            let error = open_error("qemu+tcp://host/system", Some(errno));
            assert_eq!(error.kind(), ErrorKind::ConnectionFailed);
        }
    }
}
