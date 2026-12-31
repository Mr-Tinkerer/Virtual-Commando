// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Deleting VMs on libvirt's test driver, which has storage pools without
//! real files. All tests share its state, so each uses its own objects, and
//! they take turns: a VM that goes away during a plan leaves doubts, and then
//! the plan keeps every file.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use virt::connect::Connect;
use virt::storage_vol::StorageVol;
use virtual_commando_core::test_support::block_on;
use virtual_commando_core::test_support::conformance::{Model, finish};
use virtual_commando_core::{
    AuthBroker, Connection, DeletePlan, ErrorKind, KeepReason, Provider, Uri, VmFileKind, VmId,
    VmSummary,
};
use virtual_commando_libvirt::LibvirtProvider;

struct Host {
    connection: Arc<dyn Connection>,
    /// Plays another program.
    virsh: Connect,
    model: Model,
    _turn: MutexGuard<'static, ()>,
}

impl Host {
    fn new() -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let uri = Uri::parse("test:///default").unwrap();
        let connection = block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).unwrap();
        let mut model = Model::new(&connection);
        model.sync();
        Self {
            connection,
            virsh: Connect::open(Some("test:///default")).unwrap(),
            model,
            _turn: turn,
        }
    }

    fn volume(&self, name: &str, more: &str) -> (StorageVol, String) {
        let pool = self
            .virsh
            .lookup_storage_pool_by_name("default-pool")
            .unwrap();
        let xml = format!(
            "<volume><name>{name}</name><capacity unit='M'>1</capacity>\
             <allocation unit='M'>1</allocation>{more}</volume>"
        );
        let volume = StorageVol::create_xml(&pool, &xml, 0).unwrap();
        let path = volume.path().unwrap();
        (volume, path)
    }

    fn vm(&mut self, name: &str, devices: &str) -> VmSummary {
        self.vm_with_firmware(name, "", devices)
    }

    fn vm_with_firmware(&mut self, name: &str, firmware: &str, devices: &str) -> VmSummary {
        let xml = format!(
            "<domain type='test'><name>{name}</name><memory>1024</memory>\
             <os><type>hvm</type>{firmware}</os><devices>{devices}</devices></domain>"
        );
        let domain = self.virsh.define_domain_xml(&xml).unwrap();
        let id = VmId::new(domain.uuid_string().unwrap());
        self.model
            .wait_for("the new VM", |model, _| model.vms.contains_key(&id));
        self.model.vms[&id].clone()
    }

    fn plan(&self, vm: &VmSummary) -> DeletePlan {
        block_on(self.connection.delete_plan(&vm.id)).unwrap()
    }

    fn exists(&self, path: &str) -> bool {
        self.virsh.lookup_storage_vol_by_path(path).is_ok()
    }
}

fn disk(path: &str, target: &str) -> String {
    format!(
        "<disk type='file' device='disk'><source file='{path}'/><target dev='{target}'/></disk>"
    )
}

#[test]
fn a_vm_goes_with_the_files_that_were_picked() {
    let mut host = Host::new();
    let (_, system) = host.volume("delete-system", "");
    let (_, data) = host.volume("delete-data", "");
    let (_, iso) = host.volume("delete-iso", "");
    let vm = host.vm(
        "delete-me",
        &format!(
            "{}{}<disk type='file' device='cdrom'><source file='{iso}'/><target dev='hdc'/></disk>",
            disk(&system, "vda"),
            disk(&data, "vdb")
        ),
    );

    let plan = host.plan(&vm);
    let paths: Vec<_> = plan.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        [&system, &data],
        "an ISO image is not part of the VM"
    );
    assert_eq!(plan.files[0].kind, VmFileKind::Disk("vda".into()));
    assert!(plan.files[0].size.is_some());
    assert_eq!(plan.files[0].keep, None, "{:?}", plan.files);

    let domain = host.virsh.lookup_domain_by_name("delete-me").unwrap();
    domain.create().unwrap();
    let error = finish(&host.connection.delete(&vm, plan.files.clone())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState);
    assert!(host.exists(&system));
    domain.destroy().unwrap();

    finish(&host.connection.delete(&vm, plan.files[..1].to_vec())).unwrap();
    host.model
        .wait_for("the removal", |model, _| !model.vms.contains_key(&vm.id));
    assert!(!host.exists(&system));
    assert!(host.exists(&data) && host.exists(&iso));
}

#[test]
fn files_that_others_need_are_flagged() {
    let mut host = Host::new();
    let (_, shared) = host.volume("keep-shared", "");
    let (_, base) = host.volume("keep-base", "");
    let backing = format!("<backingStore><path>{base}</path><format type='raw'/></backingStore>");
    host.volume("keep-overlay", &backing);
    let devices = format!(
        "{}{}{}{}",
        disk(&shared, "vda"),
        disk(&base, "vdb"),
        "<disk type='network' device='disk'><source protocol='nbd' name='x'>\
         <host name='example.org'/></source><target dev='vdc'/></disk>",
        "<disk type='block' device='disk'><source dev='/dev/sdz'/><target dev='vdd'/></disk>",
    );
    let vm = host.vm("keep-mine", &devices);
    let other = host.vm("keep-other", &disk(&shared, "vda"));

    let plan = host.plan(&vm);
    let reasons: Vec<_> = plan.files.iter().map(|file| file.keep.clone()).collect();
    assert_eq!(
        reasons,
        [
            Some(KeepReason::UsedBy("keep-other".into())),
            Some(KeepReason::BackingFileOf("keep-overlay".into())),
            Some(KeepReason::OutOfReach),
            Some(KeepReason::OutOfReach),
        ]
    );
    let other_plan = host.plan(&other);
    assert_eq!(
        other_plan.files[0].keep,
        Some(KeepReason::UsedBy("keep-mine".into()))
    );
}

