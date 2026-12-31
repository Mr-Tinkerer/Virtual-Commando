// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Settings are stored and come back unchanged. All tests share the state of
//! `test:///default`, so each has its own VM.

use std::sync::Arc;

use virt::connect::Connect;
use virt::domain::Domain;
use virt::sys;
use virtual_commando_core::test_support::{block_on, conformance::Model};
use virtual_commando_core::{AuthBroker, Connection, ErrorKind, Provider, Uri, VcError, VmId};
use virtual_commando_libvirt::{
    ApplyReport, DomainEdit, DomainState, LibvirtConnection, LibvirtProvider, NewVolume, Outcome,
};
use virtual_commando_xml::*;

struct Vm {
    connection: Arc<dyn Connection>,
    domain: Domain,
    id: VmId,
}

impl Vm {
    fn define(name: &str) -> Self {
        let connect = Connect::open(Some("test:///default")).unwrap();
        let domain = connect
            .define_domain_xml(&format!(
                "<domain type='test'><name>{name}</name><memory unit='MiB'>512</memory>\
                 <vcpu>2</vcpu><os><type arch='x86_64' machine='q35'>hvm</type></os>\
                 <metadata><other:data xmlns:other='http://example.org/1'><other:x y='1'/></other:data></metadata>\
                 <devices><graphics type='vnc' passwd='secret'/>\
                 <disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
                 <source file='/a.qcow2'/><target dev='vda' bus='virtio'/></disk>\
                 <interface type='network'><source network='default'/><model type='virtio'/></interface>\
                 </devices></domain>"
            ))
            .unwrap();
        let id = VmId::new(domain.uuid_string().unwrap());
        // Only now, so that the first list has the VM.
        let uri = Uri::parse("test:///default").unwrap();
        let connection = block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).unwrap();
        Self {
            connection,
            domain,
            id,
        }
    }

    fn libvirt(&self) -> &LibvirtConnection {
        self.connection.as_any().downcast_ref().unwrap()
    }

    fn edit(&self, change: impl FnOnce(&mut DomainDef)) -> DomainEdit {
        let mut edit = block_on(self.libvirt().edit(&self.id)).unwrap();
        change(&mut edit.definition);
        edit
    }

    fn apply(&self, edit: DomainEdit) -> Result<ApplyReport, VcError> {
        block_on(self.libvirt().apply_changes(&self.id, edit))
    }

    /// What a new connection sees.
    fn state(&self) -> DomainState {
        let uri = Uri::parse("test:///default").unwrap();
        let connection = block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).unwrap();
        let mut model = Model::new(&connection);
        model.sync();
        let state = model.vms[&self.id].data.get::<DomainState>().unwrap();
        state.clone()
    }

    fn stored(&self) -> DomainDef {
        let flags = sys::VIR_DOMAIN_XML_INACTIVE | sys::VIR_DOMAIN_XML_SECURE;
        DomainDef::parse(self.domain.xml_desc(flags).unwrap()).unwrap()
    }

    fn live(&self) -> DomainDef {
        DomainDef::parse(self.domain.xml_desc(0).unwrap()).unwrap()
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        let _ = self.domain.destroy();
        self.domain.undefine().unwrap();
    }
}

/// Nothing that `wanted` says is missing from `stored`.
fn assert_stored(wanted: &DomainDef, stored: &DomainDef) {
    for change in diff(wanted, stored) {
        for value in &change.values {
            assert_eq!(value.old, None, "{:?}: {}", change.item, value.path);
        }
    }
}

