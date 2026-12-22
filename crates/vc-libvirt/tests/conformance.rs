// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The provider conformance suite on libvirt's test driver. It stops and
//! starts VMs, so it has its own process instead of sharing `test:///default`
//! with other tests.

use virtual_commando_core::test_support::{block_on, conformance};
use virtual_commando_core::{AuthBroker, Provider, Uri};
use virtual_commando_libvirt::LibvirtProvider;

#[test]
fn default_test_host_conforms() {
    conformance::check(
        &LibvirtProvider,
        &Uri::parse("test:///default").unwrap(),
        "test",
    );
}

#[test]
fn custom_test_host_conforms() {
    let uri = concat!(
        "test://",
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/host.xml"
    );
    conformance::check(&LibvirtProvider, &Uri::parse(uri).unwrap(), "alpine");
}

#[test]
fn the_host_describes_itself() {
    let uri = Uri::parse("test:///default").unwrap();
    let connection =
        block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).expect("connects");
    let capabilities = connection.capabilities();
    assert!(capabilities.software.starts_with("libvirt "));
    assert_eq!(capabilities.hardware_acceleration, None);

    let info = block_on(connection.host_info()).unwrap();
    assert!(info.cpu_threads.is_some_and(|threads| threads > 0));
    assert_eq!(info.network_count, Some(1));
    assert_eq!(info.storage_pool_count, Some(1));
    let storage = info.storage.unwrap();
    assert_eq!(storage.name, "default-pool");
    assert!(storage.usage.total > 0);
}
