// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Networks, storage pools and volumes on libvirt's test driver, which has no
//! real files. All tests share its state, so each uses its own objects.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use virt::connect::Connect;
use virt::storage_vol::StorageVol;
use virtual_commando_core::test_support::block_on;
use virtual_commando_core::test_support::conformance::finish;
use virtual_commando_core::{AuthBroker, Connection, ErrorKind, KeepReason, Provider, Uri};
use virtual_commando_libvirt::{
    LibvirtConnection, LibvirtProvider, NetworkState, PoolState, Subnet, VolumeRole, VolumeState,
    new_network,
};
use virtual_commando_xml::{DhcpHost, DiskFormat, ForwardMode, NetworkDef, VolumeDef};

struct Host {
    connection: Arc<dyn Connection>,
    /// Plays another program.
    virsh: Connect,
    /// A VM of another test that goes away meanwhile leaves doubts.
    _turn: MutexGuard<'static, ()>,
}

impl Host {
    fn new() -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let uri = Uri::parse("test:///default").unwrap();
        let connection = block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).unwrap();
        Self {
            connection,
            virsh: Connect::open(Some("test:///default")).unwrap(),
            _turn: turn,
        }
    }

    fn libvirt(&self) -> &LibvirtConnection {
        self.connection.as_any().downcast_ref().unwrap()
    }

    fn network(&self, uuid: &str) -> Option<NetworkState> {
        let networks = block_on(self.libvirt().networks()).unwrap();
        networks.into_iter().find(|network| network.uuid == uuid)
    }

    fn pool(&self, name: &str) -> PoolState {
        let pools = block_on(self.libvirt().storage_pools()).unwrap();
        pools.into_iter().find(|pool| pool.name == name).unwrap()
    }

    fn volumes(&self, pool: &PoolState) -> Vec<VolumeState> {
        block_on(self.libvirt().pool_volumes(&pool.uuid)).unwrap()
    }

    fn volume(&self, pool: &PoolState, name: &str) -> VolumeState {
        let mut volumes = self.volumes(pool).into_iter();
        volumes.find(|volume| volume.name() == name).unwrap()
    }

    fn vm(&self, name: &str, devices: &str) -> virt::domain::Domain {
        let xml = format!(
            "<domain type='test'><name>{name}</name><memory>1024</memory>\
             <os><type>hvm</type></os><devices>{devices}</devices></domain>"
        );
        self.virsh.define_domain_xml(&xml).unwrap()
    }
}

fn nat(name: &str, subnet: &str) -> NetworkDef {
    let subnet = Subnet::parse(subnet).unwrap();
    new_network(name, Some(&ForwardMode::Nat), subnet)
}

