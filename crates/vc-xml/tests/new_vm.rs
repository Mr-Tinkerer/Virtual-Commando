// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Definitions of new VMs look the same as before, for each kind of system.
//!
//! After a change that is meant to be there, run this with
//! `VC_XML_UPDATE=1` to write the files again, and read the difference.

use std::fs;
use std::path::Path;

use virtual_commando_xml::{
    DiskFormat, DiskSource, DomainCapabilities, DomainDef, Element, Firmware, NewDisk, NewVm,
    NicSource, OsSupport, UserBackend,
};

const HOST: &str = include_str!("new_vm/host.xml");

fn host() -> DomainCapabilities {
    DomainCapabilities::parse(HOST).unwrap()
}

fn linux(id: &str) -> OsSupport {
    OsSupport {
        id: Some(id.into()),
        virtio_disk: true,
        virtio_network: true,
        virtio_graphics: true,
        virtio_rng: true,
        ..OsSupport::unknown()
    }
}

fn windows(id: &str) -> OsSupport {
    OsSupport {
        id: Some(id.into()),
        is_windows: true,
        ..OsSupport::unknown()
    }
}

fn new_vm(name: &str, os: OsSupport) -> NewVm {
    NewVm {
        name: name.into(),
        title: None,
        os,
        vcpus: 2,
        memory: 4 << 30,
        firmware: Firmware::Uefi { secure_boot: false },
        tpm: false,
        disk: Some(NewDisk {
            source: DiskSource::File(format!("/var/lib/libvirt/images/{name}.qcow2")),
            format: DiskFormat::Qcow2,
            discard: true,
        }),
        cdrom: Some(DiskSource::File("/var/lib/libvirt/images/setup.iso".into())),
        network: Some(NicSource::Network("default".into())),
    }
}

/// The values that are random each time get a fixed one.
fn without_random(mut definition: DomainDef) -> String {
    for mut card in definition.interfaces_mut() {
        card.set_mac(Some("52:54:00:00:00:01"));
    }
    for mut disk in definition.disks_mut() {
        if disk.serial().is_some() {
            disk.set_serial(Some("1234"));
        }
    }
    Element::parse(&definition.xml())
        .unwrap()
        .to_pretty_string()
        + "\n"
}

fn check(vm: &NewVm, host: &DomainCapabilities) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("new-{}.xml", vm.name));
    let xml = without_random(vm.definition(host));
    if std::env::var_os("VC_XML_UPDATE").is_some() {
        fs::write(&path, &xml).unwrap();
    }
    let expected = fs::read_to_string(&path).unwrap_or_default();
    assert!(xml == expected, "{path:?} is different now:\n{xml}");
}

#[test]
fn linux_gets_virtio() {
    check(
        &new_vm("linux", linux("http://fedoraproject.org/fedora/44")),
        &host(),
    );
}

#[test]
fn windows_11_gets_what_it_asks_for() {
    let mut vm = new_vm("windows", windows("http://microsoft.com/win/11"));
    vm.title = Some("Windows & more".into());
    vm.vcpus = 4;
    vm.firmware = Firmware::Uefi { secure_boot: true };
    vm.tpm = true;
    check(&vm, &host());
}

#[test]
fn old_systems_get_old_hardware() {
    let mut vm = new_vm(
        "old",
        OsSupport {
            q35: false,
            qxl: true,
            ..windows("http://microsoft.com/win/xp")
        },
    );
    vm.firmware = Firmware::Bios;
    vm.memory = 512 << 20;
    check(&vm, &host());
}

#[test]
fn an_unknown_system_gets_what_most_can_use() {
    let mut vm = new_vm("unknown", OsSupport::unknown());
    vm.firmware = Firmware::Bios;
    // An image that is there already.
    vm.cdrom = None;
    vm.disk = Some(NewDisk {
        source: DiskSource::Block("/dev/vg/data".into()),
        format: DiskFormat::Raw,
        discard: false,
    });
    vm.network = Some(NicSource::User(UserBackend::Passt));
    check(&vm, &host());
}

#[test]
fn a_host_without_kvm_emulates_the_processor() {
    let host = DomainCapabilities::parse(
        &HOST
            .replace("<domain>kvm</domain>", "<domain>qemu</domain>")
            .replace(
                "name='host-passthrough' supported='yes'",
                "name='host-passthrough' supported='no'",
            ),
    )
    .unwrap();
    let vm = new_vm("emulated", windows("http://microsoft.com/win/11"));
    check(&vm, &host);
}

#[test]
fn an_arm_host_gets_an_arm_vm() {
    let host =
        DomainCapabilities::parse(&HOST.replace("<arch>x86_64</arch>", "<arch>aarch64</arch>"))
            .unwrap();
    check(&new_vm("arm", linux("http://debian.org/debian/13")), &host);
}
