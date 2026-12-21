// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The provider conformance suite on libvirt's test driver. It stops and
//! starts VMs, so it has its own process instead of sharing `test:///default`
//! with other tests.

use virtual_commando_core::Uri;
use virtual_commando_core::test_support::conformance;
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
