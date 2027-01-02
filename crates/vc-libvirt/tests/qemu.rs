// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Checks that need a real libvirt service and QEMU, which CI does not have.
//! They define a small VM without an operating system, and remove it again.
//!
//! `cargo test -p virtual-commando-libvirt --test qemu -- --ignored --test-threads=1`
//!
//! `VC_TEST_URI` picks the connection. The default is `qemu:///session`.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use virt::connect::Connect;
use virt::domain::Domain;
use virt::storage_pool::StoragePool;
use virt::sys;
use virtual_commando_core::test_support::{
    TIMEOUT, block_on,
    conformance::{self, Model},
    recv_within,
};
use virtual_commando_core::{
    AppMetadata, AuthBroker, BoxFuture, Connection, ConsoleKind, ConsoleSource, ErrorKind,
    KeepReason, ModelUpdate, NewName, NewSnapshot, PowerAction, Provider, SnapshotKind, Uri,
    VcError, VmFileKind, VmId, VmState,
};
use virtual_commando_libvirt::{
    ApplyReport, DomainEdit, DomainState, LibvirtConnection, LibvirtProvider, NetworkState,
    Outcome, PoolState, VolumeRole, new_network,
};
use virtual_commando_xml::*;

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
        let flags = sys::VIR_DOMAIN_UNDEFINE_NVRAM
            | sys::VIR_DOMAIN_UNDEFINE_TPM
            | sys::VIR_DOMAIN_UNDEFINE_SNAPSHOTS_METADATA;
        if let Err(error) = self.0.undefine_flags(flags) {
            eprintln!("could not remove {NAME}: {error}");
        }
    }
}

#[test]
#[ignore = "needs QEMU"]
fn qemu_conforms() {
    let images = Images::new();
    // Without a disk, it could have no snapshots.
    let _vm = vm_with_qcow2(&images);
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

    let ConsoleSource::Fd { kind, open, .. } = console(ConsoleKind::Spice).unwrap() else {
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

/// What the console shows of a VM that is not running depends on this.
#[test]
#[ignore = "needs QEMU"]
fn a_crash_and_a_saved_state_are_not_just_off() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let start = |model: &mut Model| {
        block_on(connection.power(&id, PowerAction::Start)).unwrap();
        model.wait_for_state(&id, VmState::Running);
    };
    let stopped = |model: &mut Model| {
        model.wait_for("the end", |model, _| !model.vms[&id].state.is_active());
        let vm = &model.vms[&id];
        (vm.state, vm.has_saved_state)
    };

    start(&mut model);
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    assert_eq!(stopped(&mut model), (VmState::Off, false));

    // Never off without the saved state, not even for a moment.
    for _ in 0..5 {
        start(&mut model);
        block_on(connection.power(&id, PowerAction::Save)).unwrap();
        assert_eq!(stopped(&mut model), (VmState::Off, true));
    }

    start(&mut model);
    let killed = Command::new("pkill")
        .args(["-KILL", "-f", &format!("guest={NAME},")])
        .status()
        .expect("this test needs pkill");
    assert!(killed.success());
    assert_eq!(stopped(&mut model), (VmState::Crashed, false));
    start(&mut model);
}

#[test]
#[ignore = "needs QEMU"]
fn saving_tells_how_far_it_is() {
    let vm = TestVm::define();
    let id = vm.id();
    vm.0.set_max_memory(1 << 20).unwrap();
    let (connection, mut model) = connect();
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let saving = connection.power(&id, PowerAction::Save);
    let saving = std::thread::spawn(move || block_on(saving));
    let mut found = Vec::new();
    while !saving.is_finished() {
        found.extend(block_on(connection.save_progress(&id)).unwrap());
    }
    saving.join().unwrap().unwrap();
    assert!(!found.is_empty());
    assert!(found.is_sorted(), "{found:?}");
    assert!(found.iter().all(|fraction| (0.0..1.0).contains(fraction)));
    assert_eq!(block_on(connection.save_progress(&id)).unwrap(), None);
}

/// Tells the panic device that the guest crashed: `mov dx, 0x505`,
/// `mov al, 1`, `out dx, al`, and then it halts.
const PANIC_GUEST: [u8; 9] = [0xba, 0x05, 0x05, 0xb0, 0x01, 0xee, 0xf4, 0xeb, 0xfd];

#[test]
#[ignore = "needs QEMU"]
fn a_preserved_vm_is_still_on() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let images = Images::new();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit(|edit| {
        let disk = images.disk("panic.img", DiskDevice::Disk, DiskBus::Virtio);
        edit.definition.add_disk(disk);
    });
    let mut sector = [0; 512];
    sector[..PANIC_GUEST.len()].copy_from_slice(&PANIC_GUEST);
    sector[510..].copy_from_slice(&[0x55, 0xaa]);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(images.0.join("panic.img"));
    file.unwrap().write_all(&sector).unwrap();
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let xml = xml
        .replace(
            "<on_crash>destroy</on_crash>",
            "<on_crash>preserve</on_crash>",
        )
        .replace("</devices>", "<panic model='isa'/></devices>");
    assert!(xml.contains("preserve"), "{xml}");
    Connect::open(Some(uri().as_str()))
        .unwrap()
        .define_domain_xml(&xml)
        .unwrap();

    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Preserved);
    assert!(vm.0.is_active().unwrap());
    assert!(model.vms[&id].state.is_active());
    assert!(model.vms[&id].run.is_some());
    let error = block_on(connection.power(&id, PowerAction::Start)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Preserved);
}

/// Saving has an event, but discarding has none.
#[test]
#[ignore = "needs QEMU"]
fn saved_states_of_another_program_are_noticed() {
    let vm = TestVm::define();
    let id = vm.id();
    let (_connection, mut model) = connect();
    for _ in 0..10 {
        vm.0.create().unwrap();
        model.wait_for_state(&id, VmState::Running);
        vm.0.managed_save(0).unwrap();
        model.wait_for("the end", |model, _| !model.vms[&id].state.is_active());
        assert!(model.vms[&id].has_saved_state, "off without a saved state");

        vm.0.managed_save_remove(0).unwrap();
        let removed = Instant::now();
        model.wait_for("no saved state", |model, _| !model.vms[&id].has_saved_state);
        assert_eq!(model.vms[&id].state, VmState::Off);
        let time = removed.elapsed();
        assert!(time < Duration::from_secs(2), "{time:?}");
    }
}

/// Encrypts a password for a SPICE display, with the program of OpenSSL.
fn encrypted(password: &str, public_key: &[u8]) -> Vec<u8> {
    let key = std::env::temp_dir().join(format!("{NAME}.der"));
    std::fs::write(&key, public_key).unwrap();
    let mut openssl = Command::new("openssl")
        .args(["pkeyutl", "-encrypt", "-pubin", "-keyform", "DER"])
        .args(["-pkeyopt", "rsa_padding_mode:oaep", "-inkey"])
        .arg(&key)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("this test needs openssl");
    let mut input = openssl.stdin.take().unwrap();
    write!(input, "{password}\0").unwrap();
    drop(input);
    let output = openssl.wait_with_output().unwrap();
    std::fs::remove_file(&key).unwrap();
    assert!(output.status.success());
    output.stdout
}

/// Starts the SPICE protocol. Returns whether the display takes the password.
fn takes_password(display: std::os::fd::OwnedFd, password: &str) -> bool {
    let mut socket = std::os::unix::net::UnixStream::from(display);
    let mut number = [0; 4];
    // The header, and a main channel without capabilities.
    let mut hello = b"REDQ".to_vec();
    for number in [2_u32, 2, 18, 0] {
        hello.extend(number.to_le_bytes());
    }
    hello.extend([1, 0]);
    for number in [0_u32, 0, 18] {
        hello.extend(number.to_le_bytes());
    }
    socket.write_all(&hello).unwrap();
    let mut header = [0; 12];
    socket.read_exact(&mut header).unwrap();
    socket.read_exact(&mut number).unwrap();
    let mut reply = vec![0; u32::from_le_bytes(number) as usize];
    socket.read_exact(&mut reply).unwrap();
    assert_eq!(reply[..4], [0; 4], "the display does not talk to us");
    socket
        .write_all(&encrypted(password, &reply[4..166]))
        .unwrap();
    socket.read_exact(&mut number).unwrap();
    number == [0; 4]
}

#[test]
#[ignore = "needs QEMU"]
fn a_console_needs_the_password_of_the_display() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    for password in [None, Some("secret")] {
        settings.edit(|edit| {
            let mut display = edit.definition.graphics_mut().next().unwrap();
            display.set_password(password);
        });
        block_on(connection.power(&id, PowerAction::Start)).unwrap();
        model.wait_for_state(&id, VmState::Running);
        let source = block_on(connection.console_source(&id, ConsoleKind::Spice)).unwrap();
        let ConsoleSource::Fd { open, .. } = source else {
            panic!("not a local console");
        };
        let takes = |text| takes_password(block_on(open()).unwrap(), text);
        assert_eq!(takes(""), password.is_none());
        assert_eq!(takes("wrong"), password.is_none());
        assert!(takes("secret"));
        block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
        model.wait_for_state(&id, VmState::Off);
    }
}

/// Empty images in a folder of their own.
struct Images(std::path::PathBuf);

impl Images {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(NAME);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn file(&self, name: &str) -> DiskSource {
        let path = self.0.join(name);
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(16 << 20).unwrap();
        DiskSource::File(path.to_str().unwrap().into())
    }

    fn disk(&self, name: &str, device: DiskDevice, bus: DiskBus) -> Disk<Element> {
        let mut disk = Disk::new(device, bus, DiskFormat::Raw);
        disk.set_source(Some(&self.file(name)));
        disk
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Settings<'a> {
    vm: &'a TestVm,
    connection: Arc<dyn Connection>,
}

impl Settings<'_> {
    fn libvirt(&self) -> &LibvirtConnection {
        self.connection.as_any().downcast_ref().unwrap()
    }

    fn edit(&self, change: impl FnOnce(&mut DomainEdit)) -> ApplyReport {
        let id = self.vm.id();
        let mut edit = block_on(self.libvirt().edit(&id)).unwrap();
        change(&mut edit);
        block_on(self.libvirt().apply_changes(&id, edit)).unwrap_or_else(|error| {
            panic!("{}", error.full_text());
        })
    }

    /// Fails unless everything worked right away.
    fn edit_now(&self, change: impl FnOnce(&mut DomainDef)) {
        let report = self.edit(|edit| change(&mut edit.definition));
        assert!(!report.changes.is_empty());
        for (change, outcome) in &report.changes {
            assert_eq!(*outcome, Outcome::Applied, "{change:#?}");
        }
    }

    fn live(&self) -> DomainDef {
        DomainDef::parse(self.vm.0.xml_desc(0).unwrap()).unwrap()
    }
}

#[test]
#[ignore = "needs QEMU"]
fn a_vm_starts_in_other_ways() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let images = Images::new();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit(|edit| {
        let disk = images.disk("disk.img", DiskDevice::Disk, DiskBus::Virtio);
        edit.definition.add_disk(disk);
    });
    let power = |action| block_on(connection.power(&id, action)).unwrap();

    power(PowerAction::StartPaused);
    model.wait_for_state(&id, VmState::Paused);
    let first_run = model.vms[&id].run.clone();
    assert!(first_run.is_some());
    power(PowerAction::Resume);
    model.wait_for_state(&id, VmState::Running);
    let activity = block_on(connection.device_activity(&id)).unwrap();
    assert!(activity.contains_key("vda"), "{activity:?}");
    power(PowerAction::ForceOff);
    model.wait_for_state(&id, VmState::Off);
    assert_eq!(model.vms[&id].run, None);
    let activity = block_on(connection.device_activity(&id)).unwrap();
    assert!(activity.is_empty(), "{activity:?}");

    power(PowerAction::Start);
    model.wait_for_state(&id, VmState::Running);
    assert_ne!(model.vms[&id].run, first_run);
}

/// A guest that only knows the power button, and turns off when it is pressed.
const BUTTON_GUEST: [u8; 30] = [
    0xb8, 0x00, 0x01, // mov ax, 0x100: the bit of the power button
    0xba, 0x02, 0x06, // mov dx, 0x602: what ACPI should notice
    0xef, // out dx, ax
    0xba, 0x00, 0x06, // mov dx, 0x600: what has happened
    0xed, // in ax, dx
    0xf6, 0xc4, 0x01, // test ah, 1
    0x74, 0xfa, // jz back to the `in`
    0xb8, 0x00, 0x20, // mov ax, 0x2000: turn off
    0xba, 0x04, 0x06, // mov dx, 0x604
    0xef, // out dx, ax
    0xeb, 0xfe, // stay here
    0x90, 0x90, 0x90, 0x90, 0x90,
];

#[test]
#[ignore = "needs QEMU"]
fn a_restart_of_the_guest_is_announced() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let images = Images::new();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    let power = |action| block_on(connection.power(&id, action)).unwrap();
    let updates = connection.updates();
    let reboots = |model: &mut Model, seconds| {
        let end = Instant::now() + Duration::from_secs(seconds);
        let mut count = 0;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match recv_within(&updates, left) {
                Some(ModelUpdate::Rebooted(vm)) if vm == id => count += 1,
                Some(ModelUpdate::Changed(vm)) => {
                    model.vms.insert(vm.id.clone(), vm);
                }
                _ => {}
            }
        }
        count
    };

    // Without a system, nobody listens.
    power(PowerAction::Start);
    model.wait_for_state(&id, VmState::Running);
    reboots(&mut model, 5);
    let run = model.vms[&id].run.clone();
    power(PowerAction::Reboot);
    power(PowerAction::ShutDown);
    assert_eq!(reboots(&mut model, 5), 0);
    assert_eq!(model.vms[&id].state, VmState::Running);
    power(PowerAction::ForceReset);
    assert!(reboots(&mut model, 3) > 0);
    assert_eq!(model.vms[&id].run, run);
    power(PowerAction::ForceOff);
    model.wait_for_state(&id, VmState::Off);

    settings.edit(|edit| {
        let disk = images.disk("button.img", DiskDevice::Disk, DiskBus::Virtio);
        edit.definition.add_disk(disk);
    });
    let mut sector = [0; 512];
    sector[..BUTTON_GUEST.len()].copy_from_slice(&BUTTON_GUEST);
    sector[510..].copy_from_slice(&[0x55, 0xaa]);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(images.0.join("button.img"));
    file.unwrap().write_all(&sector).unwrap();
    power(PowerAction::Start);
    model.wait_for_state(&id, VmState::Running);
    reboots(&mut model, 8);
    let run = model.vms[&id].run.clone();
    power(PowerAction::Reboot);
    assert!(reboots(&mut model, 8) > 0);
    assert_eq!(model.vms[&id].state, VmState::Running);
    assert_eq!(model.vms[&id].run, run);
    power(PowerAction::ShutDown);
    model.wait_for_state(&id, VmState::Off);
}

#[test]
#[ignore = "needs QEMU"]
fn forcing_off_ends_saving_the_state() {
    let vm = TestVm::define();
    let id = vm.id();
    // So that saving takes a moment.
    let flags = sys::VIR_DOMAIN_AFFECT_CONFIG | sys::VIR_DOMAIN_MEM_MAXIMUM;
    vm.0.set_memory_flags(2 << 20, flags).unwrap();
    let (connection, mut model) = connect();
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let saving = connection.power(&id, PowerAction::Save);
    std::thread::sleep(Duration::from_millis(50));
    let forced = block_on(connection.power(&id, PowerAction::ForceOff));
    let saved = block_on(saving);
    model.wait_for_state(&id, VmState::Off);
    // Half a state must not stay, whichever of them was first.
    let is_saved = saved.is_ok();
    assert!(forced.is_ok() || is_saved, "{forced:?} {saved:?}");
    if model.vms[&id].has_saved_state != is_saved {
        model.wait_for("the saved state", |model, _| {
            model.vms[&id].has_saved_state == is_saved
        });
    }
}

