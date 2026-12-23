// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Calls that the `virt` crate does not have, or that leak memory in it.

#![allow(unsafe_code)]

use std::ffi::{CStr, c_int};
use std::net::IpAddr;
use std::ptr;

use virt::domain::Domain;
use virt::error::Error;
use virt::sys;

pub fn autostart_once(domain: &Domain) -> Result<bool, Error> {
    let mut once: c_int = 0;
    // SAFETY: the domain is valid, and `once` lives longer than the call.
    if unsafe { sys::virDomainGetAutostartOnce(domain.as_ptr(), &raw mut once) } < 0 {
        return Err(Error::last_error());
    }
    Ok(once != 0)
}

pub fn set_autostart_once(domain: &Domain, once: bool) -> Result<(), Error> {
    // SAFETY: the domain is valid.
    if unsafe { sys::virDomainSetAutostartOnce(domain.as_ptr(), once.into()) } < 0 {
        return Err(Error::last_error());
    }
    Ok(())
}

/// The addresses of all network cards, each with the MAC address of its card,
/// if the source knows it. `virt` 0.5.0 has this too, but never
/// frees what libvirt returns.
pub fn addresses(
    domain: &Domain,
    source: sys::virDomainInterfaceAddressesSource,
) -> Result<Vec<(Option<String>, IpAddr)>, Error> {
    let mut interfaces: *mut sys::virDomainInterfacePtr = ptr::null_mut();
    // SAFETY: the domain is valid, and `interfaces` lives longer than the call.
    let count = unsafe {
        sys::virDomainInterfaceAddresses(domain.as_ptr(), &raw mut interfaces, source, 0)
    };
    if count < 0 {
        return Err(Error::last_error());
    }
    let mut found = Vec::new();
    for index in 0..count as usize {
        // SAFETY: libvirt returned an array with `count` valid pointers, each
        // to a struct with `naddrs` addresses and maybe a MAC address. We free every struct once, after
        // reading it.
        unsafe {
            let interface = *interfaces.add(index);
            let mac = (*interface).hwaddr;
            let mac = (!mac.is_null()).then(|| CStr::from_ptr(mac).to_string_lossy().into_owned());
            for index in 0..(*interface).naddrs as usize {
                let address = (*(*interface).addrs.add(index)).addr;
                if !address.is_null()
                    && let Ok(text) = CStr::from_ptr(address).to_str()
                    && let Ok(address) = text.parse()
                {
                    found.push((mac.clone(), address));
                }
            }
            sys::virDomainInterfaceFree(interface);
        }
    }
    // SAFETY: the array itself belongs to us, and came from malloc.
    unsafe { libc::free(interfaces.cast()) };
    Ok(found)
}

/// Whether this process may write to a file or folder.
pub fn is_writable(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: the text ends with a zero, and `access` only reads it.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}