#[test]
fn every_kind_of_edit_comes_back_unchanged() {
    let vm = Vm::define("edit-all");
    let edit = vm.edit(|vm| {
        vm.set_title(Some("Title & more"));
        vm.set_description(Some("Line 1\nLine 2"));
        vm.set_os_id(Some("http://fedoraproject.org/fedora/44"));
        vm.set_app_data(&AppData {
            icon: Some("server".into()),
            folder: Some("Work/Dev".into()),
            favourite: true,
            notes: Some("<b>not markup</b>\n".into()),
            pending_rename: None,
            pending_file_name: None,
            rename_files: Vec::new(),
            keep_files: Vec::new(),
            console: Some("spice".into()),
        });
        vm.set_vcpus(2, 6);
        vm.set_cpu(&CpuModel::HostPassthrough);
        vm.set_memory(1 << 30, 2 << 30);
        vm.set_shared_memory(true);
        vm.set_boot_menu(Some(true));

        let mut disk = Disk::new(DiskDevice::Disk, DiskBus::Scsi, DiskFormat::Raw);
        disk.set_source(Some(&DiskSource::Block("/dev/sdx".into())));
        disk.set_cache(Some(CacheMode::None));
        disk.set_serial(Some("123"));
        let disk = vm.add_disk(disk);
        let cdrom = Disk::new(DiskDevice::CdRom, DiskBus::Sata, DiskFormat::Raw);
        vm.add_disk(cdrom);
        let mut nic = Interface::new(&NicSource::User(UserBackend::Slirp), NicModel::E1000e);
        nic.set_link_up(false);
        let nic = vm.add_device(nic.0);
        vm.set_boot_order(&[nic, disk]);

        let mut video = Video::new(VideoModel::Virtio);
        video.set_heads(Some(2));
        vm.add_device(video.0);
        vm.add_device(Graphics::spice().0);
        let usb = UsbDevice::Id {
            vendor: 0x1234,
            product: 0xbeef,
        };
        vm.add_device(HostDevice::new_usb(&usb).0);
        let tpm = TpmBackend::Emulator(Some(TpmVersion::V2));
        vm.add_device(Tpm::new(TpmModel::Crb, &tpm).0);
        vm.add_device(Rng::new(&RngBackend::Random("/dev/urandom".into())).0);
        vm.add_device(Channel::guest_agent().0);
        vm.add_device(Channel::spice_agent().0);
        vm.add_device(Filesystem::new(&FilesystemDriver::Virtiofs, "/srv", "share").0);
    });
    let wanted = edit.definition.clone();
    let changes = edit.changes();
    let report = vm.apply(edit).unwrap();
    assert_eq!(report.changes.len(), changes.len());
    assert!(!report.needs_shutdown());
    let stored = vm.stored();
    assert_stored(&wanted, &stored);
    assert_eq!(stored.app_data(), wanted.app_data());
    assert_eq!(stored.graphics().next().unwrap().password(), Some("secret"));
    assert!(stored.metadata("http://example.org/1").is_some());

    // Now nothing is left to do.
    let report = vm.apply(vm.edit(|_| {})).unwrap();
    assert_eq!(report, ApplyReport::default());
    assert_eq!(vm.stored(), stored);

    // Removing works too.
    let edit = vm.edit(|vm| {
        while vm.remove_device(&DeviceRef::new("disk", 0)).is_some() {}
        vm.set_app_data(&AppData::default());
    });
    vm.apply(edit).unwrap();
    assert_eq!(vm.stored().disks().count(), 0);
    assert_eq!(vm.stored().app_data(), AppData::default());
}

#[test]
fn metadata_alone_leaves_the_definition_as_it_is() {
    let vm = Vm::define("edit-metadata");
    vm.domain.create().unwrap();
    let before = vm.stored();
    let edit = vm.edit(|vm| {
        vm.set_title(Some("New"));
        vm.set_description(Some("What it is for"));
        vm.set_app_data(&AppData {
            favourite: true,
            folder: Some("A".into()),
            ..AppData::default()
        });
    });
    let wanted = edit.definition.clone();
    let report = vm.apply(edit).unwrap();
    let done = report.changes.iter().all(|(_, o)| *o == Outcome::Applied);
    assert!(done && report.changes.len() == 3, "{report:#?}");
    assert_eq!(diff(&wanted, &vm.stored()), []);
    assert_eq!(vm.live().title(), Some("New"));
    assert_eq!(vm.live().app_data(), wanted.app_data());

    let edit = vm.edit(|vm| {
        vm.set_title(None);
        vm.set_description(None);
        vm.set_app_data(&AppData::default());
    });
    vm.apply(edit).unwrap();
    assert_eq!(diff(&before, &vm.stored()), []);
    assert_eq!(vm.live().app_data(), AppData::default());
}