/// More VMs than the app has threads for a connection, with an emulator that
/// takes long to start.
#[test]
#[ignore = "needs QEMU"]
fn slow_starts_do_not_hold_up_other_vms() {
    let folder = std::env::temp_dir().join(format!("{NAME}-slow"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let emulator = folder.join("qemu");
    // Only for the VM itself, not when libvirt asks what QEMU can do.
    let script = "#!/bin/sh\ncase \"$*\" in *guest=*) sleep 8;; esac\n\
                  exec /usr/bin/qemu-system-x86_64 \"$@\"\n";
    std::fs::write(&emulator, script).unwrap();
    std::fs::set_permissions(&emulator, std::fs::Permissions::from_mode(0o755)).unwrap();

    let vm = TestVm::define();
    let id = vm.id();
    let slow: Vec<_> = (0..5)
        .map(|number| {
            let xml = format!(
                "<domain type='qemu'><name>{NAME}-slow-{number}</name>\
                 <memory unit='MiB'>64</memory><os><type machine='q35'>hvm</type></os>\
                 <devices><emulator>{}</emulator></devices></domain>",
                emulator.display()
            );
            let connect = Connect::open(Some(uri().as_str())).unwrap();
            TestVm(connect.define_domain_xml(&xml).unwrap())
        })
        .collect();
    let (connection, mut model) = connect();
    let power = |id: &VmId, action| connection.power(id, action);
    block_on(power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);

    let started = Instant::now();
    let mut starts: Vec<_> = slow
        .iter()
        .map(|vm| power(&vm.id(), PowerAction::Start))
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    block_on(power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    let time = started.elapsed();
    assert!(time < Duration::from_secs(5), "{time:?}");
    // The last one still waits for its turn, and then does not start.
    block_on(power(&slow[4].id(), PowerAction::ForceOff)).unwrap();
    let last = block_on(starts.pop().unwrap()).unwrap_err();
    assert_eq!(last.kind(), ErrorKind::Cancelled);
    let notes = AppMetadata::Notes(Some("text".into()));
    block_on(connection.set_app_metadata(&id, notes)).unwrap();
    let time = started.elapsed();
    assert!(time < Duration::from_secs(7), "{time:?}");

    for start in starts {
        block_on(start).unwrap();
    }
    assert!(!slow[4].0.is_active().unwrap());
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The items of the pending changes, as the app sees them.
fn pending(model: &Model, id: &VmId) -> Vec<String> {
    let state = model.vms[id].data.get::<DomainState>().unwrap();
    let name = |change: &Change| match &change.item {
        Item::Setting(name) => name.clone(),
        _ => change.device_tag().unwrap_or_default().to_owned(),
    };
    state.pending.iter().map(name).collect()
}

#[test]
#[ignore = "needs QEMU"]
fn settings_change_while_the_vm_runs() {
    let images = Images::new();
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit_now(|vm| {
        vm.set_vcpus(1, 4);
        vm.set_memory(96 << 20, 128 << 20);
        vm.add_disk(images.disk("system", DiskDevice::Disk, DiskBus::Virtio));
        vm.add_disk(images.disk("a.iso", DiskDevice::CdRom, DiskBus::Sata));
        let nic = Interface::new(&NicSource::User(UserBackend::Slirp), NicModel::Virtio);
        vm.add_device(nic.0);
        vm.add_device(
            Element::new("controller")
                .with("@type", "usb")
                .with("@model", "qemu-xhci"),
        );
        vm.add_device(Element::new("controller").with("@type", "virtio-serial"));
        // Free slots for hot-plugging.
        for _ in 0..12 {
            let port = Element::new("controller").with("@type", "pci");
            vm.add_device(port.with("@model", "pcie-root-port"));
        }
    });
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    assert_eq!(pending(&model, &id), [""; 0]);
    assert!(!settings.live().has_added_vcpus());

    // Removable media.
    let set_media = |vm: &mut DomainDef, source: Option<&DiskSource>| {
        vm.disks_mut().nth(1).unwrap().set_source(source);
    };
    let other = images.file("b.iso");
    settings.edit_now(|vm| set_media(vm, Some(&other)));
    assert_eq!(
        settings.live().disks().nth(1).unwrap().source(),
        Some(other)
    );
    settings.edit_now(|vm| set_media(vm, None));
    assert_eq!(settings.live().disks().nth(1).unwrap().source(), None);

    // Values that can change at any time.
    settings.edit_now(|vm| {
        vm.set_title(Some("Hot"));
        vm.set_vcpus(3, 4);
        vm.set_memory(64 << 20, 128 << 20);
        vm.interfaces_mut().next().unwrap().set_link_up(false);
    });
    let live = settings.live();
    assert_eq!((live.title(), live.vcpus()), (Some("Hot"), 3));
    assert!(live.has_added_vcpus());
    assert!(!live.interfaces().next().unwrap().link_up());

    // New devices.
    settings.edit_now(|vm| {
        vm.add_disk(images.disk("virtio", DiskDevice::Disk, DiskBus::Virtio));
        vm.add_disk(images.disk("scsi", DiskDevice::Disk, DiskBus::Scsi));
        vm.add_disk(images.disk("usb", DiskDevice::Disk, DiskBus::Usb));
        let nic = Interface::new(&NicSource::User(UserBackend::Slirp), NicModel::E1000e);
        vm.add_device(nic.0);
        vm.add_device(Rng::new(&RngBackend::Builtin).0);
        vm.add_device(Channel::guest_agent().0);
    });
    let live = settings.live();
    assert_eq!((live.disks().count(), live.interfaces().count()), (5, 2));
    let state = block_on(settings.libvirt().edit(&id)).unwrap();
    let nics = |vm: &DomainDef| -> Vec<_> {
        vm.interfaces()
            .map(|nic| nic.mac().unwrap().to_owned())
            .collect()
    };
    assert_eq!(nics(&live), nics(&state.definition));

    // Some changes have to wait, and the others do not wait with them.
    let report = settings.edit(|edit| {
        let vm = &mut edit.definition;
        vm.set_cpu(&CpuModel::Custom("Nehalem".into()));
        vm.disks_mut()
            .next()
            .unwrap()
            .set_cache(Some(CacheMode::Unsafe));
        vm.add_device(Tpm::new(TpmModel::Crb, &TpmBackend::Passthrough("/dev/tpm0".into())).0);
        let mut nics = vm.interfaces_mut();
        nics.next().unwrap().set_link_up(true);
        nics.next().unwrap().set_model(Some(NicModel::Rtl8139));
    });
    let waiting = |report: &ApplyReport| {
        let waits = |(_, outcome): &&(Change, Outcome)| *outcome == Outcome::NextStart(None);
        report.changes.iter().filter(waits).count()
    };
    assert_eq!(
        (report.changes.len(), waiting(&report)),
        (5, 4),
        "{report:#?}"
    );
    model.wait_for("the pending changes", |model, _| {
        let mut items = pending(model, &id);
        items.sort();
        items == ["cpu", "disk", "interface", "tpm"]
    });

    // Undo the one that this computer may not have.
    settings.edit_now(|vm| {
        vm.remove_device(&DeviceRef::new("tpm", 0));
    });

    // Nothing in the VM answers when a PCI device should go. USB has no such
    // question.
    let report = settings.edit(|edit| {
        let usb = |disk: Disk<&Element>| disk.bus() == Some(DiskBus::Usb);
        let usb = edit.definition.disks().position(usb).unwrap();
        edit.definition.remove_device(&DeviceRef::new("disk", usb));
    });
    assert_eq!(report.changes[0].1, Outcome::Applied, "{report:#?}");
    let report = settings.edit(|edit| {
        edit.definition.remove_device(&DeviceRef::new("rng", 0));
        edit.definition.remove_device(&DeviceRef::new("channel", 0));
        edit.keep_until_shutdown(DeviceRef::new("channel", 0));
    });
    let outcomes: Vec<_> = report.changes.iter().map(|(_, outcome)| outcome).collect();
    assert!(outcomes.contains(&&Outcome::Requested), "{report:#?}");
    assert!(outcomes.contains(&&Outcome::NextStart(None)), "{report:#?}");

    // Disks grow and never shrink.
    let report = settings.edit(|edit| {
        edit.grow_disk("vda", 32 << 20);
        edit.grow_disk("vdb", 1 << 20);
        edit.grow_disk("vdz", 1 << 20);
    });
    assert_eq!(report.disks[0], ("vda".into(), Outcome::Applied));
    assert_eq!(vm.0.block_info("vda", 0).unwrap().capacity, 32 << 20);
    assert!(matches!(report.disks[1].1, Outcome::Failed(_)));
    assert!(matches!(report.disks[2].1, Outcome::Failed(_)));
    assert_eq!(vm.0.block_info("vdb", 0).unwrap().capacity, 16 << 20);

    // After a restart, everything is as it should be.
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    assert_eq!(pending(&model, &id), [""; 0]);
    let live = settings.live();
    assert!(!live.has_added_vcpus());
    assert_eq!(live.rngs().count() + live.channels().count(), 0);
    assert_eq!(
        live.disks().next().unwrap().cache(),
        Some(CacheMode::Unsafe)
    );
}

/// The running VM and the stored definition can be different before.
#[test]
#[ignore = "needs QEMU"]
fn a_device_changes_right_away() {
    let images = Images::new();
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, _model) = connect();
    let settings = Settings {
        vm: &vm,
        connection,
    };
    let (first, waiting) = (images.file("a.iso"), images.file("b.iso"));
    settings.edit_now(|vm| {
        vm.add_disk(Disk::new(DiskDevice::CdRom, DiskBus::Sata, DiskFormat::Raw));
        for _ in 0..2 {
            let nic = Interface::new(&NicSource::User(UserBackend::Slirp), NicModel::Virtio);
            vm.add_device(nic.0);
        }
    });
    vm.0.create().unwrap();
    let saved = || block_on(settings.libvirt().edit(&id)).unwrap().definition;
    let device = |tag, index| DeviceRef::new(tag, index);
    let source = |vm: &DomainDef| Disk(vm.device(&device("disk", 0)).unwrap()).source();
    let link = |vm: &DomainDef| Interface(vm.device(&device("interface", 0)).unwrap()).link_up();
    // What `virsh` does without options.
    let update = |change: &dyn Fn(&mut DomainDef) -> Element| {
        let xml = change(&mut settings.live()).to_string();
        let flags = sys::VIR_DOMAIN_AFFECT_LIVE;
        vm.0.update_device_flags(&xml, flags).unwrap();
    };
    let insert = |disc: &DiskSource| {
        update(&|vm| {
            let disk = vm.device_mut(&device("disk", 0)).unwrap();
            Disk(&mut *disk).set_source(Some(disc));
            disk.clone()
        });
    };
    let gone = || VcError::new(ErrorKind::NotFound, "gone");
    let now = |change: fn(&mut DomainDef) -> Option<()>| {
        let change = move |vm: &mut DomainDef, _: Option<&DomainDef>| change(vm).ok_or_else(gone);
        block_on(settings.libvirt().change_now(&id, change))
    };

    update(&|vm| {
        let nic = vm.device_mut(&device("interface", 0)).unwrap();
        Interface(&mut *nic).set_link_up(false);
        nic.clone()
    });
    assert_eq!((link(&settings.live()), link(&saved())), (false, true));
    now(|vm| {
        vm.interfaces_mut().next()?.set_link_up(true);
        Some(())
    })
    .unwrap();
    assert!(link(&settings.live()) && link(&saved()));

    let eject = || {
        now(|vm| {
            vm.disks_mut().next()?.set_source(None);
            Some(())
        })
    };
    insert(&first);
    assert_eq!(
        (source(&settings.live()), source(&saved())),
        (Some(first), None)
    );
    eject().unwrap();
    assert_eq!(source(&settings.live()), None);

    // Only the stored definition lacks the device.
    insert(&waiting);
    let mut without = saved();
    without.remove_device(&device("disk", 0));
    let connect_directly = vm.0.connect().unwrap();
    connect_directly.define_domain_xml(&without.xml()).unwrap();
    eject().unwrap();
    assert_eq!(
        (source(&settings.live()), saved().disks().count()),
        (None, 0)
    );

    // A device that the running VM does not have.
    let change = |vm: &mut DomainDef| vm.interfaces_mut().nth(2).map(drop);
    assert_eq!(now(change).unwrap_err().kind(), ErrorKind::NotFound);
}

/// What `virsh` changes only in the running VM does not wait for anything.
#[test]
#[ignore = "needs QEMU"]
fn changes_from_outside_are_told_apart() {
    let images = Images::new();
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit_now(|vm| {
        vm.add_disk(Disk::new(DiskDevice::CdRom, DiskBus::Sata, DiskFormat::Raw));
        let nic = Interface::new(&NicSource::User(UserBackend::Slirp), NicModel::Virtio);
        vm.add_device(nic.0);
    });
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);

    let update = |tag, change: &dyn Fn(&mut Element)| {
        let mut live = settings.live();
        let device = live.device_mut(&DeviceRef::new(tag, 0)).unwrap();
        change(device);
        let flags = sys::VIR_DOMAIN_AFFECT_LIVE;
        vm.0.update_device_flags(&device.to_string(), flags)
            .unwrap();
        settings.libvirt().refresh(&id);
    };
    let outside = |model: &Model| {
        let state = model.vms[&id].data.get::<DomainState>().unwrap();
        assert_eq!(state.pending, []);
        let tags = state.outside.iter().map(|change| change.device_tag());
        let mut tags: Vec<_> = tags.flatten().map(str::to_owned).collect();
        tags.sort();
        tags
    };
    let disc = images.file("a.iso");
    update("interface", &|nic| Interface(nic).set_link_up(false));
    update("disk", &|disk| Disk(disk).set_source(Some(&disc)));
    model.wait_for("both changes", |model, _| {
        outside(model) == ["disk", "interface"]
    });

    let edit = |model: &Model| {
        let state = model.vms[&id].data.get::<DomainState>().unwrap();
        let mut edit = block_on(settings.libvirt().edit(&id)).unwrap();
        edit.show_outside(state);
        assert_eq!(edit.waiting(state), []);
        edit
    };
    let apply = |edit| {
        let report = block_on(settings.libvirt().apply_changes(&id, edit)).unwrap();
        for (change, outcome) in &report.changes {
            assert_eq!(*outcome, Outcome::Applied, "{change:?}");
        }
        report.changes.len()
    };
    let link = |vm: &DomainDef| vm.interfaces().next().unwrap().link_up();
    let source = |vm: &DomainDef| vm.disks().next().unwrap().source();
    let saved = || block_on(settings.libvirt().edit(&id)).unwrap().definition;

    // Another change leaves both alone, in the VM and in what is stored.
    let mut other = edit(&model);
    assert!(!link(&other.definition));
    assert_eq!(source(&other.definition), Some(disc.clone()));
    other.definition.set_description(Some("text"));
    assert_eq!(apply(other), 1);
    assert_eq!((link(&settings.live()), link(&saved())), (false, true));
    assert_eq!(source(&settings.live()), Some(disc.clone()));
    assert_eq!(source(&saved()), None);

    // Continuing from a saved state is not a new start.
    block_on(connection.power(&id, PowerAction::Save)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    assert_eq!(outside(&model), ["disk", "interface"]);

    // Taking one back only changes the running VM.
    let mut back = edit(&model);
    back.definition
        .interfaces_mut()
        .next()
        .unwrap()
        .set_link_up(true);
    assert_eq!(apply(back), 1);
    assert!(link(&settings.live()) && link(&saved()));
    model.wait_for("only the disc", |model, _| outside(model) == ["disk"]);

    // It is gone after the VM was off.
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    assert!(outside(&model).is_empty());
    assert_eq!(source(&settings.live()), None);
}

/// The app was closed while other programs changed the VM.
#[test]
#[ignore = "needs QEMU"]
fn changes_from_outside_are_found_after_a_restart_of_the_app() {
    let folder = std::env::temp_dir().join("virtual-commando-test-past");
    let _ = std::fs::remove_dir_all(&folder);
    virtual_commando_libvirt::keep_past_in(folder.clone());
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    drop((connection, model));

    let nic = Interface::new(&NicSource::User(UserBackend::Slirp), NicModel::Virtio);
    let nic = nic.0.to_string();
    let live = sys::VIR_DOMAIN_AFFECT_LIVE;
    vm.0.attach_device_flags(&nic, live).unwrap();
    let rng = "<rng model='virtio'><backend model='random'>/dev/urandom</backend></rng>";
    let config = sys::VIR_DOMAIN_AFFECT_CONFIG;
    vm.0.attach_device_flags(rng, config).unwrap();

    // Twice, because the first one also writes down what it found.
    for _ in 0..2 {
        let (_connection, model) = connect();
        let state = model.vms[&id].data.get::<DomainState>().unwrap();
        let tags = |changes: &[Change]| -> Vec<_> {
            let tags = changes.iter().filter_map(Change::device_tag);
            tags.map(str::to_owned).collect()
        };
        assert_eq!(tags(&state.outside), ["interface"]);
        assert_eq!(tags(&state.pending), ["rng"]);
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Two of the models only know the first unit of each target.
#[test]
#[ignore = "needs QEMU"]
fn a_vm_starts_with_every_scsi_controller() {
    let images = Images::new();
    let vm = TestVm::define();
    let (connection, _model) = connect();
    let settings = Settings {
        vm: &vm,
        connection,
    };
    settings.edit_now(|vm| {
        vm.add_disk(images.disk("a.iso", DiskDevice::CdRom, DiskBus::Sata));
        vm.add_disk(images.disk("one", DiskDevice::Disk, DiskBus::Scsi));
        vm.add_disk(images.disk("two", DiskDevice::Disk, DiskBus::Scsi));
    });
    for model in [
        "vmpvscsi",
        "lsilogic",
        "lsisas1068",
        "am53c974",
        "lsisas1078",
        "virtio-scsi",
    ] {
        settings.edit_now(|vm| {
            let is_scsi = |device: &Element| device.get("@type") == Some("scsi");
            let mut places = vm.device_refs().filter(|(_, device)| is_scsi(device));
            let place = places.next().unwrap().0;
            drop(places);
            vm.set_controller_model(&place, Some(model));
        });
        vm.0.create()
            .unwrap_or_else(|error| panic!("{model}: {error}"));
        vm.0.destroy().unwrap();
    }
}

/// Such as an ISA port that keeps the PCI address of the model before.
#[test]
#[ignore = "needs QEMU"]
fn a_vm_starts_after_a_new_model_was_undone() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit_now(|vm| {
        for serial in [SerialModel::Isa, SerialModel::Debug] {
            let mut port = CharDevice::new("serial", &CharKind::Pty);
            port.set_serial_model(&serial);
            vm.add_device(port.0);
        }
        vm.add_device(Sound::new(&SoundModel::Ich9).0);
        vm.add_device(Watchdog::new(&WatchdogModel::I6300Esb).0);
        let usb = Element::new("controller").with("@type", "usb");
        vm.add_device(usb.with("@model", "qemu-xhci"));
    });
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let before = settings.live();

    settings.edit(|edit| {
        let vm = &mut edit.definition;
        for mut port in vm.serials_mut() {
            port.set_serial_model(&SerialModel::Pci);
        }
        let sound = vm.device_mut(&DeviceRef::new("sound", 0)).unwrap();
        Sound(sound).set_model(&SoundModel::Usb);
        let video = &VideoModel::Vga;
        vm.videos_mut().next().unwrap().set_model(video);
    });
    model.wait_for("the pending changes", |model, _| {
        !pending(model, &id).is_empty()
    });
    let state = model.vms[&id].data.get::<DomainState>().unwrap().clone();
    settings.edit(|edit| {
        assert!(!edit.waiting(&state).is_empty());
        edit.undo_waiting(&state);
    });
    model.wait_for("no pending changes", |model, _| {
        pending(model, &id).is_empty()
    });

    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    assert_eq!(pending_changes(&before, &settings.live()), []);
}

/// Two equal tablets stand for two equal devices of the host here.
#[test]
#[ignore = "needs QEMU"]
fn the_right_one_of_two_equal_devices_is_unplugged() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit_now(|vm| {
        let usb = Element::new("controller").with("@type", "usb");
        vm.add_device(usb.with("@model", "qemu-xhci"));
        for port in ["1", "2"] {
            let tablet = Element::new("input").with("@type", "tablet");
            let tablet = tablet.with("@bus", "usb").with("address@type", "usb");
            vm.add_device(tablet.with("address@bus", "0").with("address@port", port));
        }
    });
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let ports = |vm: &DomainDef| -> Vec<String> {
        let tablets = vm.devices().filter(|device| device.name() == "input");
        tablets
            .filter_map(|tablet| tablet.get("address@port").map(str::to_owned))
            .collect()
    };
    assert_eq!(ports(&settings.live()), ["1", "2"]);

    settings.edit_now(|vm| {
        let first = vm
            .devices()
            .filter(|device| device.name() == "input")
            .position(|device| device.get("address@port") == Some("1"));
        vm.remove_device(&DeviceRef::new("input", first.unwrap()));
    });
    assert_eq!(ports(&settings.live()), ["2"]);
    assert_eq!(pending(&model, &id), [""; 0]);
}

#[test]
#[ignore = "needs QEMU"]
fn a_removed_device_comes_back_as_it_was() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    let own_socket = std::env::temp_dir().join(format!("{NAME}-{}.sock", std::process::id()));
    settings.edit_now(|vm| {
        let vnc = Element::new("graphics").with("@type", "vnc");
        vm.add_device(vnc.with("@autoport", "yes"));
        for (name, path) in [("automatic", None), ("own", own_socket.to_str())] {
            let mut channel = Element::new("channel")
                .with("@type", "unix")
                .with("target@type", "virtio")
                .with("target@name", name);
            if let Some(path) = path {
                channel = channel
                    .with("source@mode", "bind")
                    .with("source@path", path);
            }
            vm.add_device(channel);
        }
    });
    let vnc = DeviceRef::new("graphics", 1);
    let start = |model: &mut Model| {
        block_on(connection.power(&id, PowerAction::Start)).unwrap();
        model.wait_for_state(&id, VmState::Running);
    };
    let saved = || block_on(settings.libvirt().edit(&id)).unwrap().definition;

    // The address and the path that libvirt picks are not the user's.
    start(&mut model);
    assert_eq!(pending(&model, &id), [""; 0]);
    assert_eq!(saved().device(&vnc).unwrap().get("listen@address"), None);
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);

    // This address is the user's, although libvirt would pick the same.
    settings.edit_now(|vm| {
        let vnc = vm.device_mut(&vnc).unwrap();
        vnc.set("@listen", Some("127.0.0.1"));
        vnc.set("listen@address", Some("127.0.0.1"));
    });
    start(&mut model);
    assert_eq!(pending(&model, &id), [""; 0]);
    let before = saved();
    settings.edit(|edit| {
        for device in [
            vnc.clone(),
            DeviceRef::new("channel", 1),
            DeviceRef::new("channel", 0),
        ] {
            edit.definition.remove_device(&device);
            edit.keep_until_shutdown(device);
        }
    });
    model.wait_for("the removed devices", |model, _| {
        pending(model, &id).len() == 3
    });
    let state = model.vms[&id].data.get::<DomainState>().unwrap().clone();
    settings.edit(|edit| edit.undo_waiting(&state));
    model.wait_for("no pending changes", |model, _| {
        pending(model, &id).is_empty()
    });
    assert_eq!(diff(&before, &saved()), []);

    // The display keeps its address until the VM shuts down.
    settings.edit(|edit| {
        let vnc = edit.definition.device_mut(&vnc).unwrap();
        vnc.set("@listen", None);
        vnc.set("listen@address", None);
    });
    model.wait_for("the pending address", |model, _| {
        pending(model, &id) == ["graphics"]
    });
}

/// Whether libvirt can find one for a PC. Arch has none.
fn has_firmware_with_keys() -> bool {
    // A file in the first folder replaces the one with its name in the second.
    let folders = ["/etc/qemu/firmware", "/usr/share/qemu/firmware"];
    let mut files = std::collections::HashMap::new();
    for file in folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
    {
        for file in file.flatten() {
            let text = std::fs::read_to_string(file.path()).unwrap_or_default();
            files.entry(file.file_name()).or_insert(text);
        }
    }
    files.values().any(|text| {
        ["\"flash\"", "\"x86_64\"", "\"enrolled-keys\""]
            .iter()
            .all(|part| text.contains(part))
    })
}

/// Needs the UEFI images, and qemu-system-modules-spice on Ubuntu.
#[test]
#[ignore = "needs QEMU"]
fn qemu_accepts_what_the_forms_write() {
    let images = Images::new();
    let vm = TestVm::define();
    let (connection, _model) = connect();
    let settings = Settings {
        vm: &vm,
        connection,
    };
    let secure = Firmware::Uefi { secure_boot: true };
    let has_keys = has_firmware_with_keys();
    if !has_keys {
        let id = vm.id();
        let mut edit = block_on(settings.libvirt().edit(&id)).unwrap();
        edit.definition.set_firmware(secure);
        let error = block_on(settings.libvirt().apply_changes(&id, edit)).unwrap_err();
        assert!(error.summary().contains("Secure Boot keys"), "{error:?}");
        assert!(error.fix().is_some() && error.detail().is_some());
    }
    for firmware in [
        has_keys.then_some(secure),
        Some(Firmware::UefiWithoutKeys),
        Some(Firmware::Uefi { secure_boot: false }),
        Some(Firmware::Bios),
    ]
    .into_iter()
    .flatten()
    {
        settings.edit_now(|vm| vm.set_firmware(firmware));
        let edit = block_on(settings.libvirt().edit(&vm.id())).unwrap();
        assert_eq!(edit.definition.firmware(), Some(firmware));
        let uefi = firmware != Firmware::Bios;
        assert_eq!(edit.definition.loader().is_some(), uefi);
    }
    for bus in [
        DiskBus::Virtio,
        DiskBus::Scsi,
        DiskBus::Sata,
        DiskBus::Usb,
        DiskBus::Nvme,
    ] {
        settings.edit_now(|vm| {
            vm.add_disk(images.disk(bus.as_str(), DiskDevice::Disk, bus.clone()));
        });
    }
    for bus in [DiskBus::Sata, DiskBus::Scsi, DiskBus::Usb, DiskBus::Virtio] {
        settings.edit_now(|vm| {
            let place = DeviceRef::new("disk", 0);
            // No bus has all of these. The wrong ones have to go.
            let disk = vm.device_mut(&place).unwrap();
            for (path, value) in [
                ("driver@queues", "2"),
                ("driver@queue_size", "128"),
                ("driver@event_idx", "on"),
                ("driver@ioeventfd", "on"),
                ("driver@packed", "on"),
                ("driver@page_per_vq", "on"),
                ("driver@iommu", "on"),
                ("driver@ats", "on"),
                ("target@removable", "on"),
                ("target@rotation_rate", "1"),
                ("target@dpofua", "on"),
                ("geometry@cyls", "100"),
                ("geometry@heads", "16"),
                ("geometry@secs", "63"),
                ("geometry@trans", "lba"),
                ("wwn", "5000c50015ea71ad"),
                ("vendor", "ACME"),
                ("product", "Disk"),
            ] {
                disk.set(path, Some(value));
            }
            vm.set_disk_bus(&place, bus);
        });
    }
    for model in [Some("ich9-ehci1"), None, Some("qemu-xhci")] {
        settings.edit_now(|vm| {
            let is_main = |device: &Element| {
                let controller = Controller(device);
                controller.is_usb() && !controller.is_companion()
            };
            let mut places = vm.device_refs().filter(|(_, device)| is_main(device));
            let place = places.next().unwrap().0;
            drop(places);
            let place = vm.set_usb_model(&place, model);
            if model == Some("qemu-xhci") {
                vm.set_usb_ports(&place, 8);
            }
        });
    }
    // The VM starts with the first one.
    for model in &VideoModel::KNOWN[1..] {
        // Not every build of QEMU has these.
        if !matches!(model, VideoModel::Ramfb | VideoModel::Cirrus) {
            settings.edit_now(|vm| vm.videos_mut().next().unwrap().set_model(model));
        }
    }
    settings.edit_now(|vm| {
        vm.videos_mut()
            .next()
            .unwrap()
            .set_model(&VideoModel::Virtio)
    });
    for source in [
        NicSource::User(UserBackend::Slirp),
        NicSource::User(UserBackend::Passt),
        NicSource::Network("default".into()),
        NicSource::Bridge("virbr0".into()),
    ] {
        settings.edit_now(|vm| {
            vm.add_device(Interface::new(&source, NicModel::Virtio).0);
        });
    }
    settings.edit_now(|vm| {
        for cpu in [CpuModel::HostModel, CpuModel::Custom("Nehalem".into())] {
            vm.set_cpu(&cpu);
        }
        vm.set_shared_memory(true);
        vm.add_device(Filesystem::new(&FilesystemDriver::Virtiofs, "/srv", "a").0);
        vm.add_device(Filesystem::new(&FilesystemDriver::Path, "/srv", "b").0);
        let tpm = TpmBackend::Emulator(Some(TpmVersion::V2));
        vm.add_device(Tpm::new(TpmModel::Crb, &tpm).0);
        let egd = RngBackend::Egd {
            host: "localhost".into(),
            port: "708".into(),
        };
        for rng in [RngBackend::Builtin, egd] {
            vm.add_device(Rng::new(&rng).0);
        }
        vm.add_device(Channel::spice_agent().0);
        let usb = UsbDevice::Address { bus: 1, device: 2 };
        vm.add_device(HostDevice::new_usb(&usb).0);
        let order: Vec<_> = [("interface", 1), ("disk", 2), ("disk", 0)]
            .map(|(tag, index)| DeviceRef::new(tag, index))
            .into();
        vm.set_boot_order(&order);
    });
}

#[test]
#[ignore = "needs QEMU"]
fn options_of_an_old_choice_are_not_in_the_way() {
    let vm = TestVm::define();
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let mut old = DomainDef::parse(&xml).unwrap();
    old.set_shared_memory(true);
    // libvirt adds a processor of its own.
    old.element_mut().remove("cpu");
    let xml = old.xml().replace(
        "<devices>",
        "<cpu mode='maximum'><cache mode='passthrough'/></cpu><devices>\
         <filesystem type='mount' accessmode='mapped' fmode='0644' dmode='0755' \
         multidevs='remap'><driver type='path'/><source dir='/srv'/><target dir='a'/>\
         </filesystem>\
         <interface type='bridge'><source bridge='virbr0'/><model type='virtio'/>\
         <driver queues='2'/><vlan><tag id='4'/></vlan><port isolated='yes'/>\
         <coalesce><rx><frames max='7'/></rx></coalesce><mtu size='1400'/></interface>",
    );
    let connection = vm.0.connect().unwrap();
    connection.define_domain_xml(&xml).unwrap();
    assert_eq!(DomainDef::parse(&xml).unwrap().cpu(), CpuModel::Maximum);
    let define = |change: &dyn Fn(&mut DomainDef)| {
        let mut new = DomainDef::parse(&xml).unwrap();
        change(&mut new);
        connection.define_domain_xml(&new.xml()).unwrap();
    };
    for cpu in [
        CpuModel::HostModel,
        CpuModel::Custom("Nehalem".into()),
        CpuModel::Default,
    ] {
        define(&|vm| vm.set_cpu(&cpu));
    }
    let folder = DeviceRef::new("filesystem", 0);
    for mode in [AccessMode::Passthrough, AccessMode::Squash] {
        define(&|vm| {
            Filesystem(vm.device_mut(&folder).unwrap()).set_access_mode(Some(mode.clone()));
        });
    }
    define(&|vm| {
        Filesystem(vm.device_mut(&folder).unwrap()).set_driver(&FilesystemDriver::Virtiofs);
    });
    let nic = DeviceRef::new("interface", 0);
    for backend in [UserBackend::Slirp, UserBackend::Passt] {
        define(&|vm| {
            let source = NicSource::User(backend.clone());
            Interface(vm.device_mut(&nic).unwrap()).set_source(&source);
        });
        // libvirt checks some of the options only here.
        vm.0.create().unwrap();
        vm.0.destroy().unwrap();
    }
}

#[test]
#[ignore = "needs QEMU"]
fn memory_modules_are_not_added_to_the_new_size() {
    const MIB: u64 = 1 << 20;
    let vm = TestVm::define();
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let xml = xml
        .replace("<memory ", "<maxMemory slots='4' unit='GiB'>4</maxMemory><memory ")
        .replace(
            "<devices>",
            "<cpu><numa><cell id='0' cpus='0' memory='1' unit='GiB'/></numa></cpu><devices>\
             <memory model='dimm'><target><size unit='MiB'>128</size><node>0</node></target></memory>",
        );
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    connect_directly.define_domain_xml(&xml).unwrap();
    let (connection, _model) = connect();
    let settings = Settings {
        vm: &vm,
        connection,
    };
    let read = || block_on(settings.libvirt().edit(&vm.id())).unwrap();
    assert_eq!(read().definition.max_memory(), Some(1152 * MIB));
    for size in [1280, 1536, 512] {
        settings.edit_now(|vm| vm.set_memory(size * MIB, size * MIB));
        let definition = read().definition;
        assert_eq!(definition.memory(), Some(size * MIB));
        assert_eq!(definition.max_memory(), Some(size * MIB));
    }
}

/// libvirt picks the address of the module, and says how large it is now.
#[test]
#[ignore = "needs QEMU"]
fn a_new_memory_module_is_no_change() {
    let vm = TestVm::define();
    let id = vm.id();
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let xml = xml
        .replace(
            "<memory ",
            "<maxMemory slots='4' unit='GiB'>4</maxMemory><memory ",
        )
        .replace(
            "<devices>",
            "<cpu><numa><cell id='0' cpus='0' memory='64' unit='MiB'/></numa></cpu><devices>\
             <memory model='virtio-mem'><target><size unit='MiB'>128</size><node>0</node>\
             <block unit='MiB'>2</block><requested unit='MiB'>64</requested></target></memory>",
        );
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    connect_directly.define_domain_xml(&xml).unwrap();
    let (connection, mut model) = connect();
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let live = vm.0.xml_desc(0).unwrap();
    assert!(live.contains("<address base="), "{live}");
    assert_eq!(pending(&model, &id), [""; 0]);
}

#[test]
#[ignore = "needs QEMU"]
fn numa_cells_follow_the_vcpus() {
    let vm = TestVm::define();
    let mut definition =
        DomainDef::parse(vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap()).unwrap();
    definition.set_vcpus(4, 4);
    let xml = definition.xml().replace(
        "<devices>",
        "<cpu><numa><cell id='0' cpus='0-1' memory='128' unit='MiB'/>\
         <cell id='1' cpus='2-3' memory='128' unit='MiB'/></numa></cpu><devices>",
    );
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    connect_directly.define_domain_xml(&xml).unwrap();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    let cells = || -> Vec<_> {
        let edit = block_on(settings.libvirt().edit(&vm.id())).unwrap();
        let cells = edit.definition.numa_cells();
        cells
            .map(|cell| cell.attribute("cpus").map(str::to_owned))
            .collect()
    };
    let some = |cpus: &str| Some(cpus.to_owned());
    for (count, expected) in [
        (3, [some("0-1"), some("2")]),
        (2, [some("0-1"), None]),
        // libvirt gives the new ones to the first cell.
        (3, [some("0-2"), None]),
        (1, [some("0"), None]),
    ] {
        settings.edit_now(|vm| vm.set_vcpus(count, count));
        assert_eq!(cells(), expected);
    }
    // QEMU takes a cell without vCPUs.
    block_on(connection.power(&vm.id(), PowerAction::Start)).unwrap();
    model.wait_for_state(&vm.id(), VmState::Running);
}

/// The firmware of some distributions, such as Arch, is built without messages.
/// Then this only checks the address.
#[test]
#[ignore = "needs QEMU"]
fn the_bios_writes_its_messages_to_the_port_for_them() {
    let images = Images::new();
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    let path = images.0.join("firmware.log");
    settings.edit_now(|vm| {
        let mut port = CharDevice::new("serial", &CharKind::File);
        port.set_path(path.to_str());
        port.set_serial_model(&SerialModel::Debug);
        vm.add_device(port.0);
    });
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let live = settings.live();
    assert_eq!(live.serials().next().unwrap().iobase(), Some("0x402"));

    let end = Instant::now() + Duration::from_secs(10);
    let mut messages = String::new();
    while messages.is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(200));
        messages = std::fs::read_to_string(&path).unwrap();
    }
    if messages.is_empty() {
        eprintln!("this SeaBIOS is built without messages");
    } else {
        assert!(messages.contains("SeaBIOS"), "{messages}");
    }

    let report = settings.edit(|edit| {
        let port = edit.definition.device_mut(&DeviceRef::new("serial", 0));
        CharDevice(port.unwrap()).set_iobase("0xe9");
    });
    let [(_, outcome)] = &report.changes[..] else {
        panic!("{report:#?}");
    };
    assert!(matches!(outcome, Outcome::NextStart(_)), "{outcome:?}");
}

