// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The registry, and the fake provider against the conformance suite.

use std::sync::Arc;

use virtual_commando_core::test_support::{
    FakeProvider, block_on,
    conformance::{self, Model},
};
use virtual_commando_core::{
    AuthBroker, Capabilities, Connection, ErrorKind, ModelUpdate, PowerAction, ProviderId,
    ProviderRegistry, Uri, VmState,
};

fn uri(text: &str) -> Uri {
    Uri::parse(text).unwrap()
}

#[test]
fn full_fake_provider_conforms() {
    let provider = FakeProvider::new(FakeProvider::full_capabilities());
    provider.connection().add_vm("alpine", VmState::Off);
    provider.connection().add_vm("debian", VmState::Running);
    conformance::check(&provider, &uri("fake://host"), "alpine");
}

#[test]
fn fake_provider_without_capabilities_conforms() {
    let provider = FakeProvider::new(Capabilities::default());
    provider.connection().add_vm("alpine", VmState::Off);
    conformance::check(&provider, &uri("fake://host"), "alpine");
}

#[test]
fn reconnecting_catches_up_with_missed_changes() {
    let provider = FakeProvider::new(FakeProvider::full_capabilities());
    let fake = provider.connection();
    let kept = fake.add_vm("kept", VmState::Off);
    let removed = fake.add_vm("removed", VmState::Off);

    let connection: Arc<dyn Connection> = Arc::clone(fake) as _;
    let mut model = Model::new(&connection);
    block_on(connection.reconnect()).unwrap();
    model.sync();

    fake.lose_connection();
    let error = block_on(connection.power(&kept, PowerAction::Start)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ConnectionLost);
    fake.remove_vm(&removed);
    fake.change_vm(&kept, |vm| vm.state = VmState::Running);
    let added = fake.add_vm("added", VmState::Off);

    let updates = connection.updates();
    let lost = updates.recv_blocking().unwrap();
    assert!(matches!(lost, ModelUpdate::ConnectionLost(_)));
    block_on(connection.reconnect()).unwrap();
    model.sync();
    assert_eq!(model.vms.keys().collect::<Vec<_>>(), [&added, &kept]);
    assert_eq!(model.vms[&kept].state, VmState::Running);
}

#[test]
fn registry_picks_the_provider_by_scheme() {
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(FakeProvider::new(Capabilities::default())));

    let connection = block_on(registry.connect(&uri("fake://host"), AuthBroker::unattended()));
    assert_eq!(connection.unwrap().provider(), ProviderId("fake"));

    let error = block_on(registry.connect(&uri("foo://host"), AuthBroker::unattended()))
        .err()
        .unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownScheme);
    assert_eq!(error.summary(), "No provider for foo://");
}

#[test]
#[should_panic(expected = "registered twice")]
fn registering_a_provider_twice_is_a_bug() {
    let mut registry = ProviderRegistry::new();
    for _ in 0..2 {
        registry.register(Arc::new(FakeProvider::new(Capabilities::default())));
    }
}