#[test]
fn changes_to_a_running_vm_wait_until_it_can_have_them() {
    let vm = Vm::define("edit-running");
    vm.domain.create().unwrap();
    let mut model = Model::new(&vm.connection);
    model.sync();
    assert!(!model.vms[&vm.id].pending_changes);

    let before = vm.stored();
    let edit = vm.edit(|vm| {
        vm.set_cpu(&CpuModel::HostPassthrough);
        vm.set_memory(256 << 20, 512 << 20);
    });
    let report = vm.apply(edit).unwrap();
    let outcome = |name: &str| {
        let item = Item::Setting(name.into());
        let found = report
            .changes
            .iter()
            .find(|(change, _)| change.item == item);
        found.unwrap().1.clone()
    };
    assert_eq!(outcome("cpu"), Outcome::NextStart(None));
    assert_eq!(outcome("currentMemory"), Outcome::Applied);
    assert!(report.needs_shutdown());
    assert_eq!(vm.live().memory(), Some(256 << 20));
    assert_eq!(vm.live().cpu(), CpuModel::Default);
    model.wait_for("the pending change", |model, _| {
        model.vms[&vm.id].pending_changes
    });
    let state = model.vms[&vm.id].data.get::<DomainState>().unwrap();
    assert_eq!(state.pending.len(), 1);

    // Taking it back leaves nothing to wait for.
    let report = vm.apply(vm.edit(|vm| *vm = before)).unwrap();
    assert!(!report.needs_shutdown(), "{report:#?}");
    model.wait_for("no pending change", |model, _| {
        !model.vms[&vm.id].pending_changes
    });
}

#[test]
fn edits_from_two_programs_are_combined_or_refused() {
    let vm = Vm::define("edit-conflict");
    let first = vm.edit(|vm| vm.set_vcpus(4, 4));
    let second = vm.edit(|vm| vm.set_memory(1 << 30, 1 << 30));
    let third = vm.edit(|vm| vm.set_vcpus(8, 8));
    vm.apply(first).unwrap();
    vm.apply(second).unwrap();
    let error = vm.apply(third).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(error.detail().unwrap().message, "vcpu");
    let stored = vm.stored();
    assert_eq!((stored.vcpus(), stored.memory()), (4, Some(1 << 30)));
}

#[test]
fn refused_settings_change_nothing() {
    let vm = Vm::define("edit-refused");
    let before = vm.stored();
    let unknown = vm.edit(|vm| {
        vm.add_device(Element::new("teleporter"));
    });
    let mut unchecked = unknown.clone();
    let error = vm.apply(unknown).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Failed);
    assert!(error.detail().is_some());
    assert_eq!(vm.stored(), before);

    unchecked.validate = false;
    vm.apply(unchecked).unwrap();
    assert_eq!(diff(&vm.stored(), &before), []);

    for edit in [
        vm.edit(|vm| vm.set_name(Some("other"))),
        vm.edit(|vm| vm.set_uuid(Some("6b0d3c2e-0000-4000-8000-000000000000"))),
        vm.edit(|vm| vm.set_uuid(None)),
    ] {
        let error = vm.apply(edit).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
    }
    assert_eq!(vm.stored(), before);
}

#[test]
fn a_vm_that_is_gone_cannot_be_edited() {
    let vm = Vm::define("edit-gone");
    let missing = VmId::new("6b0d3c2e-0000-4000-8000-000000000000");
    let error = block_on(vm.libvirt().edit(&missing)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[test]
fn a_saved_vm_continues_with_its_old_settings() {
    let vm = Vm::define("edit-saved");
    vm.domain.create().unwrap();
    vm.domain.managed_save(0).unwrap();
    let report = vm.apply(vm.edit(|vm| vm.set_vcpus(4, 4))).unwrap();
    assert_eq!(report.changes[0].1, Outcome::NextStart(None));
    assert_eq!(vm.stored().vcpus(), 4);
    vm.domain.managed_save_remove(0).unwrap();
}

/// A restored VM runs with the definition from before it was saved.
#[test]
fn a_running_vm_shows_its_stored_name_and_metadata() {
    let vm = Vm::define("edit-described");
    vm.domain.create().unwrap();
    let mut model = Model::new(&vm.connection);
    model.sync();
    let mut wanted = vm.stored();
    wanted.set_title(Some("Web Shop"));
    wanted.set_description(Some("What it is for"));
    wanted.set_os_id(Some("http://debian.org/debian/13"));
    wanted.set_app_data(&AppData {
        icon: Some("server".into()),
        folder: Some("A".into()),
        pending_rename: Some("web_shop".into()),
        ..AppData::default()
    });
    let connect = Connect::open(Some("test:///default")).unwrap();
    connect.define_domain_xml(&wanted.xml()).unwrap();
    assert_eq!(vm.live().title(), None);

    model.wait_for("the new name", |model, _| {
        model.vms[&vm.id].display_name() == "Web Shop"
    });
    let summary = &model.vms[&vm.id];
    assert!(summary.state.is_active());
    assert_eq!(summary.notes.as_deref(), Some("What it is for"));
    assert_eq!(summary.os.as_deref(), Some("http://debian.org/debian/13"));
    assert_eq!(summary.icon.as_deref(), Some("server"));
    assert_eq!(summary.folder.as_deref(), Some("A"));
    assert_eq!(summary.pending_rename.as_deref(), Some("web_shop"));
    assert!(!summary.pending_changes);
}

#[test]
fn a_temporary_vm_has_no_next_start() {
    let connection = {
        let uri = Uri::parse("test:///default").unwrap();
        block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).unwrap()
    };
    let connect = Connect::open(Some("test:///default")).unwrap();
    let xml = "<domain type='test'><name>edit-transient</name><memory>1024</memory>\
               <os><type>hvm</type></os></domain>";
    let domain = connect.create_domain_xml(xml, 0).unwrap();
    let id = VmId::new(domain.uuid_string().unwrap());
    let libvirt: &LibvirtConnection = connection.as_any().downcast_ref().unwrap();
    let mut edit = block_on(libvirt.edit(&id)).unwrap();
    edit.definition.set_title(Some("Now"));
    edit.definition.set_cpu(&CpuModel::HostPassthrough);
    let report = block_on(libvirt.apply_changes(&id, edit)).unwrap();
    for (change, outcome) in &report.changes {
        match &change.item {
            Item::Setting(name) if name == "title" => assert_eq!(*outcome, Outcome::Applied),
            _ => assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}"),
        }
    }
    let live = DomainDef::parse(domain.xml_desc(0).unwrap()).unwrap();
    assert_eq!(live.title(), Some("Now"));
    domain.destroy().unwrap();
}

