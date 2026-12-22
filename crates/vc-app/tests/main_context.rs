// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! In its own process, because it holds what the widgets' tests need.

use virtual_commando_core::Uri;
use virtual_commando_core::test_support::conformance;
use virtual_commando_libvirt::LibvirtProvider;

/// GTK lets go of the default main context for a moment after each round. If
/// libvirt's thread waited for it, that thread would run the app's callbacks,
/// and crash.
#[test]
fn libvirt_does_not_need_the_main_context_of_gtk() {
    let context = glib::MainContext::default();
    let _held = context.acquire().expect("nothing else uses it");
    let uri = Uri::parse("test:///default").unwrap();
    conformance::check(&LibvirtProvider, &uri, "test");
}