/// What the hardware editor uses apart from the settings themselves.
#[test]
#[ignore = "needs QEMU"]
fn the_editor_finds_its_way_around() {
    let images = Images::new();
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    let options = block_on(settings.libvirt().host_options(&id)).unwrap();
    let host = options.capabilities.expect("libvirt knows this machine");
    assert!(host.disk_buses().contains(&DiskBus::Virtio));
    assert!(host.video_models().contains(&VideoModel::Virtio));
    assert!(host.has_cpu_mode("host-model") && !host.cpu_models().is_empty());

    settings.edit_now(|vm| {
        vm.set_cpu(&CpuModel::HostModel);
        vm.set_firmware(Firmware::Uefi { secure_boot: false });
        vm.add_disk(images.disk("system", DiskDevice::Disk, DiskBus::Virtio));
    });
    let sizes = block_on(settings.libvirt().disk_sizes(&id)).unwrap();
    assert_eq!(
        (sizes[0].target.as_str(), sizes[0].capacity),
        ("vda", 16 << 20)
    );

    // Changing the processor back undoes the change, although libvirt lists
    // all its features while the VM runs.
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let state = |model: &Model| {
        let state = model.vms[&id].data.get::<DomainState>().unwrap();
        state.clone()
    };
    let started = state(&model);
    assert_eq!(started.running.as_ref().unwrap().cpu(), CpuModel::HostModel);
    settings.edit(|edit| edit.definition.set_cpu(&CpuModel::Maximum));
    model.wait_for("the pending change", |model, _| {
        pending(model, &id) == ["cpu"]
    });
    let now = state(&model);
    let running = now.running.as_ref().unwrap();
    assert_eq!(running.cpu(), CpuModel::HostModel);
    let mut edit = block_on(settings.libvirt().edit(&id)).unwrap();
    assert_eq!(edit.waiting(&now), now.pending);
    undo(running, &mut edit.definition, &now.pending[0], None);
    assert_eq!(edit.waiting(&now), []);
    assert_eq!(edit.definition.cpu(), CpuModel::HostModel);
    block_on(settings.libvirt().apply_changes(&id, edit)).unwrap();
    model.wait_for("nothing pending", |model, _| pending(model, &id).is_empty());

    // New UEFI settings are a new file that libvirt makes.
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    let nvram = || {
        let edit = block_on(settings.libvirt().edit(&id)).unwrap();
        std::path::PathBuf::from(edit.definition.nvram().expect("a file"))
    };
    let old = nvram();
    settings.edit_now(|vm| assert!(vm.reset_nvram()));
    let new = nvram();
    assert_ne!(old, new);
    assert!(old.exists() && !new.exists());
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    assert!(new.exists());
    std::fs::remove_file(old).unwrap();
}

