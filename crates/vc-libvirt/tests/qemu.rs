// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Checks that need a real libvirt service and QEMU, which CI does not have.
//! They define a small VM without a disk, and remove it again.
//!
//! `cargo test -p virtual-commando-libvirt --test qemu -- --ignored --test-threads=1`
//!
//! `VC_TEST_URI` picks the connection. The default is `qemu:///session`.

use std::sync::Arc;

use virt::connect::Connect;
use virt::domain::Domain;
use virtual_commando_core::test_support::{
    TIMEOUT, block_on,
    conformance::{self, Model},
    recv_within,
};
use virtual_commando_core::{
    AuthBroker, Connection, ConsoleKind, ConsoleSource, ErrorKind, ModelUpdate, PowerAction,
    Provider, Uri, VmId, VmState,
};
use virtual_commando_libvirt::LibvirtProvider;

const NAME: &str = "virtual-commando-test";

fn uri() -> Uri {
    let uri = std::env::var("VC_TEST_URI").unwrap_or_else(|_| "qemu:///session".into());
    Uri::parse(&uri).unwrap()
}

fn connect() -> (Arc<dyn Connection>, Model) {
    let connection = block_on(LibvirtProvider.connect(&uri(), AuthBroker::unattended())).unwrap();
    let mut model = Model::new(&connection);
    model.sync();
    (connection, model)
}

struct TestVm(Domain);

impl TestVm {
    fn define() -> Self {
        let connect = Connect::open(Some(uri().as_str())).unwrap();
        let kvm = std::path::Path::new("/dev/kvm").exists();
        let xml = format!(
            "<domain type='{}'><name>{NAME}</name><memory unit='MiB'>64</memory>\
             <os><type machine='q35'>hvm</type></os><features><acpi/></features>\
             <devices><graphics type='spice'><listen type='none'/></graphics>\
             <video><model type='virtio'/></video></devices></domain>",
            if kvm { "kvm" } else { "qemu" }
        );
        Self(connect.define_domain_xml(&xml).unwrap())
    }

    fn id(&self) -> VmId {
        VmId::new(self.0.uuid_string().unwrap())
    }
}

impl Drop for TestVm {
    fn drop(&mut self) {
        // It may already be off.
        let _ = self.0.destroy();
        let _ = self.0.managed_save_remove(0);
        if let Err(error) = self.0.undefine() {
            eprintln!("could not remove {NAME}: {error}");
        }
    }
}

#[test]
#[ignore = "needs QEMU"]
fn qemu_conforms() {
    let _vm = TestVm::define();
    conformance::check(&LibvirtProvider, &uri(), NAME);
}

#[test]
#[ignore = "needs QEMU"]
fn spice_console_opens_several_times() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let console = |kind| block_on(connection.console_source(&id, kind));

    let error = console(ConsoleKind::Spice).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);

    let ConsoleSource::Fd { kind, open } = console(ConsoleKind::Spice).unwrap() else {
        panic!("not a local console");
    };
    assert_eq!(kind, ConsoleKind::Spice);
    let first = block_on(open()).unwrap();
    let second = block_on(open()).unwrap();
    drop((first, second));

    let error = console(ConsoleKind::Vnc).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported, "{error:?}");

    // An open console must not keep the connection open.
    let updates = connection.updates();
    drop(connection);
    while recv_within(&updates, TIMEOUT).is_some() {}
    let error = block_on(open()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionLost, "{error:?}");
}

/// Restart the libvirt service while this waits.
#[test]
#[ignore = "needs someone to restart libvirt"]
fn survives_a_restart_of_libvirt() {
    let (connection, model) = connect();
    let before: Vec<_> = model.vms.keys().cloned().collect();
    let updates = connection.updates();
    eprintln!("Restart libvirt now");
    let error = loop {
        match recv_within(&updates, 6 * TIMEOUT).expect("libvirt was not restarted") {
            ModelUpdate::ConnectionLost(error) => break error,
            _ => continue,
        }
    };
    assert_eq!(error.kind(), ErrorKind::ConnectionLost);
    let missing = VmId::new("6b0d3c2e-0000-4000-8000-000000000000");
    let error = block_on(connection.power(&missing, PowerAction::Start)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionLost);

    while let Err(error) = block_on(connection.reconnect()) {
        eprintln!("not back yet: {}", error.full_text());
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    let mut model = model;
    model.sync();
    assert_eq!(before, model.vms.keys().cloned().collect::<Vec<_>>());
}
