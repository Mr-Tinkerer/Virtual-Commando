// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What reaches the log. The worker threads only write to the subscriber of
//! the whole process, so this has a process of its own.

use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tracing::Instrument;
use virt::connect::Connect;
use virtual_commando_core::test_support::block_on;
use virtual_commando_core::{AuthBroker, Connection, PowerAction, Provider, Uri, VmId};
use virtual_commando_libvirt::{LibvirtConnection, LibvirtProvider};
use virtual_commando_xml::Element;

const PASSWORD: &str = "hunter2x";

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

fn connect() -> Arc<dyn Connection> {
    let uri = Uri::parse("test:///default").unwrap();
    block_on(LibvirtProvider.connect(&uri, AuthBroker::unattended())).unwrap()
}

#[test]
fn calls_keep_their_step_and_passwords_stay_out() {
    let log = Log::default();
    let writer = log.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    // Two steps at once, on a VM that already runs.
    let host = Connect::open(Some("test:///default")).unwrap();
    let running = host.lookup_domain_by_name("test").unwrap();
    let running = VmId::new(running.uuid_string().unwrap());
    let connection = connect();
    let start = |n: u32| {
        let span = tracing::info_span!("step", n);
        let call = span.in_scope(|| connection.power(&running, PowerAction::Start));
        call.instrument(span)
    };
    let (first, second) = (start(1), start(2));
    block_on(second).unwrap_err();
    block_on(first).unwrap_err();
    for n in [1, 2] {
        let step = format!("step{{n={n}}}");
        let failed = |line: &&str| line.contains(&step) && line.contains("call failed");
        assert_eq!(log.text().lines().filter(failed).count(), 1, "{n}");
    }

    // Each VM is read with a poll. The test driver does not have one of the
    // functions for that, and libvirt says so.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !log.text().contains("call finished name=\"read VM\"") {
        assert!(Instant::now() < deadline, "{}", log.text());
        thread::sleep(Duration::from_millis(10));
    }
    let text = log.text();
    for (message, level) in [
        ("virDomainGetAutostartOnce", " TRACE "),
        ("already running", " DEBUG "),
    ] {
        let said = |line: &&str| line.contains("libvirt says") && line.contains(message);
        let lines: Vec<_> = text.lines().filter(said).collect();
        assert!(!lines.is_empty(), "{text}");
        assert!(lines.iter().all(|line| line.contains(level)), "{lines:?}");
    }

    let domain = host
        .define_domain_xml(&format!(
            "<domain type='test'><name>log-secret</name><memory unit='MiB'>64</memory>\
             <os><type>hvm</type><cmdline>pass={PASSWORD}</cmdline></os>\
             <devices><graphics type='vnc' passwd='{PASSWORD}'/></devices></domain>"
        ))
        .unwrap();
    let id = VmId::new(domain.uuid_string().unwrap());
    let connection = connect();
    let libvirt: &LibvirtConnection = connection.as_any().downcast_ref().unwrap();
    let mut edit = block_on(libvirt.edit(&id)).unwrap();
    let mut graphics = edit.definition.graphics_mut().next().unwrap();
    assert_eq!(graphics.password(), Some(PASSWORD));
    graphics.set_password(Some("n3wpass"));
    let serial = "<serial type='tcp'><source mode='connect' host='store' service='1'/></serial>";
    edit.definition.add_device(Element::parse(serial).unwrap());
    block_on(libvirt.apply_changes(&id, edit)).unwrap();
    domain.undefine().unwrap();
    let text = log.text();
    assert!(text.contains("log-secret"), "{text}");
    // A report needs them to hide them in messages.
    let names = |line: &&str| line.contains("VM names") && line.contains("host:store");
    assert!(text.lines().any(|line| names(&line)), "{text}");
    assert!(!text.contains(PASSWORD) && !text.contains("n3wpass"));
}
