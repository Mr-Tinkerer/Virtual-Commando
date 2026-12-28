// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What went wrong with a network, a storage pool or a volume, in plain words.

use gettextrs::gettext;
use virt::error::{Error, ErrorNumber};
use virtual_commando_core::{ErrorKind, VcError};

use crate::error::{detail, from_virt};

fn plain(error: &Error, kind: ErrorKind, summary: String) -> VcError {
    VcError::new(kind, summary).with_detail(detail(error))
}

pub fn network(error: Error) -> VcError {
    use ErrorNumber as E;
    let text = error.message();
    match error.code().known() {
        Some(E::NoNetwork) => plain(
            &error,
            ErrorKind::NotFound,
            gettext("This virtual network does not exist any more"),
        ),
        Some(E::NetworkExist) => plain(
            &error,
            ErrorKind::Conflict,
            gettext("There is already a virtual network with this name"),
        ),
        Some(E::OperationFailed) if text.contains("already exists with uuid") => plain(
            &error,
            ErrorKind::Conflict,
            gettext("There is already a virtual network with this name"),
        ),
        Some(E::OperationInvalid) if text.contains("already active") => plain(
            &error,
            ErrorKind::InvalidState,
            gettext("This virtual network is already running"),
        ),
        Some(E::OperationInvalid) if text.contains("not active") => plain(
            &error,
            ErrorKind::InvalidState,
            gettext("This virtual network is not running"),
        ),
        // Before those about names in use, because they contain them too.
        _ if text.contains("already in use by interface")
            || text.contains("address already in use")
            || text.contains("Address already in use") =>
        {
            plain(
                &error,
                ErrorKind::Conflict,
                gettext(
                    "Something else on this host already uses the addresses of this network. Choose another subnet for it.",
                ),
            )
        }
        _ if text.contains("bridge name") && text.contains("already in use") => plain(
            &error,
            ErrorKind::Conflict,
            gettext("Another virtual network already uses the same bridge"),
        ),
        _ if text.contains("dnsmasq") && text.contains("Cannot find") => plain(
            &error,
            ErrorKind::Failed,
            gettext(
                "The program “dnsmasq” is missing on the host. It gives the guests their addresses.",
            ),
        ),
        Some(E::XmlError | E::XmlDetail | E::ConfigUnsupported | E::XmlInvalidSchema) => plain(
            &error,
            ErrorKind::Failed,
            gettext(
                "libvirt does not accept these settings of the network. Its reason is under “Details”.",
            ),
        ),
        _ => general(&error),
    }
}

pub fn pool(error: Error) -> VcError {
    use ErrorNumber as E;
    let text = error.message();
    match error.code().known() {
        Some(E::NoStoragePool) => plain(
            &error,
            ErrorKind::NotFound,
            gettext("This storage pool does not exist any more"),
        ),
        Some(E::OperationFailed) if text.contains("already exists with uuid") => plain(
            &error,
            ErrorKind::Conflict,
            gettext("There is already a storage pool with this name"),
        ),
        _ if text.contains("Storage source conflict") => plain(
            &error,
            ErrorKind::Conflict,
            gettext("Another storage pool already has this folder"),
        ),
        Some(E::OperationInvalid) if text.contains("already active") => plain(
            &error,
            ErrorKind::InvalidState,
            gettext("This storage pool is already running"),
        ),
        Some(E::OperationInvalid) if text.contains("not active") => plain(
            &error,
            ErrorKind::InvalidState,
            gettext("This storage pool is not running"),
        ),
        _ if text.contains("asynchronous jobs") => plain(
            &error,
            ErrorKind::Conflict,
            gettext("A volume is being created in this storage pool. Try again when it is done."),
        ),
        _ if text.contains("No such file or directory") || text.contains("cannot open path") => {
            plain(
                &error,
                ErrorKind::Failed,
                gettext(
                    "The folder of this storage pool is missing, or libvirt may not open it. It could be on a drive that is not connected.",
                ),
            )
        }
        _ => folder(&error).unwrap_or_else(|| general(&error)),
    }
}

pub fn volume(error: Error) -> VcError {
    use ErrorNumber as E;
    let text = error.message();
    match error.code().known() {
        Some(E::NoStorageVolume) => plain(
            &error,
            ErrorKind::NotFound,
            gettext("This volume does not exist any more"),
        ),
        Some(E::StorageVolExist) => plain(&error, ErrorKind::Conflict, name_is_taken()),
        // The test driver has another number for it.
        Some(E::OperationFailed) if text.contains("already exists") => {
            plain(&error, ErrorKind::Conflict, name_is_taken())
        }
        Some(E::NoStoragePool) => pool(error),
        _ if text.contains("No space left on device") => plain(
            &error,
            ErrorKind::Failed,
            gettext("There is not enough free space in this storage pool"),
        ),
        // QEMU keeps the images of running VMs locked.
        _ if text.contains("Failed to get") && text.contains("lock") => {
            plain(&error, ErrorKind::Conflict, is_running())
        }
        _ if text.contains("still being allocated") || text.contains("still in use") => plain(
            &error,
            ErrorKind::Conflict,
            gettext("Something else is using it right now"),
        ),
        Some(E::OperationInvalid) if text.contains("not active") => pool(error),
        _ => folder(&error).unwrap_or_else(|| general(&error)),
    }
}

fn name_is_taken() -> String {
    gettext("There is already a file with this name")
}

pub fn is_running() -> String {
    gettext("A running virtual machine uses this volume. Shut it down first.")
}

/// Problems with the place where the files are.
fn folder(error: &Error) -> Option<VcError> {
    let text = error.message();
    if text.contains("Permission denied") {
        Some(plain(
            error,
            ErrorKind::AccessDenied,
            gettext("libvirt does not have permission to write to this folder"),
        ))
    } else if text.contains("Read-only file system") {
        Some(plain(
            error,
            ErrorKind::AccessDenied,
            gettext("The drive with this folder is read-only"),
        ))
    } else {
        None
    }
}

/// What `from_virt` says about an operation that does not fit is about VMs.
fn general(error: &Error) -> VcError {
    match error.code().known() {
        Some(ErrorNumber::OperationInvalid) => plain(
            error,
            ErrorKind::InvalidState,
            gettext("libvirt can't do this right now. Its reason is under “Details”."),
        ),
        Some(ErrorNumber::OperationTimeout) => plain(
            error,
            ErrorKind::Failed,
            gettext("It took too long. Something else may be using it."),
        ),
        _ => from_virt(error),
    }
}