#[test]
fn firmware_and_tpm_files_that_others_need_are_flagged() {
    let mut host = Host::new();
    let firmware = |nvram: &str| {
        format!("<loader readonly='yes' type='pflash'>/firmware/code.fd</loader>{nvram}")
    };
    let nvram = |name: &str| firmware(&format!("<nvram>/firmware/{name}.fd</nvram>"));
    let tpm = |source: &str| {
        format!(
            "<tpm model='tpm-crb'><backend type='emulator' version='2.0'>{source}</backend></tpm>"
        )
    };
    let source = |kind: &str, path: &str| tpm(&format!("<source type='{kind}' path='{path}'/>"));

    let one = host.vm_with_firmware("nvram-one", &nvram("one"), &source("dir", "/tpm/one"));
    let plan = host.plan(&one);
    let kinds: Vec<_> = plan.files.iter().map(|file| &file.kind).collect();
    assert_eq!(kinds, [&VmFileKind::Nvram, &VmFileKind::TpmState]);
    let reasons = |host: &Host, vm: &VmSummary| -> Vec<_> {
        let files = host.plan(vm).files.into_iter();
        files.map(|file| file.keep).collect()
    };
    // Nobody can tell what is in a folder on another host, and it goes as a whole.
    let unknown = Some(KeepReason::OtherContents(None));
    assert_eq!(reasons(&host, &one), [None, unknown]);
    assert_eq!(plan.files[1].path, "/tpm/one/");

    // The same file, and a file in the folder.
    let two = host.vm_with_firmware("nvram-two", &nvram("one"), &source("file", "/tpm/one/two"));
    let used_by = |name: &str| Some(KeepReason::UsedBy(name.into()));
    assert_eq!(reasons(&host, &one), vec![used_by("nvram-two"); 2]);
    assert_eq!(reasons(&host, &two), vec![used_by("nvram-one"); 2]);
    let error = finish(&host.connection.delete(&one, plan.files)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert!(host.virsh.lookup_domain_by_name("nvram-one").is_ok());

    // Other ways to name a file.
    let three = host.vm_with_firmware("nvram-three", &nvram("three"), &tpm(""));
    assert_eq!(reasons(&host, &three), [None, None]);
    let folder = format!("/swtpm/{}/tpm2", three.id);
    let new_style = firmware("<nvram type='file'><source file='/firmware/three.fd'/></nvram>");
    let four = host.vm_with_firmware("nvram-four", &new_style, &source("dir", &folder));
    assert_eq!(reasons(&host, &three), vec![used_by("nvram-four"); 2]);
    assert_eq!(reasons(&host, &four), vec![used_by("nvram-three"); 2]);
    assert_eq!(host.plan(&four).files[0].path, "/firmware/three.fd");
    let partition = firmware("<nvram type='block'><source dev='/dev/sdz1'/></nvram>");
    let five = host.vm_with_firmware("nvram-five", &partition, "");
    assert_eq!(reasons(&host, &five), [Some(KeepReason::HostDisk)]);
    assert_eq!(host.plan(&three).files[1].path, "");
}

/// The host of the test driver is not this computer, so links can't be resolved.
#[test]
fn files_that_may_be_the_same_through_a_link_are_flagged() {
    let mut host = Host::new();
    let (_, one) = host.volume("link-one", "");
    let (_, base) = host.volume("link-base", "");
    let (_, free) = host.volume("link-free", "");
    let backing = "<backingStore><path>/link/link-base</path><format type='raw'/></backingStore>";
    host.volume("link-overlay", backing);
    let disks = [(&one, "vda"), (&base, "vdb"), (&free, "vdc")];
    let disks = disks.map(|(path, target)| disk(path, target)).concat();
    let nvram = |path: &str| {
        format!("<loader readonly='yes' type='pflash'>/code.fd</loader><nvram>{path}</nvram>")
    };
    let vm = host.vm("link-mine", &disks);
    let firmware = host.vm_with_firmware("link-firmware", &nvram("/nvram/link.fd"), "");
    let other = disk("/link/link-one", "vda");
    host.vm_with_firmware("link-other", &nvram("/link/link.fd"), &other);

    let files = host.plan(&vm).files;
    let reasons: Vec<_> = files.iter().map(|file| file.keep.clone()).collect();
    let doubt = Some(KeepReason::Unchecked("link-other".into()));
    let overlay = Some(KeepReason::UncheckedFiles("/default-pool".into()));
    // The test driver has no file at the path in the overlay, and nobody can
    // tell what a missing one is built on.
    let missing = Some(KeepReason::UncheckedFiles("/link".into()));
    assert_eq!(reasons, [doubt.clone(), overlay, missing]);
    assert_eq!(host.plan(&firmware).files[0].keep, doubt);

    // The user may know better.
    finish(&host.connection.delete(&vm, files[..1].to_vec())).unwrap();
    assert!(!host.exists(&one) && host.exists(&base));
}

#[test]
fn a_file_that_someone_uses_by_now_stops_it() {
    let mut host = Host::new();
    let (_, path) = host.volume("late-disk", "");
    let vm = host.vm("late-mine", &disk(&path, "vda"));
    let plan = host.plan(&vm);
    assert_eq!(plan.files[0].keep, None);

    host.vm("late-other", &disk(&path, "vda"));
    let error = finish(&host.connection.delete(&vm, plan.files)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert!(host.exists(&path));
    assert!(host.virsh.lookup_domain_by_name("late-mine").is_ok());
}