fn new_disk(edit: &mut DomainEdit, name: &str) -> String {
    let path = format!("/default-pool/{name}");
    let mut disk = Disk::new(DiskDevice::Disk, DiskBus::Virtio, DiskFormat::Qcow2);
    disk.set_source(Some(&DiskSource::File(path.clone())));
    edit.definition.add_disk(disk);
    edit.create_volume(NewVolume {
        pool: "default-pool".into(),
        path: path.clone(),
        definition: VolumeDef::new(name, 1 << 30, &DiskFormat::Qcow2),
    });
    path
}

#[test]
fn new_disks_get_an_image() {
    let vm = Vm::define("new-disk");
    let volumes = || -> Vec<String> {
        let volumes = block_on(vm.libvirt().volumes("default-pool")).unwrap();
        let names = volumes
            .iter()
            .map(|volume| volume.name().unwrap().to_owned());
        names.filter(|name| name.starts_with("new-disk")).collect()
    };
    let mut edit = vm.edit(|_| {});
    new_disk(&mut edit, "new-disk-1");
    new_disk(&mut edit, "new-disk-unused");
    edit.definition.remove_device(&DeviceRef::new("disk", 2));
    assert_eq!(edit.new_volumes().count(), 1);
    vm.apply(edit).unwrap();
    assert_eq!(volumes(), ["new-disk-1"]);

    // The name is taken, so nothing happens, and the old one stays.
    let mut edit = vm.edit(|_| {});
    new_disk(&mut edit, "new-disk-2");
    new_disk(&mut edit, "new-disk-1");
    let before = vm.stored();
    vm.apply(edit).unwrap_err();
    assert_eq!(volumes(), ["new-disk-1"]);

    // The same when libvirt refuses the settings.
    let mut edit = vm.edit(|vm| vm.element_mut().set("vcpu", Some("many")));
    new_disk(&mut edit, "new-disk-3");
    vm.apply(edit).unwrap_err();
    assert_eq!(volumes(), ["new-disk-1"]);
    assert_eq!(vm.stored(), before);
}

#[test]
fn a_new_disk_can_take_the_place_of_a_removed_one() {
    let vm = Vm::define("again");
    let mut edit = vm.edit(|_| {});
    new_disk(&mut edit, "again-1");
    edit.definition.remove_device(&DeviceRef::new("disk", 1));
    new_disk(&mut edit, "again-1");
    assert_eq!(edit.new_volumes().count(), 1);
    vm.apply(edit).unwrap();
}

