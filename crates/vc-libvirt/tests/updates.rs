// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Changes made by another program show up in the update stream. All tests
//! share the state of `test:///default`, so each uses its own objects.

use std::sync::Arc;
use std::time::Duration;

use virt::connect::Connect;
use virt::domain::Domain;
use virtual_commando_core::test_support::{TIMEOUT, block_on, conformance::Model, recv_within};
use virtual_commando_core::{
    AuthBroker, Connection, ErrorKind, ModelUpdate, ObjectKind, Provider, StatsRequest, Uri, VmId,
    VmState,
};
use virtual_commando_libvirt::{DomainState, LibvirtProvider};

fn connect(uri: &str) -> Arc<dyn Connection> {
    let uri = Uri::parse(uri).unwrap();
    block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).unwrap()
}

/// Plays another program that uses the same host, such as virsh.
fn other_program() -> Connect {
    Connect::open(Some("test:///default")).unwrap()
}

fn define(connect: &Connect, name: &str) -> (Domain, VmId) {
    let domain = connect
        .define_domain_xml(&format!(
            "<domain type='test'><name>{name}</name><memory>1024</memory>\
             <os><type>hvm</type></os></domain>"
        ))
        .unwrap();
    let id = VmId::new(domain.uuid_string().unwrap());
    (domain, id)
}

#[test]
fn initial_list_arrives_through_updates() {
    let connection = connect(concat!(
        "test://",
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/host.xml"
    ));
    let mut model = Model::new(&connection);
    model.sync();
    let vms: Vec<_> = model.vms.values().collect();
    assert_eq!(vms.len(), 2);

    assert_eq!(vms[0].name, "alpine");
    assert_eq!(vms[0].display_name(), "Alpine & friends");
    assert_eq!(vms[0].state, VmState::Running);
    assert_eq!(
        vms[0].os.as_deref(),
        Some("http://alpinelinux.org/alpinelinux/3.23")
    );
    let state = vms[0].data.get::<DomainState>().unwrap();
    assert!(state.live.is_some() && state.inactive.is_some());

    assert_eq!(vms[1].display_name(), "debian");
    assert_eq!(vms[1].state, VmState::Off);
    let state = vms[1].data.get::<DomainState>().unwrap();
    assert!(state.live.is_none() && state.inactive.is_some());
}

#[test]
fn changes_by_another_program_arrive_without_polling() {
    let connection = connect("test:///default");
    let mut model = Model::new(&connection);
    model.sync();

    let virsh = other_program();
    let (domain, id) = define(&virsh, "outside");
    model.wait_for("the new VM", |model, _| model.vms.contains_key(&id));
    assert_eq!(model.vms[&id].state, VmState::Off);

    domain.create().unwrap();
    model.wait_for("the start", |_, update| match update {
        ModelUpdate::Changed(vm) => vm.id == id && vm.state == VmState::Running,
        _ => false,
    });

    domain.destroy().unwrap();
    model.wait_for_state(&id, VmState::Off);
    domain.undefine().unwrap();
    model.wait_for("the removal", |model, _| !model.vms.contains_key(&id));
}

/// libvirt has no event for this one.
#[test]
fn a_saved_state_that_another_program_discards_goes_away() {
    let connection = connect("test:///default");
    let mut model = Model::new(&connection);
    model.sync();
    let virsh = other_program();
    let (domain, id) = define(&virsh, "saved-outside");
    for _ in 0..2 {
        domain.create().unwrap();
        domain.managed_save(0).unwrap();
        model.wait_for("the saved state", |model, _| {
            let vm = model.vms.get(&id);
            vm.is_some_and(|vm| vm.state == VmState::Off && vm.has_saved_state)
        });
        domain.managed_save_remove(0).unwrap();
        model.wait_for("no saved state", |model, _| !model.vms[&id].has_saved_state);
        assert_eq!(model.vms[&id].state, VmState::Off);
    }
    domain.undefine().unwrap();
}

#[test]
fn a_burst_of_events_causes_few_updates() {
    let connection = connect("test:///default");
    let mut model = Model::new(&connection);
    model.sync();
    let virsh = other_program();
    let (domain, id) = define(&virsh, "burst");
    for _ in 0..200 {
        domain.create().unwrap();
        domain.destroy().unwrap();
    }
    domain.create().unwrap();
    let mut updates = 0;
    model.wait_for("the last state", |model, update| {
        updates += usize::from(matches!(update, ModelUpdate::Changed(vm) if vm.id == id));
        model
            .vms
            .get(&id)
            .is_some_and(|vm| vm.state == VmState::Running)
            && domain_events_are_done(&connection)
    });
    assert!(updates < 100, "{updates} updates for 401 events");
    domain.destroy().unwrap();
    domain.undefine().unwrap();
}

/// Nothing new for longer than the time events are collected.
fn domain_events_are_done(connection: &Arc<dyn Connection>) -> bool {
    let updates = connection.updates();
    std::thread::sleep(Duration::from_millis(200));
    updates.is_empty()
}

#[test]
fn network_changes_are_announced() {
    let connection = connect("test:///default");
    let mut model = Model::new(&connection);
    model.sync();
    let network = other_program()
        .define_network_xml("<network><name>announced</name></network>")
        .unwrap();
    model.wait_for("the network", |_, update| {
        matches!(update, ModelUpdate::ObjectsChanged(ObjectKind::Network))
    });
    network.undefine().unwrap();
}

#[test]
fn dropping_the_connection_ends_the_stream() {
    let connection = connect("test:///default");
    let updates = connection.updates();
    drop(connection);
    while recv_within(&updates, TIMEOUT).is_some() {}
    assert!(updates.is_closed(), "the sync thread is still running");
}

#[test]
fn a_host_that_does_not_exist_fails_to_connect() {
    let uri = Uri::parse("test:///does/not/exist.xml").unwrap();
    let error = block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended()))
        .err()
        .unwrap();
    assert_eq!(error.kind(), ErrorKind::ConnectionFailed);
    assert!(error.full_text().contains("exist.xml"));
}

/// The app runs on for these, so it sees both ends.
#[test]
fn a_vm_that_is_off_tells_when_it_was_on() {
    let connection = connect("test:///default");
    let mut model = Model::new(&connection);
    model.sync();
    let virsh = other_program();
    let (domain, id) = define(&virsh, "last-run");
    model.wait_for("the new VM", |model, _| model.vms.contains_key(&id));
    assert_eq!(model.vms[&id].last_run, None);

    domain.create().unwrap();
    model.wait_for_state(&id, VmState::Running);
    assert_eq!(model.vms[&id].last_run, None);
    domain.destroy().unwrap();
    model.wait_for_state(&id, VmState::Off);
    let run = model.vms[&id].last_run.unwrap();
    assert!(run.started.unwrap() <= run.stopped.unwrap());

    domain.undefine().unwrap();
}

#[test]
fn only_running_vms_are_measured() {
    let connection = connect("test:///default");
    let mut model = Model::new(&connection);
    model.sync();
    let virsh = other_program();
    let (domain, id) = define(&virsh, "measured");
    let request = StatsRequest {
        devices: true,
        guest_memory: true,
    };
    let stats = || block_on(connection.stats(request)).unwrap();
    assert!(!stats().contains_key(&id));
    domain.create().unwrap();
    let first = stats()[&id];
    let second = stats()[&id];
    assert!(second.time > first.time);
    assert!(second.cpu_time >= first.cpu_time);
    domain.destroy().unwrap();
    assert!(!stats().contains_key(&id));
    domain.undefine().unwrap();
}