/// The text must not say that the other program is not running.
#[test]
#[ignore = "needs QEMU"]
fn a_socket_without_permission_is_explained() {
    use std::os::unix::fs::PermissionsExt;

    let vm = TestVm::define();
    let folder = std::env::temp_dir().join(format!("vc-socket-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("tpm.sock");
    let _program = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let source = format!(
        "<source type='unix' mode='connect' path='{}'/>",
        path.display()
    );
    let tpm = format!("<tpm model='tpm-crb'><backend type='external'>{source}</backend></tpm>");
    let serial = format!("<serial type='unix'>{source}</serial>");
    let channel =
        format!("<channel type='unix'>{source}<target type='virtio' name='a.example'/></channel>");
    let vhost_user = format!(
        "<interface type='vhostuser'>{}<model type='virtio'/></interface>",
        source.replace("connect", "client")
    );
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    // The network card needs it.
    let shared = "<memoryBacking><source type='memfd'/><access mode='shared'/></memoryBacking><os>";
    let xml = xml.replace("<os>", shared);
    let (connection, _) = connect();
    // libvirt itself gives QEMU access to the sockets of serial ports and
    // channels, but never to the folders above them.
    for (closed, device, page) in [
        (&path, &tpm, "tpm 0"),
        (&path, &vhost_user, "interface 0"),
        (&folder, &tpm, "tpm 0"),
        (&folder, &serial, "serial 0"),
        (&folder, &channel, "channel "),
        (&folder, &vhost_user, "interface 0"),
    ] {
        let xml = xml.replace("</devices>", &format!("{device}</devices>"));
        connect_directly.define_domain_xml(&xml).unwrap();
        let before = std::fs::metadata(closed).unwrap().permissions();
        std::fs::set_permissions(closed, PermissionsExt::from_mode(0o000)).unwrap();
        let error = block_on(connection.power(&vm.id(), PowerAction::Start)).unwrap_err();
        std::fs::set_permissions(closed, before).unwrap();
        assert!(error.summary().contains("may not use it"), "{error:?}");
        let found = error.fix().unwrap().page.as_deref().unwrap();
        assert!(found.starts_with(page), "{found} instead of {page}");
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// libvirt looks at the images before QEMU does, with messages of its own.
#[test]
#[ignore = "needs QEMU"]
fn an_image_without_permission_is_explained() {
    use std::os::unix::fs::PermissionsExt;

    let vm = TestVm::define();
    let folder = std::env::temp_dir().join(format!("vc-denied-{}", std::process::id()));
    let closed = folder.join("closed");
    std::fs::create_dir_all(&closed).unwrap();
    std::fs::set_permissions(&folder, PermissionsExt::from_mode(0o755)).unwrap();
    let base = closed.join("base.qcow2");
    let overlay = folder.join("overlay.qcow2");
    let (base, overlay) = (base.to_str().unwrap(), overlay.to_str().unwrap());
    create_image(&[base, "16M"]);
    create_image(&["-b", base, "-F", "qcow2", overlay]);
    std::fs::set_permissions(&closed, PermissionsExt::from_mode(0o000)).unwrap();
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let (connection, _) = connect();
    let results = [base, overlay].map(|image| {
        let disk = format!(
            "<disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
             <source file='{image}'/><target dev='sdx' bus='sata'/></disk></devices>"
        );
        let xml = xml.replace("</devices>", &disk);
        connect_directly.define_domain_xml(&xml).unwrap();
        block_on(connection.power(&vm.id(), PowerAction::Start)).unwrap_err()
    });
    std::fs::set_permissions(&closed, PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    for error in &results {
        assert!(error.summary().contains(&format!("“{base}”")), "{error:?}");
    }
    let page = results[0].fix().and_then(|fix| fix.page.as_deref());
    assert!(page.unwrap().starts_with("disk "), "{page:?}");
}

/// QEMU's software emulation cannot copy the processor of the host.
#[test]
#[ignore = "needs QEMU"]
fn a_processor_that_needs_kvm_is_explained() {
    let vm = TestVm::define();
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let mut definition = DomainDef::parse(xml.replace("type='kvm'", "type='qemu'")).unwrap();
    definition.set_cpu(&CpuModel::HostPassthrough);
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    connect_directly
        .define_domain_xml(&definition.xml())
        .unwrap();
    let (connection, _) = connect();
    let error = block_on(connection.power(&vm.id(), PowerAction::Start)).unwrap_err();
    let page = error.fix().and_then(|fix| fix.page.as_deref());
    assert_eq!(page, Some("cpu"), "{error:?}");
}

/// Restart the libvirt service while this waits.
/// Runs `qemu-img create` with these arguments.
fn create_image(arguments: &[&str]) {
    let status = std::process::Command::new("qemu-img")
        .args(["create", "-q", "-f", "qcow2"])
        .args(arguments)
        .status()
        .unwrap();
    assert!(status.success());
}

/// None of the images are in a storage pool that libvirt knows.
#[test]
#[ignore = "needs QEMU"]
fn a_vm_is_deleted_with_its_files() {
    let folder = std::env::temp_dir().join(format!("{NAME}-delete"));
    let (images, elsewhere) = (folder.join("images"), folder.join("elsewhere"));
    for folder in [&images, &elsewhere] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let path = |name: &str| images.join(name).to_str().unwrap().to_owned();
    let (own, base) = (path("own.qcow2"), path("base.qcow2"));
    let overlay = elsewhere.join("overlay.qcow2");
    let overlay = overlay.to_str().unwrap();
    create_image(&[&own, "16M"]);
    create_image(&[&base, "16M"]);
    create_image(&["-F", "qcow2", "-b", &base, overlay]);
    // No VM and no pool knows the second one.
    let template = path("template.qcow2");
    create_image(&[&template, "16M"]);
    create_image(&["-F", "qcow2", "-b", &template, &path("loose.qcow2")]);

    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let define = |name: &str, more: &str| {
        let xml = format!(
            "<domain type='qemu'><name>{name}</name><memory unit='MiB'>64</memory>{more}</domain>"
        );
        TestVm(connect_directly.define_domain_xml(&xml).unwrap())
    };
    let disk = |path: &str, target: &str| {
        format!(
            "<disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
             <source file='{path}'/><target dev='{target}' bus='virtio'/></disk>"
        )
    };
    let vm = define(
        &format!("{NAME}-deleted"),
        &format!(
            "<os firmware='efi'><type machine='q35'>hvm</type></os><features><acpi/></features>\
             <devices>{}{}{}<tpm model='tpm-crb'><backend type='emulator' version='2.0'/></tpm>\
             </devices>",
            disk(&own, "vda"),
            disk(&base, "vdb"),
            disk(&template, "vdc")
        ),
    );
    let other = define(
        &format!("{NAME}-other"),
        &format!(
            "<os><type machine='q35'>hvm</type></os><devices>{}</devices>",
            disk(overlay, "vda")
        ),
    );
    let id = vm.id();
    let (connection, mut model) = connect();
    // This creates the files of the firmware and the TPM.
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);

    let plan = block_on(connection.delete_plan(&id)).unwrap();
    let kinds: Vec<_> = plan.files.iter().map(|file| file.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            VmFileKind::Disk("vda".into()),
            VmFileKind::Disk("vdb".into()),
            VmFileKind::Disk("vdc".into()),
            VmFileKind::Nvram,
            VmFileKind::TpmState
        ]
    );
    assert_eq!(plan.files[0].keep, None, "{plan:?}");
    assert!(plan.files[0].size.is_some_and(|size| size > 0));
    let overlay_name = KeepReason::BackingFileOf("overlay.qcow2".into());
    assert_eq!(plan.files[1].keep, Some(overlay_name), "{plan:?}");
    let loose = KeepReason::BackingFileOf("loose.qcow2".into());
    assert_eq!(plan.files[2].keep, Some(loose), "{plan:?}");
    let nvram = plan.files[3].path.clone();
    assert!(std::path::Path::new(&nvram).exists(), "{nvram}");

    let summary = model.vms[&id].clone();
    let mut files = plan.files;
    files.remove(2);
    let kept = files.remove(1);
    conformance::finish(&connection.delete(&summary, files)).unwrap();
    model.wait_for("the removal", |model, _| !model.vms.contains_key(&id));
    assert!(!std::path::Path::new(&own).exists());
    assert!(std::path::Path::new(&kept.path).exists());
    assert!(std::path::Path::new(overlay).exists());
    assert!(!std::path::Path::new(&nvram).exists());
    let pools = connect_directly.list_storage_pools().unwrap();
    assert!(
        !pools.iter().any(|pool| pool.starts_with(NAME)),
        "{pools:?}"
    );

    drop((vm, other));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The disk is a chain then, and going back makes branches.
#[test]
#[ignore = "needs QEMU"]
fn a_vm_is_deleted_with_the_images_of_its_snapshots() {
    let folder = std::env::temp_dir().join(format!("{NAME}-snapshots"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
    let (base, own, data) = (path("base.qcow2"), path("own.qcow2"), path("data.qcow2"));
    create_image(&[&base, "16M"]);
    create_image(&["-F", "qcow2", "-b", &base, &own]);
    create_image(&[&data, "16M"]);
    let disk = |path: &str, target: &str| {
        format!(
            "<disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
             <source file='{path}'/><target dev='{target}' bus='virtio'/></disk>"
        )
    };
    let xml = format!(
        "<domain type='qemu'><name>{NAME}-snapshots</name><memory unit='MiB'>64</memory>\
         <os><type machine='q35'>hvm</type></os><devices>{}{}</devices></domain>",
        disk(&own, "vda"),
        disk(&data, "vdb")
    );
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let vm = TestVm(connect_directly.define_domain_xml(&xml).unwrap());
    let id = vm.id();
    let snapshot = |name: &str, memory: &str, flags| {
        let xml = format!("<domainsnapshot><name>{name}</name>{memory}</domainsnapshot>");
        vm.0.create_snapshot_xml(&xml, flags).unwrap()
    };
    let disk_only = sys::VIR_DOMAIN_SNAPSHOT_CREATE_DISK_ONLY;
    let first = snapshot("first", "", disk_only);
    snapshot("second", "", disk_only);
    // This leaves the images of the second one as a branch.
    first.revert(0).unwrap();
    vm.0.create().unwrap();
    let memory = path("third.mem");
    let element = format!("<memory snapshot='external' file='{memory}'/>");
    snapshot("third", &element, 0);
    vm.0.destroy().unwrap();

    // The user removes a disk to keep it.
    let mut definition =
        DomainDef::parse(vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap()).unwrap();
    let source = |definition: &DomainDef, target: &str| {
        let mut disks = definition.disks();
        let disk = disks.find(|disk| disk.target() == Some(target)).unwrap();
        match disk.source() {
            Some(DiskSource::File(path)) => path,
            other => panic!("{other:?}"),
        }
    };
    let top = source(&definition, "vda");
    let xml = definition.xml();
    let start = xml.find("<disk ").unwrap();
    let second = start + 1 + xml[start + 1..].find("<disk ").unwrap();
    let end = second + xml[second..].find("</disk>").unwrap() + "</disk>".len();
    definition = DomainDef::parse(format!("{}{}", &xml[..second], &xml[end..])).unwrap();
    assert_eq!(source(&definition, "vda"), top);
    connect_directly
        .define_domain_xml(&definition.xml())
        .unwrap();

    let (connection, mut model) = connect();
    let plan = || block_on(connection.delete_plan(&id)).unwrap();
    let on_disk = || -> std::collections::BTreeSet<String> {
        let entries = std::fs::read_dir(&folder).unwrap();
        let paths = entries.map(|entry| entry.unwrap().path());
        paths.map(|path| path.to_str().unwrap().into()).collect()
    };
    let before = plan();
    let listed: std::collections::BTreeSet<_> =
        before.files.iter().map(|file| file.path.clone()).collect();
    assert_eq!(listed, on_disk(), "{before:#?}");
    assert_eq!(listed.len(), before.files.len());
    assert_eq!(before.files[0].kind, VmFileKind::Disk("vda".into()));
    assert_eq!(before.files[0].path, top);
    let keep = |path: &str| {
        let plan = plan();
        let file = plan.files.into_iter().find(|file| file.path == path);
        file.unwrap().keep
    };
    assert_eq!(keep(&base), Some(KeepReason::BaseImage));
    assert_eq!(keep(&own), None);
    assert_eq!(keep(&memory), None);
    for file in &before.files {
        let is_data = file.kind == VmFileKind::Image("vdb".into());
        assert_eq!(
            file.keep.is_some(),
            is_data || file.path == base,
            "{file:?}"
        );
    }

    // Something else is based on the image in the middle.
    let stranger = path("stranger.qcow2");
    create_image(&["-F", "qcow2", "-b", &own, &stranger]);
    let needed = KeepReason::BackingFileOf("stranger.qcow2".into());
    assert_eq!(keep(&own), Some(needed));
    std::fs::remove_file(&stranger).unwrap();

    // Without its overlays, the image must not go.
    let summary = model.vms[&id].clone();
    let alone = before.files.iter().filter(|file| file.path == own);
    let error = conformance::finish(&connection.delete(&summary, alone.cloned().collect()));
    assert_eq!(error.unwrap_err().kind(), ErrorKind::Conflict);
    assert_eq!(listed, on_disk());

    // As the dialog ticks them.
    let (kept, gone): (Vec<_>, Vec<_>) = before.files.into_iter().partition(|it| it.keep.is_some());
    conformance::finish(&connection.delete(&summary, gone)).unwrap();
    model.wait_for("the removal", |model, _| !model.vms.contains_key(&id));
    let kept: std::collections::BTreeSet<_> = kept.into_iter().map(|file| file.path).collect();
    assert_eq!(kept, on_disk());

    std::fs::remove_dir_all(&folder).unwrap();
}

/// libvirt deletes the folder with everything in it.
#[test]
#[ignore = "needs QEMU"]
fn the_folder_of_a_tpm_stays_with_other_files() {
    let folder = std::env::temp_dir().join(format!("{NAME}-tpm"));
    std::fs::create_dir_all(&folder).unwrap();
    let image = folder.join("disk.img");
    std::fs::write(&image, "data").unwrap();
    let path = folder.to_str().unwrap();
    let xml = format!(
        "<domain type='qemu'><name>{NAME}-tpm</name><memory unit='MiB'>64</memory>\
         <os><type machine='q35'>hvm</type></os><devices><tpm model='tpm-crb'>\
         <backend type='emulator' version='2.0'><source type='dir' path='{path}'/></backend>\
         </tpm></devices></domain>"
    );
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    for has_image in [true, false] {
        let vm = TestVm(connect_directly.define_domain_xml(&xml).unwrap());
        let id = vm.id();
        let (connection, mut model) = connect();
        block_on(connection.power(&id, PowerAction::Start)).unwrap();
        model.wait_for_state(&id, VmState::Running);
        block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
        model.wait_for_state(&id, VmState::Off);

        let plan = block_on(connection.delete_plan(&id)).unwrap();
        let name = has_image.then(|| Some("disk.img".to_owned()));
        assert_eq!(plan.files[0].kind, VmFileKind::TpmState);
        assert_eq!(plan.files[0].keep, name.map(KeepReason::OtherContents));
        // As the dialog ticks them.
        let files = plan.files.into_iter().filter(|file| file.keep.is_none());
        let summary = model.vms[&id].clone();
        conformance::finish(&connection.delete(&summary, files.collect())).unwrap();
        model.wait_for("the removal", |model, _| !model.vms.contains_key(&id));
        assert_eq!(folder.exists(), has_image);
        if has_image {
            std::fs::remove_file(&image).unwrap();
        }
    }
}

/// libvirt only knows what was in a pool when it last looked there.
#[test]
#[ignore = "needs QEMU"]
fn a_new_overlay_in_a_pool_protects_its_base() {
    struct TestPool(StoragePool);
    impl Drop for TestPool {
        fn drop(&mut self) {
            let _ = self.0.destroy();
        }
    }
    let folder = std::env::temp_dir().join(format!("{NAME}-stale"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let start_pool = |name: &str| {
        let folder = folder.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let pool = PoolDef::new_directory(&format!("{NAME}-{name}"), folder.to_str().unwrap());
        TestPool(
            connect_directly
                .create_storage_pool_xml(&pool.xml(), 0)
                .unwrap(),
        )
    };
    let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
    let (near, far) = (path("images/near.qcow2"), path("images/far.qcow2"));
    let own = path("images/own.qcow2");
    let images = start_pool("images");
    let elsewhere = start_pool("elsewhere");
    for file in [&near, &far, &own] {
        create_image(&[file, "16M"]);
    }
    images.0.refresh(0).unwrap();
    let overlays = [path("images/overlay.qcow2"), path("elsewhere/other.qcow2")];
    create_image(&["-F", "qcow2", "-b", &near, &overlays[0]]);
    create_image(&["-F", "qcow2", "-b", &far, &overlays[1]]);

    let disks = [(&near, "vda"), (&far, "vdb"), (&own, "vdc")].map(|(path, target)| {
        format!(
            "<disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
             <source file='{path}'/><target dev='{target}' bus='virtio'/></disk>"
        )
    });
    let xml = format!(
        "<domain type='qemu'><name>{NAME}-stale</name><memory unit='MiB'>64</memory>\
         <os><type machine='q35'>hvm</type></os><devices>{}</devices></domain>",
        disks.concat()
    );
    let vm = TestVm(connect_directly.define_domain_xml(&xml).unwrap());
    let (connection, _model) = connect();
    let renamed = || {
        let plan = block_on(connection.rename_plan(&vm.id(), "any")).unwrap();
        plan.into_iter().map(|file| file.from).collect::<Vec<_>>()
    };
    let kept = || {
        let plan = block_on(connection.delete_plan(&vm.id())).unwrap();
        let reasons = plan.files.into_iter().map(|file| file.keep);
        reasons.collect::<Vec<_>>()
    };
    assert_eq!(renamed(), [own.as_str()]);

    // Again, as the renaming has made libvirt look.
    let last = [path("images/last.qcow2"), path("elsewhere/last.qcow2")];
    for (old, new) in overlays.iter().zip(&last) {
        std::fs::rename(old, new).unwrap();
    }
    let last = Some(KeepReason::BackingFileOf("last.qcow2".into()));
    assert_eq!(kept(), [last.clone(), last, None]);

    // Nobody can tell what is on a drive that is not connected, also not when
    // asked again.
    std::fs::rename(folder.join("elsewhere"), folder.join("away")).unwrap();
    for _ in 0..2 {
        let unknown = KeepReason::UncheckedFiles(format!("{NAME}-elsewhere"));
        assert_eq!(kept()[2], Some(unknown));
        assert!(renamed().is_empty());
    }
    assert!(elsewhere.0.is_active().unwrap());

    drop((vm, images, elsewhere));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// libvirt refuses a second pool for the folder of one that is not running.
#[test]
#[ignore = "needs QEMU"]
fn files_in_a_stopped_pool_are_found() {
    struct TestPool(StoragePool);
    impl Drop for TestPool {
        fn drop(&mut self) {
            let _ = self.0.destroy();
            let _ = self.0.undefine();
        }
    }
    let folder = std::env::temp_dir().join(format!("{NAME}-stopped"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    for name in ["pool", "elsewhere", "remote"] {
        std::fs::create_dir_all(folder.join(name)).unwrap();
    }
    let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
    let (own, used) = (path("pool/own.qcow2"), path("pool/used.qcow2"));
    let (other, base) = (path("elsewhere/other.qcow2"), path("elsewhere/base.qcow2"));
    for file in [&own, &used, &other, &base] {
        create_image(&[file, "16M"]);
    }
    // No VM has this one.
    create_image(&["-F", "qcow2", "-b", &base, &path("pool/overlay.qcow2")]);
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let pool_name = format!("{NAME}-stopped");
    let pool = PoolDef::new_directory(&pool_name, &path("pool"));
    let pool = connect_directly.define_storage_pool_xml(&pool.xml(), 0);
    let pool = TestPool(pool.unwrap());

    let define = |name: &str, kind: &str, sources: &[String]| {
        let disks = sources.iter().zip(["vda", "vdb"]).map(|(source, target)| {
            format!(
                "<disk type='{kind}' device='disk'><driver name='qemu' type='qcow2'/>\
                 <source {source}/><target dev='{target}' bus='virtio'/></disk>"
            )
        });
        let xml = format!(
            "<domain type='qemu'><name>{NAME}-{name}</name><memory unit='MiB'>64</memory>\
             <os><type machine='q35'>hvm</type></os><devices>{}</devices></domain>",
            disks.collect::<String>()
        );
        TestVm(connect_directly.define_domain_xml(&xml).unwrap())
    };
    let file = |path: &str| format!("file='{path}'");
    let inside = define("inside", "file", &[file(&own), file(&used)]);
    let outside = define("outside", "file", &[file(&other), file(&base)]);
    // It names the pool, and not the path.
    let volume = format!("pool='{pool_name}' volume='used.qcow2'");
    let by_name = define("by-name", "volume", &[volume]);

    let (connection, mut model) = connect();
    let plan = |vm: &TestVm| block_on(connection.delete_plan(&vm.id())).unwrap().files;
    let kept = |vm: &TestVm| plan(vm).into_iter().map(|file| file.keep);
    let renamed = |vm: &TestVm| {
        let files = block_on(connection.rename_plan(&vm.id(), "any")).unwrap();
        files.into_iter().map(|file| file.from).collect::<Vec<_>>()
    };
    let used_by = |name: &str| Some(KeepReason::UsedBy(format!("{NAME}-{name}")));
    assert_eq!(
        kept(&inside).collect::<Vec<_>>(),
        [None, used_by("by-name")]
    );
    let needed = Some(KeepReason::BackingFileOf("overlay.qcow2".into()));
    assert_eq!(kept(&outside).collect::<Vec<_>>(), [None, needed]);
    assert_eq!(kept(&by_name).collect::<Vec<_>>(), [used_by("inside")]);
    assert_eq!(renamed(&inside), [own.as_str()]);
    assert_eq!(renamed(&outside), [other.as_str()]);
    assert!(renamed(&by_name).is_empty());

    // While this one is not mounted, nobody knows what the file is.
    let remote = format!(
        "<pool type='netfs'><name>{NAME}-remote</name><source><host name='localhost'/>\
         <dir path='/none'/></source><target><path>{}</path></target></pool>",
        path("remote")
    );
    let remote = TestPool(
        connect_directly
            .define_storage_pool_xml(&remote, 0)
            .unwrap(),
    );
    let volume = format!("pool='{NAME}-remote' volume='any.qcow2'");
    let hidden = define("hidden", "volume", &[volume]);
    let unchecked = Some(KeepReason::Unchecked(format!("{NAME}-hidden")));
    assert_eq!(kept(&outside).next(), Some(unchecked));
    assert!(renamed(&outside).is_empty());
    assert_eq!(
        kept(&hidden).collect::<Vec<_>>(),
        [Some(KeepReason::OutOfReach)]
    );
    drop((hidden, remote));

    let id = inside.id();
    model.wait_for("the VM", |model, _| model.vms.contains_key(&id));
    let mut files = plan(&inside);
    files.truncate(1);
    let summary = model.vms[&id].clone();
    conformance::finish(&connection.delete(&summary, files)).unwrap();
    assert!(!std::path::Path::new(&own).exists());
    assert!(std::path::Path::new(&used).exists());
    // Nobody else has the file now.
    assert_eq!(kept(&by_name).collect::<Vec<_>>(), [None]);
    assert!(!pool.0.is_active().unwrap());

    drop((inside, outside, by_name, pool));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// No VM has a disk in the pool, so nothing else leads there.
#[test]
#[ignore = "needs QEMU"]
fn an_overlay_in_a_stopped_pool_protects_its_base() {
    struct TestPool(StoragePool);
    impl Drop for TestPool {
        fn drop(&mut self) {
            let _ = self.0.destroy();
            let _ = self.0.undefine();
        }
    }
    let folder = std::env::temp_dir().join(format!("{NAME}-asleep"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    for name in ["pool", "elsewhere", "mount"] {
        std::fs::create_dir_all(folder.join(name)).unwrap();
    }
    let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
    let (base, own) = (path("elsewhere/base.qcow2"), path("elsewhere/own.qcow2"));
    for file in [&base, &own] {
        create_image(&[file, "16M"]);
    }
    create_image(&["-F", "qcow2", "-b", &base, &path("pool/overlay.qcow2")]);

    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let define_pool = |xml: &str| {
        let pool = connect_directly.define_storage_pool_xml(xml, 0);
        TestPool(pool.unwrap())
    };
    let pool_name = format!("{NAME}-asleep");
    let pool = define_pool(&PoolDef::new_directory(&pool_name, &path("pool")).xml());
    let disks = [(&base, "vda"), (&own, "vdb")].map(|(path, target)| {
        format!(
            "<disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
             <source file='{path}'/><target dev='{target}' bus='virtio'/></disk>"
        )
    });
    let xml = format!(
        "<domain type='qemu'><name>{NAME}-asleep</name><memory unit='MiB'>64</memory>\
         <os><type machine='q35'>hvm</type></os><devices>{}</devices></domain>",
        disks.concat()
    );
    let vm = TestVm(connect_directly.define_domain_xml(&xml).unwrap());
    let (connection, _model) = connect();
    let plans = || {
        let deleted = block_on(connection.delete_plan(&vm.id())).unwrap().files;
        let renamed = block_on(connection.rename_plan(&vm.id(), "any")).unwrap();
        (
            deleted.into_iter().map(|file| file.keep).collect(),
            renamed.into_iter().map(|file| file.from).collect(),
        )
    };
    let needed = Some(KeepReason::BackingFileOf("overlay.qcow2".into()));
    let expected: (Vec<_>, Vec<_>) = (vec![needed.clone(), None], vec![own.clone()]);
    assert_eq!(plans(), expected);
    assert!(!pool.0.is_active().unwrap());

    // Such as on a drive that is not connected.
    let doubt = |name: &str| Some(KeepReason::UncheckedFiles(name.into()));
    std::fs::rename(path("pool"), path("away")).unwrap();
    let unknown = doubt(&pool_name);
    assert_eq!(plans(), (vec![unknown.clone(), unknown], vec![]));
    std::fs::rename(path("away"), path("pool")).unwrap();
    assert_eq!(plans(), expected);

    // The app does not mount anything to look into it.
    let mount_name = format!("{NAME}-mount");
    let mount = define_pool(&format!(
        "<pool type='netfs'><name>{mount_name}</name><source><host name='localhost'/>\
         <dir path='/none'/></source><target><path>{}</path></target></pool>",
        path("mount")
    ));
    assert_eq!(plans(), (vec![needed, doubt(&mount_name)], vec![]));
    assert!(!mount.0.is_active().unwrap());

    drop((vm, pool, mount));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// libvirt says nothing about files that it may not read.
#[test]
#[ignore = "needs QEMU, and must not run as root"]
fn an_overlay_that_libvirt_may_not_read_protects_its_base() {
    use std::os::unix::fs::PermissionsExt;

    let folder = std::env::temp_dir().join(format!("{NAME}-unreadable"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
    let (base, overlay) = (path("base.qcow2"), path("overlay.qcow2"));
    create_image(&[&base, "16M"]);
    create_image(&["-F", "qcow2", "-b", &base, &overlay]);
    let allow = |path: &str, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(&overlay, 0o000);
    // libvirt leaves these out too, but none of them can be an overlay.
    std::os::unix::fs::symlink("nowhere", path("a-link")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(path("a-socket")).unwrap();
    std::fs::write(path("an-empty-file"), "").unwrap();
    allow(&path("an-empty-file"), 0o000);

    let xml = format!(
        "<domain type='qemu'><name>{NAME}-unreadable</name><memory unit='MiB'>64</memory>\
         <os><type machine='q35'>hvm</type></os><devices>\
         <disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
         <source file='{base}'/><target dev='vda' bus='virtio'/></disk></devices></domain>"
    );
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let vm = TestVm(connect_directly.define_domain_xml(&xml).unwrap());
    let (connection, _model) = connect();
    let plans = || {
        let deleted = block_on(connection.delete_plan(&vm.id())).unwrap();
        let renamed = block_on(connection.rename_plan(&vm.id(), "any")).unwrap();
        (deleted.files[0].keep.clone(), renamed.len())
    };
    // Outside of the pools, and then in one.
    let doubt = Some(KeepReason::Unchecked(overlay.clone()));
    assert_eq!(plans(), (doubt.clone(), 0));
    let pool = PoolDef::new_directory(&format!("{NAME}-unreadable"), folder.to_str().unwrap());
    let pool = connect_directly.create_storage_pool_xml(&pool.xml(), 0);
    let in_pool = plans();
    pool.unwrap().destroy().unwrap();
    assert_eq!(in_pool, (doubt, 0));

    allow(&overlay, 0o600);
    let known = Some(KeepReason::BackingFileOf("overlay.qcow2".into()));
    assert_eq!(plans(), (known, 0));
    std::fs::remove_file(&overlay).unwrap();
    assert_eq!(plans(), (None, 1));

    drop(vm);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The images are in different folders, and none of them is in a pool.
#[test]
#[ignore = "needs QEMU"]
fn a_chain_of_images_protects_its_base() {
    let folder = std::env::temp_dir().join(format!("{NAME}-chain"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    let image = |name: &str, backing: Option<&str>| {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let path = path.to_str().unwrap().to_owned();
        match backing {
            Some(backing) => create_image(&["-F", "qcow2", "-b", backing, &path]),
            None => create_image(&[&path, "16M"]),
        }
        path
    };
    let base = image("a/base.qcow2", None);
    let middle = image("b/middle.qcow2", Some(&base));
    let top = image("c/top.qcow2", Some(&middle));
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let define = |name: &str, path: &str| {
        let xml = format!(
            "<domain type='qemu'><name>{NAME}-{name}</name><memory unit='MiB'>64</memory>\
             <os><type machine='q35'>hvm</type></os><devices><disk type='file' device='disk'>\
             <driver name='qemu' type='qcow2'/><source file='{path}'/>\
             <target dev='vda' bus='virtio'/></disk></devices></domain>"
        );
        TestVm(connect_directly.define_domain_xml(&xml).unwrap())
    };
    let vm = define("chain", &base);
    let (connection, _model) = connect();
    let kept = || {
        let plan = block_on(connection.delete_plan(&vm.id())).unwrap();
        plan.files[0].keep.clone()
    };
    let can_rename = || {
        let plan = block_on(connection.rename_plan(&vm.id(), "any")).unwrap();
        !plan.is_empty()
    };
    assert_eq!(kept(), None);
    assert!(can_rename());

    let other = define("chain-top", &top);
    let needed = Some(KeepReason::BackingFileOf("middle.qcow2".into()));
    assert_eq!(kept(), needed);
    assert!(!can_rename());

    // Without the middle, nobody can tell what it needs.
    let away = folder.join("away.qcow2");
    std::fs::rename(&middle, &away).unwrap();
    let unknown = folder.join("b").to_str().unwrap().to_owned();
    assert_eq!(kept(), Some(KeepReason::UncheckedFiles(unknown)));
    assert!(!can_rename());
    std::fs::rename(&away, &middle).unwrap();
    drop(other);

    // No VM has this one, but it is next to the base.
    let near = image("a/near.qcow2", Some(&middle));
    assert_eq!(kept(), needed);
    std::fs::remove_file(near).unwrap();

    // A disk on the network is no doubt, and a loop has an end.
    let remote = image("d/remote.qcow2", None);
    let rebase = |path: &str, format: &str, backing: &str| {
        let mut command = std::process::Command::new("qemu-img");
        command.args(["rebase", "-u", "-f", "qcow2", "-F", format, "-b"]);
        assert!(command.args([backing, path]).status().unwrap().success());
    };
    rebase(&remote, "raw", "nbd://localhost/disk");
    let other = define("chain-top", &remote);
    assert_eq!(kept(), None);
    rebase(&remote, "qcow2", &middle);
    rebase(&middle, "qcow2", &remote);
    assert_eq!(kept(), None);

    drop((vm, other));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// On another computer, the app can't resolve links. This one plays the other
/// computer, through a connection that names a host.
#[test]
#[ignore = "needs QEMU and virt-ssh-helper"]
fn a_link_on_another_computer_protects_a_file() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let folder = std::env::temp_dir().join(format!("{NAME}-links"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
    for name in ["images", "far"] {
        std::fs::create_dir_all(folder.join(name)).unwrap();
    }
    symlink("images", folder.join("link")).unwrap();
    let own = ["a", "b", "c", "d"].map(|name| path(&format!("images/{name}.qcow2")));
    for file in own.iter().chain([&path("far/d.qcow2")]) {
        create_image(&[file, "16M"]);
    }
    symlink("../images/c.qcow2", path("far/other.qcow2")).unwrap();
    let base = path("link/b.qcow2");
    create_image(&["-F", "qcow2", "-b", &base, &path("images/overlay.qcow2")]);

    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let define = |name: &str, files: &[String]| {
        let disks = files.iter().zip(["vda", "vdb", "vdc", "vdd"]);
        let disks: String = disks
            .map(|(path, target)| {
                format!(
                    "<disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
                     <source file='{path}'/><target dev='{target}' bus='virtio'/></disk>"
                )
            })
            .collect();
        let xml = format!(
            "<domain type='qemu'><name>{NAME}-{name}</name><memory unit='MiB'>64</memory>\
             <os><type machine='q35'>hvm</type></os><devices>{disks}</devices></domain>"
        );
        TestVm(connect_directly.define_domain_xml(&xml).unwrap())
    };
    let one = define("one", &own);
    let others = ["link/a.qcow2", "far/other.qcow2", "far/d.qcow2"].map(path);
    let two = define("two", &others);

    let script = folder.join("helper");
    // libvirt runs it without this variable, and it would find another service.
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    let text = format!(
        "#!/bin/sh\nXDG_RUNTIME_DIR='{runtime}' exec virt-ssh-helper '{}'\n",
        uri().as_str()
    );
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let remote = format!(
        "qemu+ext://example.org/session?command={}",
        script.display()
    );
    let kept = |uri: &Uri| {
        let connection = block_on(LibvirtProvider.connect(uri, AuthBroker::unattended())).unwrap();
        let plan = block_on(connection.delete_plan(&one.id())).unwrap();
        let reasons = plan.files.into_iter().map(|file| file.keep);
        reasons.collect::<Vec<_>>()
    };
    let remote = Uri::parse(&remote).unwrap();
    let used = Some(KeepReason::UsedBy(format!("{NAME}-two")));
    let base = Some(KeepReason::BackingFileOf("overlay.qcow2".into()));
    let known = [used.clone(), base, used, None];
    assert_eq!(kept(&uri()), known);
    let doubt = Some(KeepReason::Unchecked(format!("{NAME}-two")));
    let overlay = Some(KeepReason::UncheckedFiles(path("images")));
    // The last one only has the same name and size.
    let doubts = [doubt.clone(), overlay, doubt.clone(), None];
    assert_eq!(kept(&remote), doubts);

    // Now it could have changed between two looks at the same file.
    two.0.create().unwrap();
    assert_eq!(kept(&remote)[3], doubt);
    assert_eq!(kept(&uri()), known);

    drop((one, two));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A copy that was made with `virsh dumpxml` and `virsh define`.
#[test]
#[ignore = "needs QEMU"]
fn firmware_settings_stay_for_the_other_vm() {
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let define = |xml: &str| TestVm(connect_directly.define_domain_xml(xml).unwrap());
    let name = format!("{NAME}-uefi");
    let vm = define(&format!(
        "<domain type='qemu'><name>{name}</name><memory unit='MiB'>64</memory>\
         <os firmware='efi'><type machine='q35'>hvm</type></os><features><acpi/></features></domain>"
    ));
    let id = vm.id();
    let (connection, mut model) = connect();
    // This creates the file.
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    let nvram_of = |vm: &TestVm| {
        let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
        DomainDef::parse(xml).unwrap().nvram().unwrap().to_owned()
    };
    let nvram = nvram_of(&vm);
    let exists = || std::path::Path::new(&nvram).exists();
    assert!(exists(), "{nvram}");
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let copy = xml
        .replace(
            &format!("<name>{name}</name>"),
            &format!("<name>{NAME}-copy</name>"),
        )
        .replace(&format!("<uuid>{id}</uuid>"), "");
    let copy = define(&copy);
    assert_eq!(nvram_of(&copy), nvram);

    let new = format!("{NAME}-new");
    block_on(connection.rename(&id, &new, Some(NewName::new(&new)))).unwrap();
    model.wait_for("the pending name", |model, _| {
        model.vms[&id].pending_rename.is_some()
    });
    conformance::finish(&connection.finish_rename(&model.vms[&id])).unwrap();
    model.wait_for("the new name", |model, _| model.vms[&id].name == new);
    assert!(exists());
    assert_eq!(nvram_of(&vm), nvram);

    let plan = block_on(connection.delete_plan(&id)).unwrap();
    let used = KeepReason::UsedBy(format!("{NAME}-copy"));
    assert_eq!(plan.files[0].keep, Some(used), "{plan:?}");
    // What the dialog does if nobody ticks the file.
    conformance::finish(&connection.delete(&model.vms[&id].clone(), Vec::new())).unwrap();
    model.wait_for("the removal", |model, _| !model.vms.contains_key(&id));
    assert!(exists());

    // Now nothing else needs it.
    let plan = block_on(connection.delete_plan(&copy.id())).unwrap();
    assert_eq!(plan.files[0].keep, None, "{plan:?}");
    let summary = model.vms[&copy.id()].clone();
    conformance::finish(&connection.delete(&summary, plan.files)).unwrap();
    assert!(!exists());
}

/// libvirt also takes the file as a `<source>`.
#[test]
#[ignore = "needs QEMU"]
fn firmware_settings_in_a_source_go_with_the_vm() {
    let images = Images::new();
    let file = |name: &str| images.0.join(format!("{name}_VARS.fd"));
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let old = format!("{NAME}-source");
    let xml = format!(
        "<domain type='qemu'><name>{old}</name><memory unit='MiB'>64</memory>\
         <os firmware='efi'><type machine='q35'>hvm</type>\
         <nvram type='file'><source file='{}'/></nvram></os><features><acpi/></features></domain>",
        file(&old).display()
    );
    let vm = TestVm(connect_directly.define_domain_xml(&xml).unwrap());
    let id = vm.id();
    let (connection, mut model) = connect();
    // This creates the file.
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    assert!(file(&old).exists());

    let new = format!("{NAME}-new");
    block_on(connection.rename(&id, &new, Some(NewName::new(&new)))).unwrap();
    model.wait_for("the pending name", |model, _| {
        model.vms[&id].pending_rename.is_some()
    });
    conformance::finish(&connection.finish_rename(&model.vms[&id])).unwrap();
    model.wait_for("the new name", |model, _| model.vms[&id].name == new);
    assert!(file(&new).exists() && !file(&old).exists());

    let plan = block_on(connection.delete_plan(&id)).unwrap();
    assert_eq!(plan.files[0].path, file(&new).to_str().unwrap());
    let summary = model.vms[&id].clone();
    conformance::finish(&connection.delete(&summary, plan.files)).unwrap();
    assert!(!file(&new).exists());
}

/// libvirt cannot rename a VM with a saved state.
#[test]
#[ignore = "needs QEMU"]
fn a_name_waits_for_the_saved_state() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let new = format!("{NAME}-new");
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    block_on(connection.rename(&id, &new, Some(NewName::new(&new)))).unwrap();
    model.wait_for("the title", |model, _| model.vms[&id].display_name() == new);
    block_on(connection.power(&id, PowerAction::Save)).unwrap();
    model.wait_for("the saved state", |model, _| {
        let vm = &model.vms[&id];
        vm.state == VmState::Off && vm.has_saved_state
    });

    let error = conformance::finish(&connection.finish_rename(&model.vms[&id])).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled, "{error:?}");
    block_on(connection.power(&id, PowerAction::DiscardSavedState)).unwrap();
    model.wait_for("no saved state", |model, _| !model.vms[&id].has_saved_state);
    assert_eq!(model.vms[&id].pending_rename.as_ref(), Some(&new));
    conformance::finish(&connection.finish_rename(&model.vms[&id])).unwrap();
    model.wait_for("the new name", |model, _| {
        let vm = &model.vms[&id];
        vm.name == new && vm.pending_rename.is_none()
    });
}

#[test]
#[ignore = "needs QEMU"]
fn a_restored_vm_keeps_what_changed_while_it_was_saved() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    block_on(connection.power(&id, PowerAction::Save)).unwrap();
    model.wait_for("the saved state", |model, _| {
        let vm = &model.vms[&id];
        vm.state == VmState::Off && vm.has_saved_state
    });
    let new = format!("{NAME}-new");
    block_on(connection.rename(&id, "Web Shop", Some(NewName::new(&new)))).unwrap();
    let folder = AppMetadata::Folder(Some("Work".into()));
    block_on(connection.set_app_metadata(&id, folder)).unwrap();
    let notes = AppMetadata::Notes(Some("A note".into()));
    block_on(connection.set_app_metadata(&id, notes)).unwrap();

    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let shown = &model.vms[&id];
    assert_eq!(shown.display_name(), "Web Shop");
    assert_eq!(shown.folder.as_deref(), Some("Work"));
    assert_eq!(shown.notes.as_deref(), Some("A note"));
    assert_eq!(shown.pending_rename.as_ref(), Some(&new));
    assert!(!shown.pending_changes);
    let live = shown.data.get::<DomainState>().unwrap().live.as_ref();
    assert_eq!(live.unwrap().title(), None);
}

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

/// Two disks with two snapshots in new files. One disk has the name of its VM.
#[test]
#[ignore = "needs QEMU"]
fn files_get_new_names_with_their_vm() {
    let folder = std::env::temp_dir().join(format!("{NAME}-rename"));
    // From a run that failed.
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
    let old = format!("{NAME} files");
    let own = path(&format!("{}.qcow2", old.replace(' ', "_")));
    let (other, base) = (path("other.qcow2"), path("base.qcow2"));
    create_image(&[&own, "16M"]);
    create_image(&[&base, "16M"]);
    create_image(&["-F", "qcow2", "-b", &base, &other]);
    // Something else needs the base as well.
    create_image(&["-F", "qcow2", "-b", &base, &path("stranger.qcow2")]);
    let disk = |path: &str, target: &str| {
        format!(
            "<disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
             <source file='{path}'/><target dev='{target}' bus='virtio'/></disk>"
        )
    };
    let xml = format!(
        "<domain type='qemu'><name>{old}</name><memory unit='MiB'>64</memory>\
         <os firmware='efi'><type machine='q35'>hvm</type></os><features><acpi/></features>\
         <devices>{}{}</devices></domain>",
        disk(&own, "vda"),
        disk(&other, "vdb")
    );
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let vm = TestVm(connect_directly.define_domain_xml(&xml).unwrap());
    let id = vm.id();
    let (connection, mut model) = connect();
    let run_once = |model: &mut Model| {
        // This also creates the file for the firmware settings.
        block_on(connection.power(&id, PowerAction::Start)).unwrap();
        model.wait_for_state(&id, VmState::Running);
        block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
        model.wait_for_state(&id, VmState::Off);
    };
    run_once(&mut model);
    let definition = || {
        let id = vm.0.uuid_string().unwrap();
        let domain = connect_directly.lookup_domain_by_uuid_string(&id).unwrap();
        DomainDef::parse(domain.xml_desc(0).unwrap()).unwrap()
    };
    let old_nvram = definition().nvram().unwrap().to_owned();
    for name in ["first", "second"] {
        let xml = format!("<domainsnapshot><name>{name}</name></domainsnapshot>");
        let flags = sys::VIR_DOMAIN_SNAPSHOT_CREATE_DISK_ONLY;
        vm.0.create_snapshot_xml(&xml, flags).unwrap();
    }

    let new = format!("{NAME}-new");
    let plan = block_on(connection.rename_plan(&id, &new)).unwrap();
    let names: Vec<_> = plan
        .iter()
        .map(|file| (file.to.rsplit('/').next().unwrap(), file.follows))
        .collect();
    let name = |end: &str| format!("{new}{end}");
    assert_eq!(
        names,
        [
            (name(".second").as_str(), true),
            (name(".first").as_str(), true),
            (name(".qcow2").as_str(), true),
            (name("-2.second").as_str(), false),
            (name("-2.first").as_str(), false),
            (name("-2.qcow2").as_str(), false),
        ],
        "{plan:#?}"
    );

    let exists = |path: &str| std::path::Path::new(path).exists();
    let libvirt: &LibvirtConnection = connection.as_any().downcast_ref().unwrap();
    let mut before = NAME;
    // First those with the name of the VM but one, then all.
    for (now, all) in [(new.as_str(), false), (NAME, true)] {
        let mut open = block_on(libvirt.edit(&id)).unwrap();
        let plan = block_on(connection.rename_plan(&id, now)).unwrap();
        let mut names = NewName::new(now);
        if all {
            names.files = plan.iter().map(|file| file.from.clone()).collect();
        } else {
            names.keep = vec![own.clone()];
        }
        let applies = |file: &_| names.applies_to(file);
        block_on(connection.rename(&id, "Any / title", Some(names.clone()))).unwrap();
        model.wait_for("the pending name", |model, _| {
            model.vms[&id].pending_rename.as_deref() == Some(now)
        });
        // Changes that were open all the time can still be applied.
        for mut disk in open.definition.disks_mut() {
            disk.set_serial(Some(now));
        }
        conformance::finish(&connection.finish_rename(&model.vms[&id])).unwrap();
        model.wait_for("the new name", |model, _| {
            let vm = &model.vms[&id];
            vm.name == now && vm.pending_rename.is_none()
        });
        block_on(libvirt.apply_changes(&id, open)).unwrap();
        assert!(definition().disks().all(|disk| disk.serial() == Some(now)));
        for file in &plan {
            let moved = applies(file);
            assert_eq!(moved, all || (file.follows && file.from != own));
            assert_eq!((exists(&file.from), exists(&file.to)), (!moved, moved));
        }
        for disk in definition().disks() {
            let Some(DiskSource::File(path)) = disk.source() else {
                panic!("not a file");
            };
            assert!(exists(&path), "{path}");
        }
        let nvram = definition().nvram().unwrap().to_owned();
        assert!(nvram.contains(now) && exists(&nvram), "{nvram}");
        assert!(exists(&base));
        run_once(&mut model);
        before = now;
    }
    assert_eq!(before, NAME);

    // Only a file, while the VM keeps its internal name.
    let plan = block_on(connection.rename_plan(&id, "alone")).unwrap();
    let file = plan.last().unwrap().clone();
    let names = NewName {
        name: NAME.into(),
        file_name: "alone".into(),
        files: vec![file.from.clone()],
        keep: plan.iter().map(|file| file.from.clone()).collect(),
    };
    block_on(connection.rename(&id, "Any / title", Some(names))).unwrap();
    model.wait_for("the pending files", |model, _| {
        model.vms[&id].pending_rename.is_some()
    });
    conformance::finish(&connection.finish_rename(&model.vms[&id])).unwrap();
    model.wait_for("the new files", |model, _| {
        model.vms[&id].pending_rename.is_none()
    });
    for other in &plan {
        let moved = other.from == file.from;
        assert_eq!((exists(&other.from), exists(&other.to)), (!moved, moved));
    }
    assert!(exists(definition().nvram().unwrap()));
    run_once(&mut model);
    assert!(!exists(&old_nvram), "{old_nvram}");
    assert_eq!(definition().title(), Some("Any / title"));

    // The snapshots know the new files too.
    let domain = connect_directly.lookup_domain_by_name(NAME).unwrap();
    for name in ["second", "first"] {
        let snapshot = Domain::lookup_snapshot_by_name(&domain, name, 0).unwrap();
        snapshot.revert(0).unwrap();
        run_once(&mut model);
        // libvirt names the new file of the disk after the current second, and
        // does not go back to a snapshot if that file is there already.
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    drop(vm);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Networks need the rights of the system connection:
/// `VC_TEST_URI=qemu:///system`.
struct TestNetwork;

impl Drop for TestNetwork {
    fn drop(&mut self) {
        let connect = Connect::open(Some(uri().as_str())).unwrap();
        if let Ok(network) = connect.lookup_network_by_name(NAME) {
            let _ = network.destroy();
            let _ = network.undefine();
        }
    }
}

#[test]
#[ignore = "needs the system connection"]
fn a_running_network_takes_over_what_it_can() {
    if !uri().as_str().contains("/system") {
        eprintln!("skipped: only the system connection can make networks");
        return;
    }
    let (connection, _model) = connect();
    let libvirt: &LibvirtConnection = connection.as_any().downcast_ref().unwrap();
    let subnet = block_on(libvirt.free_subnet()).unwrap().unwrap();
    let _network = TestNetwork;
    let definition = new_network(NAME, Some(&ForwardMode::Nat), subnet);
    let uuid = block_on(libvirt.create_network(definition, true, false)).unwrap();
    let read = || -> NetworkState {
        let networks = block_on(libvirt.networks()).unwrap();
        networks.into_iter().find(|it| it.uuid == uuid).unwrap()
    };
    let network = read();
    assert!(network.active && !network.needs_restart, "{network:?}");
    let bridge = network.definition.bridge().unwrap().to_owned();
    assert!(bridge.starts_with("virbr"), "{bridge}");
    assert_eq!(block_on(libvirt.leases(&uuid)).unwrap(), []);

    // DHCP changes at once.
    let mut new = network.definition.clone();
    let at = |last: u32| {
        let (first, _) = subnet.guest_range().unwrap();
        let std::net::IpAddr::V4(first) = first else {
            panic!("not IPv4");
        };
        std::net::Ipv4Addr::from(u32::from(first) - 2 + last).to_string()
    };
    for mut address in new.addresses_mut() {
        address.set_dhcp_ranges(&[(&at(50), &at(99))]);
        address.set_dhcp_hosts(vec![DhcpHost::new("52:54:00:12:34:56", &at(20))]);
    }
    block_on(libvirt.change_network(&uuid, network.definition, new)).unwrap();
    let network = read();
    assert!(!network.needs_restart, "{}", network.definition.xml());

    // Its mode only changes with a restart.
    let mut new = network.definition.clone();
    new.set_forward_mode(None);
    block_on(libvirt.change_network(&uuid, network.definition, new)).unwrap();
    let network = read();
    assert!(network.needs_restart);
    let live = network.live.unwrap();
    assert_eq!(live.forward_mode(), Some(ForwardMode::Nat));
    assert_eq!(network.definition.forward_mode(), None);
    block_on(libvirt.restart_network(&uuid)).unwrap();
    let network = read();
    assert!(!network.needs_restart);
    assert_eq!(network.live.unwrap().forward_mode(), None);

    // Another network can't have the same subnet at the same time.
    let same = new_network("virtual-commando-test-2", None, subnet);
    let error = block_on(libvirt.create_network(same, true, false)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict, "{error:?}");
    let networks = block_on(libvirt.networks()).unwrap();
    assert!(
        networks
            .iter()
            .all(|it| it.name != "virtual-commando-test-2")
    );

    block_on(libvirt.stop_network(&uuid)).unwrap();
    let error = block_on(libvirt.stop_network(&uuid)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
    block_on(libvirt.delete_network(&uuid)).unwrap();
}

#[test]
#[ignore = "needs libvirt"]
fn a_folder_pool_with_real_volumes() {
    let (connection, _model) = connect();
    let libvirt: &LibvirtConnection = connection.as_any().downcast_ref().unwrap();
    let folder = std::env::temp_dir().join(format!("{NAME} pool {}", std::process::id()));
    let path = folder.to_str().unwrap();
    // The app makes the folder.
    let uuid = block_on(libvirt.create_folder_pool(NAME, path, false)).unwrap();
    struct Cleanup<'a>(&'a LibvirtConnection, String, std::path::PathBuf);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = block_on(self.0.delete_pool(&self.1));
            let _ = std::fs::remove_dir_all(&self.2);
        }
    }
    let _cleanup = Cleanup(libvirt, uuid.clone(), folder.clone());
    let pools = block_on(libvirt.storage_pools()).unwrap();
    let pool: &PoolState = pools.iter().find(|pool| pool.uuid == uuid).unwrap();
    assert!(pool.active && !pool.autostart);
    assert!(pool.definition.capacity().unwrap() > 0);

    let volume = |name: &str| {
        let volumes = block_on(libvirt.pool_volumes(&uuid)).unwrap();
        volumes.into_iter().find(|volume| volume.name() == name)
    };
    let qemu_io = |command: &str, name: &str| {
        let output = Command::new("qemu-io")
            .args(["-c", command])
            .arg(folder.join(name))
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    for (name, format) in [("a.qcow2", DiskFormat::Qcow2), ("b.img", DiskFormat::Raw)] {
        let new = VolumeDef::new(name, 4 << 20, &format);
        block_on(libvirt.create_volume(&uuid, new.clone())).unwrap();
        let error = block_on(libvirt.create_volume(&uuid, new)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Conflict, "{error:?}");
        assert_eq!(volume(name).unwrap().role, VolumeRole::Disk);
        assert_eq!(
            volume(name).unwrap().definition.format(),
            Some(format.clone())
        );

        block_on(libvirt.resize_volume(&uuid, name, 8 << 20)).unwrap();
        assert_eq!(volume(name).unwrap().definition.capacity(), Some(8 << 20));
        let error = block_on(libvirt.resize_volume(&uuid, name, 1 << 20)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);

        qemu_io("write -P 0xab 0 65536", name);
        let copy = format!("copy of {name}");
        conformance::finish(&libvirt.clone_volume(&uuid, name, &copy)).unwrap();
        let has_pattern =
            |name: &str| !qemu_io("read -P 0xab 0 65536", name).contains("verification failed");
        assert!(has_pattern(name) && has_pattern(&copy));
        conformance::finish(&libvirt.wipe_volume(&uuid, name, None)).unwrap();
        assert!(!has_pattern(name) && has_pattern(&copy));
        // It is still an empty disk of the same kind.
        let wiped = volume(name).unwrap().definition;
        assert_eq!(wiped.format(), Some(format));
        assert_eq!(wiped.capacity(), Some(8 << 20));
        conformance::finish(&libvirt.delete_volume(&uuid, name, None)).unwrap();
        assert!(volume(name).is_none() && !folder.join(name).exists());
    }

    // Files of other programs show up too.
    std::fs::write(folder.join("notes.txt"), "text").unwrap();
    assert_eq!(volume("notes.txt").unwrap().role, VolumeRole::Unknown);

    // libvirt would stop the pool if the app asked it to look again.
    let away = folder.with_extension("away");
    std::fs::rename(&folder, &away).unwrap();
    assert!(block_on(libvirt.pool_volumes(&uuid)).is_err());
    let pools = block_on(libvirt.storage_pools()).unwrap();
    assert!(pools.iter().any(|pool| pool.uuid == uuid && pool.active));
    std::fs::rename(&away, &folder).unwrap();
    assert_eq!(block_on(libvirt.pool_volumes(&uuid)).unwrap().len(), 3);

    // The folder and what is in it stay without the pool.
    block_on(libvirt.delete_pool(&uuid)).unwrap();
    assert!(folder.join("notes.txt").exists());
}

/// libvirt keeps a file that has the usual name, whatever is in it.
#[test]
#[ignore = "needs QEMU"]
fn new_firmware_never_gets_old_settings() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    let nvram = || {
        let edit = block_on(settings.libvirt().edit(&id)).unwrap();
        std::path::PathBuf::from(edit.definition.nvram().expect("a file"))
    };
    let mut files = Vec::new();
    let mut run = || {
        block_on(connection.power(&id, PowerAction::Start)).unwrap();
        model.wait_for_state(&id, VmState::Running);
        block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
        model.wait_for_state(&id, VmState::Off);
        let file = nvram();
        assert!(!files.contains(&file), "{files:?} {file:?}");
        let content = std::fs::read(&file).unwrap();
        assert!(!content.starts_with(b"old"), "{file:?}");
        // The next one must not find this.
        std::fs::write(&file, b"old").unwrap();
        files.push(file);
    };
    let plain = Firmware::Uefi { secure_boot: false };
    let set = |firmware| settings.edit_now(|vm| vm.set_firmware(firmware));
    set(plain);
    run();
    for firmware in [plain, Firmware::UefiWithoutKeys] {
        set(Firmware::Bios);
        set(firmware);
        run();
    }
    settings.edit_now(|vm| assert!(vm.reset_nvram()));
    run();
    for file in files {
        let _ = std::fs::remove_file(file);
    }
}

#[test]
#[ignore = "needs QEMU"]
fn only_the_image_in_use_grows() {
    let images = Images::new();
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit_now(|vm| {
        vm.add_disk(images.disk("old", DiskDevice::Disk, DiskBus::Virtio));
    });
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let old = settings.live().disks().next().unwrap().source();
    let new = images.file("new");
    settings.edit(|edit| {
        let mut disks = edit.definition.disks_mut();
        disks.next().unwrap().set_source(Some(&new));
    });

    let sizes = block_on(settings.libvirt().disk_sizes(&id)).unwrap();
    assert_eq!(sizes[0].source, old);
    let report = settings.edit(|edit| edit.grow_disk("vda", 32 << 20));
    let Outcome::Failed(error) = &report.disks[0].1 else {
        panic!("{report:#?}");
    };
    assert_eq!(error.kind(), ErrorKind::InvalidState);
    assert_eq!(vm.0.block_info("vda", 0).unwrap().capacity, 16 << 20);
}

/// One folder on the same file system, and one on another.
#[test]
#[ignore = "needs QEMU"]
fn a_moved_volume_takes_its_vms_along() {
    use std::os::unix::fs::MetadataExt;
    let (connection, mut own_model) = connect();
    let libvirt: &LibvirtConnection = connection.as_any().downcast_ref().unwrap();
    struct Pool<'a>(&'a LibvirtConnection, String, std::path::PathBuf);
    impl Drop for Pool<'_> {
        fn drop(&mut self) {
            let _ = block_on(self.0.delete_pool(&self.1));
            let _ = std::fs::remove_dir_all(&self.2);
        }
    }
    let new_pool = |name: &str, parent: &Path| {
        let name = format!("{NAME}-{name}");
        let folder = parent.join(format!("{name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = folder.to_str().unwrap();
        let uuid = block_on(libvirt.create_folder_pool(&name, path, false)).unwrap();
        Pool(libvirt, uuid, folder)
    };
    let one = new_pool("one", &std::env::temp_dir());
    let two = new_pool("two", &std::env::temp_dir());
    let far = new_pool("far", Path::new("/dev/shm"));
    let device = |pool: &Pool| std::fs::metadata(&pool.2).unwrap().dev();
    assert_eq!(device(&one), device(&two));
    assert_ne!(device(&one), device(&far));

    let path = |pool: &Pool, name: &str| pool.2.join(name).to_str().unwrap().to_owned();
    let info = |path: &str| {
        let output = Command::new("qemu-img").args(["info", path]).output();
        String::from_utf8(output.unwrap().stdout).unwrap()
    };
    create_image(&[&path(&one, "base.qcow2"), "4M"]);
    // With a path that is only right in the same folder.
    let disk = path(&one, "disk.qcow2");
    create_image(&["-F", "qcow2", "-b", "base.qcow2", &disk]);
    let snapshot = ["snapshot", "-c", "before", &disk];
    let status = Command::new("qemu-img").args(snapshot).status().unwrap();
    assert!(status.success());
    let overlay = path(&two, "overlay.qcow2");
    create_image(&["-F", "qcow2", "-b", &disk, &overlay]);

    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    let define = |name: &str, kind: &str, source: &str| {
        let xml = format!(
            "<domain type='qemu'><name>{NAME}-{name}</name><memory unit='MiB'>64</memory>\
             <os><type machine='q35'>hvm</type></os><devices><disk type='{kind}' device='disk'>\
             <driver name='qemu' type='qcow2'/><source {source}/>\
             <target dev='vda' bus='virtio'/></disk></devices></domain>"
        );
        TestVm(connect_directly.define_domain_xml(&xml).unwrap())
    };
    let by_path = define("moved-1", "file", &format!("file='{disk}'"));
    let by_name = define(
        "moved-2",
        "volume",
        &format!("pool='{NAME}-one' volume='disk.qcow2'"),
    );
    let by_overlay = define("moved-3", "file", &format!("file='{overlay}'"));
    let (power, mut model) = connect();
    let source = |vm: &TestVm| {
        let edit = block_on(libvirt.edit(&vm.id())).unwrap();
        edit.definition.disks().next().unwrap().source().unwrap()
    };
    let check = |pool: &Pool, name: &str| {
        let new = path(pool, "disk.qcow2");
        assert_eq!(source(&by_path), DiskSource::File(new.clone()));
        let volume = DiskSource::Volume {
            pool: format!("{NAME}-{name}"),
            volume: "disk.qcow2".into(),
        };
        assert_eq!(source(&by_name), volume);
        assert_eq!(source(&by_overlay), DiskSource::File(overlay.clone()));
        let moved = info(&new);
        assert!(moved.contains("before"), "{moved}");
        assert!(moved.contains(&format!("backing file: {}", path(&one, "base.qcow2"))));
        assert!(info(&overlay).contains(&format!("backing file: {new}")));
        // libvirt knows it there at once.
        let volumes = block_on(libvirt.pool_volumes(&pool.1)).unwrap();
        let volume = volumes.iter().find(|it| it.name() == "disk.qcow2");
        assert_eq!(volume.unwrap().vms.len(), 3);
    };

    let start = |vm: &TestVm, model: &mut Model| {
        block_on(power.power(&vm.id(), PowerAction::Start)).unwrap();
        model.wait_for_state(&vm.id(), VmState::Running);
    };
    let stop = |vm: &TestVm, model: &mut Model| {
        block_on(power.power(&vm.id(), PowerAction::ForceOff)).unwrap();
        model.wait_for_state(&vm.id(), VmState::Off);
    };
    let move_disk = |from: &Pool, to: &Pool| {
        conformance::finish(&libvirt.move_volume(&from.1, "disk.qcow2", &to.1))
    };
    // Also through the image that is based on it.
    start(&by_overlay, &mut model);
    let error = block_on(libvirt.check_move(&one.1, "disk.qcow2", &two.1)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
    assert!(move_disk(&one, &two).is_err());
    stop(&by_overlay, &mut model);

    std::fs::write(two.2.join("disk.qcow2"), "another").unwrap();
    let error = move_disk(&one, &two).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict, "{error:?}");
    std::fs::remove_file(two.2.join("disk.qcow2")).unwrap();

    move_disk(&one, &two).unwrap();
    check(&two, "two");
    // The app did that, not another program.
    for vm in [&by_path, &by_name] {
        let new = source(vm);
        own_model.wait_for("the new path", |model, _| {
            let state = model.vms[&vm.id()].data.get::<DomainState>().unwrap();
            let stored = state.inactive.as_ref().unwrap();
            stored.disks().next().unwrap().source() == Some(new.clone()) && state.known.is_some()
        });
        let state = own_model.vms[&vm.id()].data.get::<DomainState>().unwrap();
        assert_eq!(state.known, state.inactive);
    }
    move_disk(&two, &far).unwrap();
    check(&far, "far");
    assert!(!Path::new(&path(&two, "disk.qcow2")).exists());
    for vm in [&by_path, &by_name, &by_overlay] {
        start(vm, &mut model);
        stop(vm, &mut model);
    }
    move_disk(&far, &one).unwrap();
    check(&one, "one");

    // The base of all of them.
    conformance::finish(&libvirt.move_volume(&one.1, "base.qcow2", &two.1)).unwrap();
    let base = format!("backing file: {}", path(&two, "base.qcow2"));
    assert!(info(&disk).contains(&base));
}

#[test]
#[ignore = "needs QEMU"]
fn new_volumes_can_be_based_on_others_or_full() {
    let (connection, _model) = connect();
    let libvirt: &LibvirtConnection = connection.as_any().downcast_ref().unwrap();
    let folder = std::env::temp_dir().join(format!("{NAME} full {}", std::process::id()));
    let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
    let name = format!("{NAME}-full");
    let uuid = block_on(libvirt.create_folder_pool(&name, folder.to_str().unwrap(), false));
    let uuid = uuid.unwrap();
    let size = 16 << 20;
    for (name, format) in [
        ("full.qcow2", DiskFormat::Qcow2),
        ("full.img", DiskFormat::Raw),
    ] {
        let new = VolumeDef::new(name, size, &format);
        conformance::finish(&libvirt.create_full_volume(&uuid, new)).unwrap();
        let found = block_on(libvirt.volume_at(&path(name))).unwrap().unwrap();
        assert_eq!(found.format(), Some(format));
        assert_eq!(found.capacity(), Some(size));
        assert!(found.allocation().unwrap() >= size, "{found:?}");
    }
    let mut new = VolumeDef::new("overlay.qcow2", size, &DiskFormat::Qcow2);
    new.set_backing_path(Some(&path("full.img")));
    new.set_backing_format(Some(DiskFormat::Raw));
    block_on(libvirt.create_volume(&uuid, new)).unwrap();
    let found = block_on(libvirt.volume_at(&path("overlay.qcow2"))).unwrap();
    let found = found.unwrap();
    assert_eq!(found.backing_path(), Some(path("full.img").as_str()));
    assert_eq!(found.backing_format(), Some(DiskFormat::Raw));
    let volumes = block_on(libvirt.pool_volumes(&uuid)).unwrap();
    let bases: Vec<_> = volumes
        .iter()
        .map(|it| (it.name(), it.base.as_deref()))
        .collect();
    let expected = [
        ("full.img", None),
        ("full.qcow2", None),
        ("overlay.qcow2", Some("full.img")),
    ];
    assert_eq!(bases, expected);
    assert!(
        block_on(libvirt.volume_at(&path("none")))
            .unwrap()
            .is_none()
    );
    block_on(libvirt.delete_pool(&uuid)).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A VM with an image in the format that snapshots need.
fn vm_with_qcow2(images: &Images) -> TestVm {
    let vm = TestVm::define();
    let path = images.0.join("disk.qcow2").to_str().unwrap().to_owned();
    create_image(&[&path, "16M"]);
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let disk = format!(
        "<disk type='file' device='disk'><driver name='qemu' type='qcow2'/>\
         <source file='{path}'/><target dev='vda' bus='virtio'/></disk></devices>"
    );
    let connect = Connect::open(Some(uri().as_str())).unwrap();
    let domain = connect.define_domain_xml(&xml.replace("</devices>", &disk));
    domain.unwrap();
    vm
}

/// An internal one.
fn take(connection: &Arc<dyn Connection>, id: &VmId, title: &str) -> Result<String, VcError> {
    take_as(connection, id, title, SnapshotKind::Internal, true)
}

fn take_as(
    connection: &Arc<dyn Connection>,
    id: &VmId,
    title: &str,
    kind: SnapshotKind,
    with_memory: bool,
) -> Result<String, VcError> {
    let new = NewSnapshot {
        title: title.into(),
        description: None,
        kind,
        with_memory,
    };
    block_on(connection.snapshots().unwrap().take(id, new))
}

#[test]
#[ignore = "needs QEMU"]
fn snapshots_have_the_memory_of_a_running_vm() {
    let images = Images::new();
    let vm = vm_with_qcow2(&images);
    let id = vm.id();
    let (connection, mut model) = connect();
    let snapshots = connection.snapshots().unwrap();
    take(&connection, &id, "off").unwrap();
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    take(&connection, &id, "on").unwrap();
    block_on(connection.power(&id, PowerAction::Pause)).unwrap();
    model.wait_for_state(&id, VmState::Paused);
    take(&connection, &id, "paused").unwrap();
    assert_eq!(model.vms[&id].state, VmState::Paused);

    let list = block_on(snapshots.list(&id)).unwrap();
    let found: Vec<_> = list
        .iter()
        .map(|it| (it.name.as_str(), it.state.unwrap(), it.has_memory))
        .collect();
    assert_eq!(
        found,
        [
            ("off", VmState::Off, false),
            ("on", VmState::Running, true),
            ("paused", VmState::Paused, true)
        ]
    );
    assert!(list.iter().all(|snapshot| !snapshot.is_external));
    assert_eq!(list[0].memory_size, None);
    assert!(list[1].memory_size.unwrap() > 1 << 20, "{list:#?}");

    // Twice each, right after each other.
    for name in ["on", "off", "paused", "paused", "off", "off", "on", "on"] {
        block_on(snapshots.revert(&id, name))
            .unwrap_or_else(|error| panic!("{name}: {}", error.full_text()));
        let snapshot = list.iter().find(|snapshot| snapshot.name == name).unwrap();
        model.wait_for_state(&id, snapshot.state.unwrap());
        let now = block_on(snapshots.list(&id)).unwrap();
        let current = now.iter().find(|snapshot| snapshot.is_current).unwrap();
        assert_eq!(current.name, name);
    }
}

/// QEMU only takes plain names while the VM runs.
#[test]
#[ignore = "needs QEMU"]
fn a_running_vm_takes_snapshots_with_any_title() {
    let images = Images::new();
    let vm = vm_with_qcow2(&images);
    let id = vm.id();
    let (connection, mut model) = connect();
    let snapshots = connection.snapshots().unwrap();
    let other = "<domainsnapshot><name>by others</name></domainsnapshot>";
    vm.0.create_snapshot_xml(other, 0).unwrap();
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let titles = [
        "Before the update",
        "安装",
        "Before the update!",
        "4.2 / <b>",
    ];
    for title in titles {
        let name = take(&connection, &id, title)
            .unwrap_or_else(|error| panic!("{title}: {}", error.full_text()));
        let list = block_on(snapshots.list(&id)).unwrap();
        let snapshot = list.iter().find(|it| it.name == name).unwrap();
        assert_eq!(
            (snapshot.title.as_str(), &snapshot.description),
            (title, &None)
        );
        block_on(snapshots.revert(&id, &name)).unwrap();
        model.wait_for_state(&id, VmState::Running);
    }
    for title in titles {
        let list = block_on(snapshots.list(&id)).unwrap();
        let snapshot = list.iter().find(|it| it.title == title).unwrap();
        block_on(snapshots.delete(&id, &snapshot.name, false)).unwrap();
    }
    let error = block_on(snapshots.delete(&id, "by others", false)).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidState,
        "{}",
        error.full_text()
    );
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    block_on(snapshots.delete(&id, "by others", false)).unwrap();
}

/// The image that the VM writes to next.
fn image_of(vm: &TestVm, target: &str) -> String {
    let definition = DomainDef::parse(vm.0.xml_desc(0).unwrap()).unwrap();
    let mut disks = definition.disks();
    let disk = disks.find(|disk| disk.target() == Some(target)).unwrap();
    disk.element().get("source@file").unwrap().to_owned()
}

/// Writes to an image, or checks what is in there, while the VM is off.
fn image_io(command: &str, path: &str) {
    let format = match path.ends_with(".img") {
        true => "raw",
        false => "qcow2",
    };
    let output = Command::new("qemu-io")
        .args(["-f", format, "-c", command, path])
        .output()
        .expect("this test needs qemu-io");
    let text = String::from_utf8_lossy(&output.stdout);
    let is_fine = output.status.success() && !text.contains("failed");
    assert!(is_fine, "{command} {path}: {text} {output:?}");
}

#[test]
#[ignore = "needs QEMU"]
fn external_snapshots_work_with_raw_disks() {
    let images = Images::new();
    let vm = vm_with_qcow2(&images);
    let id = vm.id();
    let (connection, mut model) = connect();
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit(|edit| {
        let disk = images.disk("raw.img", DiskDevice::Disk, DiskBus::Virtio);
        edit.definition.add_disk(disk);
    });
    let snapshots = connection.snapshots().unwrap();
    let choices = block_on(snapshots.choices(&id)).unwrap();
    assert_eq!(choices.preferred(), Some(SnapshotKind::External));
    assert!(choices.no_internal.unwrap().contains("qcow2"));
    let external = |title: &str, with_memory| {
        take_as(&connection, &id, title, SnapshotKind::External, with_memory)
            .unwrap_or_else(|error| panic!("{title}: {}", error.full_text()))
    };
    let targets = ["vda", "vdb"];
    let all_io = |command: &str| {
        for target in targets {
            image_io(command, &image_of(&vm, target));
        }
    };
    // Something else has this name.
    let folder = std::path::Path::new(&images.0);
    std::fs::write(folder.join("disk.off"), "mine").unwrap();
    all_io("write -P 1 0 64k");
    assert_eq!(external("off", true), "off_2");
    all_io("write -P 2 0 64k");
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    external("on", true);
    external("disks", false);
    assert_eq!(model.vms[&id].state, VmState::Running);

    let list = || block_on(snapshots.list(&id)).unwrap();
    let all = list();
    let found: Vec<_> = all
        .iter()
        .map(|it| (it.title.as_str(), it.state.unwrap(), it.has_memory))
        .collect();
    assert_eq!(
        found,
        [
            ("off", VmState::Off, false),
            ("on", VmState::Running, true),
            ("disks", VmState::Off, false)
        ]
    );
    assert!(all.iter().all(|snapshot| snapshot.is_external));
    assert!(all[1].memory_size.unwrap() > 1 << 20, "{all:#?}");

    let revert = |model: &mut Model, name: &str| {
        block_on(snapshots.revert(&id, name))
            .unwrap_or_else(|error| panic!("{name}: {}", error.full_text()));
        let snapshot = all.iter().find(|snapshot| snapshot.name == name).unwrap();
        model.wait_for_state(&id, snapshot.state.unwrap());
    };
    for name in ["on", "off_2", "on", "on", "disks", "off_2"] {
        revert(&mut model, name);
    }
    all_io("read -P 1 0 64k");
    revert(&mut model, "disks");
    all_io("read -P 2 0 64k");

    // Two are based on the first one then, and the VM only uses one of them.
    revert(&mut model, "off_2");
    all_io("write -P 3 0 64k");
    external("branch", true);
    let error = block_on(snapshots.delete(&id, "off_2", false)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
    let error = block_on(snapshots.delete(&id, "on", false)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
    let delete = |name: &str, with_children| {
        block_on(snapshots.delete(&id, name, with_children))
            .unwrap_or_else(|error| panic!("{name}: {}", error.full_text()));
    };
    delete("on", true);
    assert_eq!(list().len(), 2);
    delete("off_2", false);
    let left = list();
    assert_eq!(left.len(), 1);
    assert!(left[0].name == "branch" && left[0].parent.is_none());
    all_io("read -P 3 0 64k");
    external("last", true);
    delete("branch", true);
    assert_eq!(list(), []);
    all_io("read -P 3 0 64k");

    // Nothing stays behind.
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["disk.off", "disk.qcow2", "raw.img"]);
    assert_eq!(std::fs::read(folder.join("disk.off")).unwrap(), b"mine");
}

/// That would damage the disks.
#[test]
#[ignore = "needs QEMU"]
fn a_vm_never_gets_both_kinds_of_snapshots() {
    let images = Images::new();
    let vm = vm_with_qcow2(&images);
    let id = vm.id();
    let (connection, mut model) = connect();
    let snapshots = connection.snapshots().unwrap();
    let take = |title: &str, kind| take_as(&connection, &id, title, kind, false);
    let refused = |result: Result<(), VcError>, text: &str| {
        let error = result.expect_err(text);
        assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
        assert!(error.summary().contains(text), "{error:?}");
    };
    take("inside", SnapshotKind::Internal).unwrap();
    let choices = block_on(snapshots.choices(&id)).unwrap();
    assert_eq!(choices.preferred(), Some(SnapshotKind::Internal));
    let result = take("outside", SnapshotKind::External);
    refused(result.map(drop), "internal ones");
    block_on(snapshots.delete(&id, "inside", false)).unwrap();

    take("outside", SnapshotKind::External).unwrap();
    let result = take("inside", SnapshotKind::Internal);
    refused(result.map(drop), "external ones");
    block_on(snapshots.delete(&id, "outside", false)).unwrap();

    // As another program can do it.
    take("inside", SnapshotKind::Internal).unwrap();
    let xml = "<domainsnapshot><name>outside</name></domainsnapshot>";
    let flags = sys::VIR_DOMAIN_SNAPSHOT_CREATE_DISK_ONLY;
    vm.0.create_snapshot_xml(xml, flags).unwrap();
    refused(block_on(snapshots.revert(&id, "inside")), "both");
    refused(block_on(snapshots.delete(&id, "outside", false)), "both");
    assert_eq!(block_on(snapshots.list(&id)).unwrap().len(), 2);

    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
}

/// A boot sector that fills 400 MiB of memory with numbers, which QEMU cannot
/// leave out when it saves the memory.
const FILLS_MEMORY: [u8; 88] = [
    0xfa, 0x31, 0xc0, 0x8e, 0xd8, 0x66, 0x0f, 0x01, 0x16, 0x54, 0x7c, 0x0f, 0x20, 0xc0, 0x0c, 0x01,
    0x0f, 0x22, 0xc0, 0xea, 0x18, 0x7c, 0x08, 0x00, 0x66, 0xb8, 0x10, 0x00, 0x8e, 0xd8, 0x8e, 0xc0,
    0xbf, 0x00, 0x00, 0x10, 0x00, 0xb9, 0x00, 0x00, 0x40, 0x06, 0x69, 0xc0, 0x6d, 0x4e, 0xc6, 0x41,
    0x05, 0x39, 0x30, 0x00, 0x00, 0xab, 0xe2, 0xf2, 0xf4, 0xeb, 0xfd, 0x90, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00, 0x9a, 0xcf, 0x00, 0xff, 0xff, 0x00, 0x00,
    0x00, 0x92, 0xcf, 0x00, 0x17, 0x00, 0x3c, 0x7c,
];

#[test]
#[ignore = "needs QEMU"]
fn snapshots_tell_how_far_they_are() {
    for kind in [SnapshotKind::External, SnapshotKind::Internal] {
        let images = Images::new();
        let vm = vm_with_qcow2(&images);
        let id = vm.id();
        let mut sector = [0; 512];
        sector[..FILLS_MEMORY.len()].copy_from_slice(&FILLS_MEMORY);
        sector[510..].copy_from_slice(&[0x55, 0xaa]);
        let boot = images.0.join("boot.img");
        std::fs::write(&boot, sector).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&boot);
        file.unwrap().set_len(1 << 20).unwrap();
        let status = Command::new("qemu-img")
            .args(["convert", "-f", "raw", "-O", "qcow2"])
            .arg(&boot)
            .arg(image_of(&vm, "vda"))
            .status();
        assert!(status.unwrap().success());
        vm.0.set_max_memory(512 << 10).unwrap();

        let (connection, mut model) = connect();
        block_on(connection.power(&id, PowerAction::Start)).unwrap();
        model.wait_for_state(&id, VmState::Running);
        // Until the guest is done with that.
        let resident = || {
            let statistics = vm.0.memory_stats(0).unwrap();
            let mut all = statistics.iter();
            let found = all.find(|it| it.tag == sys::VIR_DOMAIN_MEMORY_STAT_RSS);
            found.unwrap().val
        };
        let start = Instant::now();
        while resident() < 420 << 10 {
            assert!(start.elapsed() < TIMEOUT, "{}", resident());
            std::thread::sleep(Duration::from_millis(50));
        }

        let snapshots = connection.snapshots().unwrap();
        let watch = |work: BoxFuture<'static, Result<(), VcError>>, what: &str| {
            let work = std::thread::spawn(move || block_on(work));
            let mut found = Vec::new();
            while !work.is_finished() {
                found.extend(block_on(snapshots.progress(&id)).unwrap());
                std::thread::sleep(Duration::from_millis(20));
            }
            let result = work.join().unwrap();
            result.unwrap_or_else(|error| panic!("{}", error.full_text()));
            eprintln!("{kind:?} {what}: {found:.2?}");
            assert!(found.iter().all(|it| (0.0..1.0).contains(it)), "{found:?}");
            // QEMU can use a little less for a moment.
            let is_steady = found.windows(2).all(|pair| pair[1] > pair[0] - 0.1);
            assert!(is_steady, "{found:?}");
            assert!(found.iter().any(|it| (0.1..0.9).contains(it)), "{found:?}");
            assert_eq!(block_on(snapshots.progress(&id)).unwrap(), None);
        };
        let new = NewSnapshot {
            title: "full".into(),
            description: None,
            kind,
            with_memory: true,
        };
        let taking = snapshots.take(&id, new);
        watch(Box::pin(async { taking.await.map(drop) }), "take");
        watch(snapshots.revert(&id, "full"), "revert");
        model.wait_for_state(&id, VmState::Running);
    }
}

#[test]
#[ignore = "needs QEMU"]
fn a_revert_discards_the_saved_state() {
    let images = Images::new();
    let vm = vm_with_qcow2(&images);
    let id = vm.id();
    let (connection, mut model) = connect();
    let snapshots = connection.snapshots().unwrap();
    take(&connection, &id, "off").unwrap();
    for name in ["off", "on"] {
        block_on(connection.power(&id, PowerAction::Start)).unwrap();
        model.wait_for_state(&id, VmState::Running);
        if name == "on" {
            take(&connection, &id, "on").unwrap();
        }
        block_on(connection.power(&id, PowerAction::Save)).unwrap();
        model.wait_for("the saved state", |model, _| model.vms[&id].has_saved_state);

        let error = take(&connection, &id, "suspended").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidState, "{error:?}");
        block_on(snapshots.revert(&id, name)).unwrap();
        assert!(!vm.0.has_managed_save(0).unwrap(), "{name}");
        model.wait_for("no saved state", |model, _| !model.vms[&id].has_saved_state);
        if name == "on" {
            model.wait_for_state(&id, VmState::Running);
        }
    }
}

#[test]
#[ignore = "needs QEMU"]
fn a_vm_without_snapshots_says_why() {
    let images = Images::new();
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let error = take(&connection, &id, "a").unwrap_err();
    assert!(error.summary().contains("no disk"), "{error:?}");
    let settings = Settings {
        vm: &vm,
        connection: Arc::clone(&connection),
    };
    settings.edit(|edit| {
        let disk = images.disk("raw.img", DiskDevice::Disk, DiskBus::Virtio);
        edit.definition.add_disk(disk);
    });
    for _ in 0..2 {
        let error = take(&connection, &id, "a").unwrap_err();
        assert!(error.summary().contains("qcow2"), "{error:?}");
        if !model.vms[&id].state.is_active() {
            block_on(connection.power(&id, PowerAction::Start)).unwrap();
            model.wait_for_state(&id, VmState::Running);
        }
    }
    assert_eq!(
        block_on(connection.snapshots().unwrap().list(&id)).unwrap(),
        []
    );
}

#[test]
#[ignore = "needs QEMU"]
fn raw_firmware_settings_only_allow_snapshots_while_off() {
    let images = Images::new();
    let vm = vm_with_qcow2(&images);
    let id = vm.id();
    let xml = vm.0.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap();
    let xml = xml.replace("<os>", "<os firmware='efi'>");
    let connect_directly = Connect::open(Some(uri().as_str())).unwrap();
    connect_directly.define_domain_xml(&xml).unwrap();
    let (connection, mut model) = connect();
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    let error = take(&connection, &id, "on").unwrap_err();
    assert!(error.summary().contains("UEFI"), "{}", error.full_text());
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    model.wait_for_state(&id, VmState::Off);
    take(&connection, &id, "off").unwrap();
}

#[test]
#[ignore = "needs QEMU"]
fn the_screen_is_there_without_a_console() {
    let vm = TestVm::define();
    let id = vm.id();
    let (connection, mut model) = connect();
    let picture = || block_on(connection.screenshot(&id)).unwrap();
    assert_eq!(picture(), None);
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
    // QEMU draws it a moment later.
    std::thread::sleep(Duration::from_secs(1));
    assert!(picture().is_some());
    block_on(connection.power(&id, PowerAction::Pause)).unwrap();
    model.wait_for_state(&id, VmState::Paused);
    assert!(picture().is_some());
    block_on(connection.power(&id, PowerAction::ForceOff)).unwrap();
    assert_eq!(picture(), None);
}

#[test]
#[ignore = "needs QEMU"]
fn a_renamed_vm_keeps_its_name_after_a_revert() {
    let images = Images::new();
    let vm = vm_with_qcow2(&images);
    let id = vm.id();
    let (connection, mut model) = connect();
    take(&connection, &id, "before").unwrap();
    let new = format!("{NAME}-new");
    block_on(connection.rename(&id, "Any title", Some(NewName::new(&new)))).unwrap();
    model.wait_for("the pending name", |model, _| {
        model.vms[&id].pending_rename.is_some()
    });
    conformance::finish(&connection.finish_rename(&model.vms[&id])).unwrap();
    model.wait_for("the new name", |model, _| model.vms[&id].name == new);

    block_on(connection.snapshots().unwrap().revert(&id, "before")).unwrap();
    let connect = Connect::open(Some(uri().as_str())).unwrap();
    let domain = connect.lookup_domain_by_uuid_string(id.as_str()).unwrap();
    assert_eq!(domain.name().unwrap(), new);
    let definition = DomainDef::parse(domain.xml_desc(0).unwrap()).unwrap();
    assert_eq!(definition.name(), Some(new.as_str()));
    assert_eq!(definition.title(), Some("Any title"));
    assert_eq!(definition.app_data().pending_rename, None);
    block_on(connection.power(&id, PowerAction::Start)).unwrap();
    model.wait_for_state(&id, VmState::Running);
}