#[test]
fn the_host_tells_what_there_is() {
    let vm = Vm::define("options");
    let options = block_on(vm.libvirt().host_options(&vm.id)).unwrap();
    let network = options
        .networks
        .iter()
        .find(|network| network.name == "default");
    assert!(network.is_some_and(|network| network.active));
    let pool = &options.pools[0];
    assert_eq!(
        (pool.name.as_str(), pool.path.as_str()),
        ("default-pool", "/default-pool")
    );
    assert!(pool.has_files());
    assert!(options.memory.is_some_and(|bytes| bytes > 1 << 30));
}

#[test]
fn an_edit_knows_what_will_wait() {
    let vm = Vm::define("waiting");
    vm.domain.create().unwrap();
    let waiting = |edit: &DomainEdit| -> Vec<String> {
        let changes = edit.waiting(&vm.state());
        let name = |change: &Change| match &change.item {
            Item::Setting(name) => name.clone(),
            _ => change.device_tag().unwrap_or_default().to_owned(),
        };
        changes.iter().map(name).collect()
    };
    let edit = vm.edit(|vm| {
        vm.set_title(Some("Now"));
        vm.set_cpu(&CpuModel::HostPassthrough);
        vm.add_device(Rng::new(&RngBackend::Builtin).0);
        vm.add_device(Tpm::new(TpmModel::Crb, &TpmBackend::Emulator(None)).0);
        vm.interfaces_mut().next().unwrap().set_link_up(false);
        vm.disks_mut()
            .next()
            .unwrap()
            .set_cache(Some(CacheMode::None));
    });
    assert_eq!(waiting(&edit), ["cpu", "disk", "tpm"]);
    let mut undone = edit.clone();
    undone.undo_waiting(&vm.state());
    assert_eq!(waiting(&undone), [""; 0]);
    assert_eq!(undone.definition.rngs().count(), 1);
    assert_eq!(undone.definition.title(), Some("Now"));

    let mut edit = vm.edit(|vm| {
        vm.remove_device(&DeviceRef::new("interface", 0));
    });
    assert_eq!(waiting(&edit), [""; 0]);
    edit.keep_until_shutdown(DeviceRef::new("interface", 0));
    assert_eq!(waiting(&edit), ["interface"]);

    vm.domain.destroy().unwrap();
    assert_eq!(waiting(&edit), [""; 0]);
}

/// Only what another program changed is outside, until the user has seen it.
#[test]
fn changes_to_the_stored_definition_by_others_are_told_apart() {
    let vm = Vm::define("told-apart");
    let mut model = Model::new(&vm.connection);
    model.sync();
    let outside = |model: &Model| -> Vec<String> {
        let state = model.vms[&vm.id].data.get::<DomainState>().unwrap();
        let mut edit = block_on(vm.libvirt().edit(&vm.id)).unwrap();
        edit.follow_known(state);
        let paths = edit.saved_outside().into_iter();
        paths
            .flat_map(|(change, _)| change.values)
            .map(|value| value.path)
            .collect()
    };
    assert!(outside(&model).is_empty());
    let has_title = |model: &Model, title: &str| {
        let state = model.vms[&vm.id].data.get::<DomainState>().unwrap();
        let stored = state.inactive.as_ref().unwrap();
        // Until then, the app is still changing it.
        stored.title() == Some(title) && state.known.is_some()
    };

    // The app itself.
    let edit = vm.edit(|definition| definition.set_title(Some("One")));
    vm.apply(edit).unwrap();
    model.wait_for("the first title", |model, _| has_title(model, "One"));
    assert!(outside(&model).is_empty());

    // Another program, such as `virsh edit`.
    let mut stored = vm.stored();
    let mut nics = stored.interfaces_mut();
    nics.next().unwrap().set_link_up(false);
    drop(nics);
    let connect = vm.domain.connect().unwrap();
    connect.define_domain_xml(&stored.xml()).unwrap();
    model.wait_for("the cable", |model, _| outside(model) == ["link@state"]);

    // The app again, which leaves the other one.
    let edit = vm.edit(|definition| definition.set_title(Some("Two")));
    vm.apply(edit).unwrap();
    model.wait_for("the second title", |model, _| has_title(model, "Two"));
    assert_eq!(outside(&model), ["link@state"]);

    let state = model.vms[&vm.id].data.get::<DomainState>().unwrap();
    let mut edit = block_on(vm.libvirt().edit(&vm.id)).unwrap();
    edit.follow_known(state);
    let seen = edit.saved_outside().into_iter().map(|(change, _)| change);
    vm.libvirt().saw_outside(&vm.id, seen.collect());
    model.wait_for("nothing new", |model, _| outside(model).is_empty());
}