#[test]
fn a_network_is_made_changed_and_deleted() {
    let host = Host::new();
    let libvirt = host.libvirt();
    let definition = nat("objects-net", "192.168.40.0/24");
    let uuid = block_on(libvirt.create_network(definition.clone(), true, true)).unwrap();
    let network = host.network(&uuid).unwrap();
    assert_eq!(network.name, "objects-net");
    assert!(network.active && network.persistent && network.autostart);
    assert!(!network.needs_restart);

    // A second one with the same name must not replace it.
    let error = block_on(libvirt.create_network(definition, true, true)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict, "{error:?}");
    assert!(host.network(&uuid).is_some());

    let mut new = network.definition.clone();
    let mut address = new.addresses_mut().next().unwrap();
    address.set_dhcp_ranges(&[("192.168.40.50", "192.168.40.99")]);
    address.set_dhcp_hosts(vec![DhcpHost::new("52:54:00:00:00:01", "192.168.40.9")]);
    let old = network.definition.clone();
    block_on(libvirt.change_network(&uuid, old.clone(), new.clone())).unwrap();
    let changed = host.network(&uuid).unwrap();
    let address = changed.definition.addresses().next().unwrap();
    assert_eq!(address.dhcp_ranges(), [("192.168.40.50", "192.168.40.99")]);
    assert_eq!(address.dhcp_hosts().count(), 1);

    // What the user saw is not there any more.
    let error = block_on(libvirt.change_network(&uuid, old, new)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    let mut renamed = changed.definition.clone();
    renamed.set_name(Some("objects-other"));
    let result = libvirt.change_network(&uuid, changed.definition, renamed);
    assert_eq!(block_on(result).unwrap_err().kind(), ErrorKind::Unsupported);

    block_on(libvirt.set_network_autostart(&uuid, false)).unwrap();
    block_on(libvirt.stop_network(&uuid)).unwrap();
    let network = host.network(&uuid).unwrap();
    assert!(!network.active && !network.autostart);
    block_on(libvirt.start_network(&uuid)).unwrap();
    block_on(libvirt.restart_network(&uuid)).unwrap();
    block_on(libvirt.delete_network(&uuid)).unwrap();
    assert!(host.network(&uuid).is_none());
    let error = block_on(libvirt.start_network(&uuid)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert!(!error.summary().contains("virtual machine"), "{error:?}");
}

#[test]
fn a_free_subnet_is_not_that_of_another_network() {
    let host = Host::new();
    let libvirt = host.libvirt();
    let first = block_on(libvirt.free_subnet()).unwrap().unwrap();
    let definition = new_network("objects-subnet", None, first);
    assert_eq!(definition.forward_mode(), None);
    let uuid = block_on(libvirt.create_network(definition, false, false)).unwrap();
    assert!(!host.network(&uuid).unwrap().active);
    let second = block_on(libvirt.free_subnet()).unwrap().unwrap();
    assert!(!first.overlaps(&second), "{first} {second}");
    block_on(libvirt.delete_network(&uuid)).unwrap();
}

#[test]
fn the_test_driver_has_leases() {
    let host = Host::new();
    let network = host.virsh.lookup_network_by_name("default").unwrap();
    let uuid = network.uuid_string().unwrap();
    // Some versions of the driver make some up, and others have none.
    for lease in block_on(host.libvirt().leases(&uuid)).unwrap() {
        assert!(lease.expires.is_none_or(|time| time > 0));
    }
}

#[test]
fn a_pool_is_made_stopped_and_deleted() {
    let host = Host::new();
    let libvirt = host.libvirt();
    let folder = "/srv/objects pool";
    let uuid = block_on(libvirt.create_folder_pool("objects-pool", folder, true)).unwrap();
    let pool = host.pool("objects-pool");
    assert_eq!(pool.uuid, uuid);
    assert!(pool.active && pool.autostart && pool.persistent);
    assert_eq!(pool.definition.path(), Some(folder));

    for (name, path) in [
        ("objects-pool", "/srv/other"),
        ("other", "/srv/objects pool/"),
    ] {
        let error = block_on(libvirt.create_folder_pool(name, path, true)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Conflict, "{name} {error:?}");
    }

    block_on(libvirt.set_pool_autostart(&uuid, false)).unwrap();
    block_on(libvirt.refresh_pool(&uuid)).unwrap();
    block_on(libvirt.stop_pool(&uuid)).unwrap();
    let pool = host.pool("objects-pool");
    assert!(!pool.active && !pool.autostart);
    let error = block_on(libvirt.pool_volumes(&uuid)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState);
    assert!(!error.summary().contains("virtual machine"), "{error:?}");
    block_on(libvirt.start_pool(&uuid)).unwrap();
    block_on(libvirt.delete_pool(&uuid)).unwrap();
    let error = block_on(libvirt.start_pool(&uuid)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[test]
fn volumes_are_made_cloned_and_deleted() {
    let host = Host::new();
    let libvirt = host.libvirt();
    let uuid = block_on(libvirt.create_folder_pool("objects-vols", "/srv/objects-vols", false));
    let uuid = uuid.unwrap();
    let pool = host.pool("objects-vols");
    let volume = VolumeDef::new("a.qcow2", 1 << 20, &DiskFormat::Qcow2);
    block_on(libvirt.create_volume(&uuid, volume.clone())).unwrap();
    let error = block_on(libvirt.create_volume(&uuid, volume)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict, "{error:?}");
    finish(&libvirt.clone_volume(&uuid, "a.qcow2", "b.qcow2")).unwrap();
    let names: Vec<_> = host
        .volumes(&pool)
        .iter()
        .map(|volume| volume.name().to_owned())
        .collect();
    assert_eq!(names, ["a.qcow2", "b.qcow2"]);

    assert_eq!(
        block_on(libvirt.reason_to_keep(&uuid, "a.qcow2")).unwrap(),
        None
    );
    finish(&libvirt.delete_volume(&uuid, "a.qcow2", None)).unwrap();
    let error = finish(&libvirt.delete_volume(&uuid, "a.qcow2", None)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
    let error = block_on(libvirt.resize_volume(&uuid, "b.qcow2", 1)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    block_on(libvirt.delete_pool(&uuid)).unwrap();
}

#[test]
fn volumes_say_what_they_are_and_who_needs_them() {
    let host = Host::new();
    let libvirt = host.libvirt();
    let uuid = block_on(libvirt.create_folder_pool("objects-use", "/srv/objects-use", false));
    let uuid = uuid.unwrap();
    let pool = host.pool("objects-use");
    let handle = host
        .virsh
        .lookup_storage_pool_by_uuid_string(&uuid)
        .unwrap();
    let make = |name: &str, more: &str| {
        let xml = format!(
            "<volume><name>{name}</name><capacity>1048576</capacity>{more}\
             <target><format type='qcow2'/></target></volume>"
        );
        StorageVol::create_xml(&handle, &xml, 0).unwrap();
        format!("/srv/objects-use/{name}")
    };
    let base = make("base.qcow2", "");
    let backing = format!("<backingStore><path>{base}</path><format type='qcow2'/></backingStore>");
    let disk = make("web.qcow2", &backing);
    let iso = make("debian.iso", "");
    make("lost.qcow2", "");
    let vm = host.vm(
        "objects-web",
        &format!(
            "<disk type='file' device='disk'><source file='{disk}'/><target dev='vda'/></disk>\
             <disk type='file' device='cdrom'><source file='{iso}'/><target dev='hdc'/></disk>"
        ),
    );
    let id = vm.uuid_string().unwrap();

    let volume = |name| host.volume(&pool, name);
    let expected = [
        ("base.qcow2", VolumeRole::BaseImage, true),
        ("debian.iso", VolumeRole::IsoImage, true),
        ("lost.qcow2", VolumeRole::Disk, false),
        ("web.qcow2", VolumeRole::Disk, true),
    ];
    for (name, role, is_used) in expected {
        let volume = volume(name);
        assert_eq!(volume.role, role, "{name}");
        let vms: Vec<_> = volume.vms.iter().map(|vm| vm.as_str()).collect();
        let users: &[&str] = if is_used { &[&id] } else { &[] };
        assert_eq!(vms, users, "{name}");
    }
    assert_eq!(volume("base.qcow2").overlays, ["web.qcow2"]);

    // Neither may go, whatever the user has accepted.
    let used = Some(KeepReason::UsedBy("objects-web".into()));
    for name in ["base.qcow2", "web.qcow2", "debian.iso"] {
        assert_eq!(block_on(libvirt.reason_to_keep(&uuid, name)).unwrap(), used);
        for accepted in [None, used.clone()] {
            for job in [
                libvirt.delete_volume(&uuid, name, accepted.clone()),
                libvirt.wipe_volume(&uuid, name, accepted.clone()),
            ] {
                let error = finish(&job).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::Conflict, "{name}");
            }
        }
    }
    vm.create().unwrap();
    let error = block_on(libvirt.resize_volume(&uuid, "web.qcow2", 1 << 30)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState);
    let error = finish(&libvirt.clone_volume(&uuid, "web.qcow2", "copy.qcow2")).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState);
    vm.destroy().unwrap();
    vm.undefine().unwrap();

    // Without the VM, the image on top still needs its base.
    let needed = Some(KeepReason::BackingFileOf("web.qcow2".into()));
    let reason = block_on(libvirt.reason_to_keep(&uuid, "base.qcow2")).unwrap();
    assert_eq!(reason, needed);
    let error = block_on(libvirt.resize_volume(&uuid, "base.qcow2", 1 << 30)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    finish(&libvirt.delete_volume(&uuid, "web.qcow2", None)).unwrap();
    finish(&libvirt.delete_volume(&uuid, "base.qcow2", None)).unwrap();
    block_on(libvirt.delete_pool(&uuid)).unwrap();
}
