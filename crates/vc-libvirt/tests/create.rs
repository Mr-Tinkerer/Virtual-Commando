// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! New VMs arrive with their disks, or not at all.

use std::sync::Arc;

use virt::connect::Connect;
use virt::sys;
use virtual_commando_core::test_support::block_on;
use virtual_commando_core::{AuthBroker, Connection, ErrorKind, Provider, Uri, VmId};
use virtual_commando_libvirt::{DomainEdit, LibvirtConnection, LibvirtProvider, NewVolume};
use virtual_commando_xml::*;

fn connect() -> Arc<dyn Connection> {
    let uri = Uri::parse("test:///default").unwrap();
    block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).unwrap()
}

fn libvirt(connection: &Arc<dyn Connection>) -> &LibvirtConnection {
    connection.as_any().downcast_ref().unwrap()
}

/// With a disk that does not exist yet.
fn new_vm(connection: &Arc<dyn Connection>, name: &str) -> DomainEdit {
    let options = block_on(libvirt(connection).new_vm_options()).unwrap();
    let host = options.capabilities.expect("the capabilities");
    let pool = &options.pools[0];
    let file = format!("{name}.qcow2");
    let volume = NewVolume {
        pool: pool.name.clone(),
        path: format!("{}/{file}", pool.path),
        definition: VolumeDef::new(&file, 1 << 30, &DiskFormat::Qcow2),
    };
    let vm = NewVm {
        name: name.into(),
        title: Some(format!("The {name}")),
        os: OsSupport::unknown(),
        vcpus: 1,
        memory: 512 << 20,
        firmware: Firmware::Bios,
        tpm: false,
        disk: Some(NewDisk {
            source: DiskSource::File(volume.path.clone()),
            format: DiskFormat::Qcow2,
            discard: false,
        }),
        cdrom: None,
        network: Some(NicSource::Network("default".into())),
    };
    let mut edit = DomainEdit::for_new_vm(vm.definition(&host));
    edit.create_volume(volume);
    edit
}

fn volumes(connection: &Arc<dyn Connection>) -> Vec<String> {
    let found = block_on(libvirt(connection).volumes("default-pool")).unwrap();
    let names = found.iter().filter_map(|volume| volume.name());
    names.map(str::to_owned).collect()
}

#[test]
fn a_new_vm_comes_with_its_disk() {
    let connection = connect();
    let edit = new_vm(&connection, "fresh");
    let id = block_on(libvirt(&connection).create_vm(edit)).unwrap();
    let connect = Connect::open(Some("test:///default")).unwrap();
    let domain = connect.lookup_domain_by_name("fresh").unwrap();
    assert_eq!(VmId::new(domain.uuid_string().unwrap()), id);
    let stored = DomainDef::parse(domain.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap()).unwrap();
    assert_eq!(stored.title(), Some("The fresh"));
    assert_eq!(stored.boot_order().len(), 1);
    assert!(volumes(&connection).contains(&"fresh.qcow2".to_owned()));

    // The same again would change the one that is there.
    let again = block_on(libvirt(&connection).create_vm(new_vm(&connection, "fresh")));
    assert_eq!(again.unwrap_err().kind(), ErrorKind::Conflict);
    let mut same = new_vm(&connection, "other");
    same.definition.set_uuid(Some(id.as_str()));
    let same = block_on(libvirt(&connection).create_vm(same));
    assert_eq!(same.unwrap_err().kind(), ErrorKind::Conflict);
    assert!(!volumes(&connection).contains(&"other.qcow2".to_owned()));
}

#[test]
fn nothing_is_left_after_an_error() {
    let connection = connect();
    let mut edit = new_vm(&connection, "broken");
    edit.definition.element_mut().set("vcpu", Some("none"));
    let error = block_on(libvirt(&connection).create_vm(edit)).unwrap_err();
    assert!(error.detail().is_some(), "{error:?}");
    assert!(!volumes(&connection).contains(&"broken.qcow2".to_owned()));
    let connect = Connect::open(Some("test:///default")).unwrap();
    assert!(connect.lookup_domain_by_name("broken").is_err());
}
