// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Calls that the `virt` crate does not have, or that leak memory in it.

#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::net::IpAddr;
use std::ptr;

use virt::domain::Domain;
use virt::error::Error;
use virt::network::Network;
use virt::sys;

use crate::call::is_polling;
use crate::networks::Lease;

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

/// What libvirt has noticed about a VM, such as settings that QEMU will drop.
pub fn messages(domain: &Domain) -> Result<Vec<String>, Error> {
    let mut messages: *mut *mut c_char = ptr::null_mut();
    // SAFETY: the domain is valid, and `messages` lives longer than the call.
    let count = unsafe { sys::virDomainGetMessages(domain.as_ptr(), &raw mut messages, 0) };
    if count < 0 {
        return Err(Error::last_error());
    }
    let mut found = Vec::new();
    for index in 0..count as usize {
        // SAFETY: libvirt returned an array with `count` texts that belong to
        // us. We free each once, after reading it.
        unsafe {
            let message = *messages.add(index);
            found.push(CStr::from_ptr(message).to_string_lossy().into_owned());
            libc::free(message.cast());
        }
    }
    // SAFETY: the array itself belongs to us too, and came from malloc.
    unsafe { libc::free(messages.cast()) };
    Ok(found)
}

/// Sends the messages that libvirt would print to our log. Its errors are also
/// returned by the call that failed, so these are only details.
pub fn follow_messages() {
    // SAFETY: the handler has the right signature and is there forever.
    unsafe { sys::virSetErrorFunc(ptr::null_mut(), Some(on_message)) };
}

/// libvirt calls it on the thread of the call that failed. It must not call
/// libvirt itself.
unsafe extern "C" fn on_message(_: *mut c_void, error: sys::virErrorPtr) {
    // SAFETY: libvirt passes an error that is valid during this call.
    let message = unsafe {
        let text = error
            .as_ref()
            .map_or(ptr::null_mut(), |error| error.message);
        (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy())
    };
    // Panics must not reach libvirt's C code.
    let _ = std::panic::catch_unwind(|| {
        let message = message.as_deref().unwrap_or("no message");
        if is_polling() {
            tracing::trace!("libvirt says: {message}");
        } else {
            tracing::debug!("libvirt says: {message}");
        }
    });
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

/// The addresses that DHCP has given to the guests of a network.
pub fn leases(network: &Network) -> Result<Vec<Lease>, Error> {
    let mut leases: *mut sys::virNetworkDHCPLeasePtr = ptr::null_mut();
    // SAFETY: the network is valid, `leases` lives longer than the call, and
    // without a MAC address libvirt returns all of them.
    let count =
        unsafe { sys::virNetworkGetDHCPLeases(network.as_ptr(), ptr::null(), &raw mut leases, 0) };
    if count < 0 {
        return Err(Error::last_error());
    }
    let mut found = Vec::new();
    for index in 0..count as usize {
        // SAFETY: libvirt returned an array with `count` valid pointers, each
        // to a struct whose texts are valid or null. We free every struct
        // once, after reading it.
        unsafe {
            let lease = *leases.add(index);
            let text = |text: *mut c_char| {
                (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy().into_owned())
            };
            let address = text((*lease).ipaddr).and_then(|text| text.parse().ok());
            if let Some(address) = address {
                found.push(Lease {
                    mac: text((*lease).mac),
                    address,
                    hostname: text((*lease).hostname).filter(|name| !name.is_empty()),
                    expires: Some((*lease).expirytime).filter(|time| *time > 0),
                });
            }
            sys::virNetworkDHCPLeaseFree(lease);
        }
    }
    // SAFETY: the array itself belongs to us, and came from malloc.
    unsafe { libc::free(leases.cast()) };
    Ok(found)
}

/// The addresses of this computer, each with its network interface.
pub fn host_addresses() -> Vec<(String, IpAddr)> {
    let mut list: *mut libc::ifaddrs = ptr::null_mut();
    // SAFETY: `list` lives longer than the call.
    if unsafe { libc::getifaddrs(&raw mut list) } != 0 {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut next = list;
    while !next.is_null() {
        // SAFETY: the list has valid entries until we free it, and the family
        // of an address says which struct it is.
        unsafe {
            let entry = &*next;
            next = entry.ifa_next;
            if entry.ifa_addr.is_null() {
                continue;
            }
            let address = match c_int::from((*entry.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let address = entry.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                    IpAddr::from(address.sin_addr.s_addr.to_ne_bytes())
                }
                libc::AF_INET6 => {
                    let address = entry.ifa_addr.cast::<libc::sockaddr_in6>().read_unaligned();
                    IpAddr::from(address.sin6_addr.s6_addr)
                }
                _ => continue,
            };
            let name = CStr::from_ptr(entry.ifa_name).to_string_lossy();
            found.push((name.into_owned(), address));
        }
    }
    // SAFETY: the list came from `getifaddrs`, and is not used afterwards.
    unsafe { libc::freeifaddrs(list) };
    found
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

/// The ID of the user of this app.
pub fn own_user() -> u32 {
    // SAFETY: it only returns a number.
    unsafe { libc::geteuid() }
}

/// The value of the attribute with the access list of a file. `None` when it
/// has none.
pub fn access_list(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut value = vec![0_u8; 4096];
    // SAFETY: both texts end with a zero, and it writes at most the length of
    // `value`.
    let length = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"system.posix_acl_access".as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    value.truncate(usize::try_from(length).ok()?);
    Some(value)
}
