// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The view-models on a fake provider. None of this needs a display.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::glib;
use virtual_commando_core::job::{self, JobSpec, JobStep};
use virtual_commando_core::test_support::{FakeConnection, FakeProvider};
use virtual_commando_core::{Autostart, Capabilities, ProviderRegistry, Uri, VcError, VmState};

use super::*;

struct Fixture {
    context: glib::MainContext,
    host: Arc<FakeConnection>,
    library: Rc<Library>,
    connection: VcConnection,
    tree: Rc<LibraryTree>,
}

/// Runs a test with its own main loop and a connection that is not open yet.
fn with_fake(capabilities: Capabilities, test: impl FnOnce(Fixture)) {
    let context = glib::MainContext::new();
    let own = context.clone();
    context
        .with_thread_default(|| {
            let provider = FakeProvider::new(capabilities);
            let host = Arc::clone(provider.connection());
            let mut registry = ProviderRegistry::new();
            registry.register(Arc::new(provider));
            let library = Rc::new(Library::new(registry));
            let connection = library.add(Uri::parse("fake://host").unwrap());
            let tree = LibraryTree::new(Rc::clone(&library));
            test(Fixture {
                context: own,
                host,
                library,
                connection,
                tree,
            });
        })
        .unwrap();
}

impl Fixture {
    fn settle(&self) {
        while self.context.iteration(false) {}
    }

    fn wait_for(&self, state: ConnectionState) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.connection.state() != state {
            assert!(
                Instant::now() < deadline,
                "still {:?}",
                self.connection.state()
            );
            self.context.iteration(true);
        }
    }

    fn open(&self) {
        self.connection.open();
        self.settle();
        assert_eq!(self.connection.state(), ConnectionState::Connected);
    }

    fn activity(&self) -> Vec<String> {
        items::<VcActivity>(self.library.activity().entries())
            .iter()
            .map(|entry| entry.text().to_owned())
            .collect()
    }

    /// The sidebar as text, one row per line.
    fn rows(&self) -> Vec<String> {
        fn collect(rows: &mut Vec<String>, list: &gio::ListStore, depth: usize) {
            for item in items::<VcTreeItem>(list) {
                let text = match item.node() {
                    Node::Home => "Home".into(),
                    Node::Logs => "Logs".into(),
                    Node::Connection(connection) => connection.label(),
                    Node::Folder(_, name) => format!("[{name}]"),
                    Node::Vm(vm) => vm.display_name(),
                    Node::Networks(_) => "Networks".into(),
                    Node::Storage(_) => "Storage".into(),
                    Node::Empty(_) => "(empty)".into(),
                };
                rows.push(format!("{}{text}", "  ".repeat(depth)));
                if let Some(children) = item.children() {
                    collect(rows, children, depth + 1);
                }
            }
        }
        let mut rows = Vec::new();
        collect(&mut rows, self.tree.root(), 0);
        rows
    }

    fn search(&self, text: &str) -> Vec<String> {
        self.tree.search(Query::parse(text));
        self.rows()
    }
}

#[test]
fn changes_on_the_host_reach_the_sidebar() {
    with_fake(FakeProvider::full_capabilities(), |test| {
        assert_eq!(test.rows(), ["Home", "host"]);
        test.host.add_vm("vm10", VmState::Off);
        let vm2 = test.host.add_vm("vm2", VmState::Running);
        test.open();
        let before = ["Home", "host", "  vm2", "  vm10", "  Networks", "  Storage"];
        assert_eq!(test.rows(), before);

        test.host
            .change_vm(&vm2, |vm| vm.folder = Some("Work".into()));
        test.settle();
        assert_eq!(test.rows()[2..5], ["  [Work]", "    vm2", "  vm10"]);

        test.host.remove_vm(&vm2);
        test.settle();
        assert_eq!(test.rows()[2..4], ["  vm10", "  Networks"]);
    });
}

#[test]
fn folders_in_another_case_stay_apart() {
    with_fake(FakeProvider::full_capabilities(), |test| {
        for (vm, folder) in [("a", "work"), ("b", "Work"), ("c", "work")] {
            let id = test.host.add_vm(vm, VmState::Off);
            test.host
                .change_vm(&id, |vm| vm.folder = Some(folder.into()));
        }
        test.open();
        let folders = ["  [Work]", "    b", "  [work]", "    a", "    c"];
        assert_eq!(test.rows()[2..7], folders);
    });
}

#[test]
fn rows_the_host_cannot_fill_are_hidden() {
    with_fake(Capabilities::default(), |test| {
        test.open();
        assert_eq!(test.rows(), ["Home", "host", "  (empty)"]);
    });
}

#[test]
fn searching_leaves_only_matches_and_their_parents() {
    with_fake(FakeProvider::full_capabilities(), |test| {
        let web = test.host.add_vm("web", VmState::Running);
        test.host.add_vm("mail", VmState::Off);
        test.host
            .change_vm(&web, |vm| vm.folder = Some("Lab".into()));
        test.open();
        let all = test.rows();
        let web_only = ["host", "  [Lab]", "    web"];
        assert_eq!(test.search("we"), web_only);
        assert_eq!(test.search("lab"), web_only);
        assert_eq!(test.search("state:running"), web_only);
        assert_eq!(test.search("network"), ["host", "  Networks"]);
        assert_eq!(test.search("host")[..], all[1..]);
        assert!(test.search("nothing").is_empty());
        assert_eq!(test.search(""), all);
    });
}

#[test]
fn rows_keep_their_objects() {
    with_fake(FakeProvider::full_capabilities(), |test| {
        test.host.add_vm("a", VmState::Off);
        test.open();
        let row = |test: &Fixture| items::<VcTreeItem>(test.tree.root())[1].clone();
        let before = row(&test);
        test.host.add_vm("b", VmState::Off);
        test.settle();
        test.search("b");
        test.search("");
        assert_eq!(before, row(&test));
    });
}

#[test]
fn only_news_is_logged() {
    with_fake(FakeProvider::full_capabilities(), |test| {
        let vm = test.host.add_vm("web", VmState::Off);
        test.open();
        assert!(test.activity().is_empty(), "{:?}", test.activity());

        test.host.change_vm(&vm, |vm| vm.state = VmState::Running);
        test.host
            .change_vm(&vm, |vm| vm.autostart = Autostart::Always);
        test.host.change_vm(&vm, |vm| vm.state = VmState::Paused);
        test.host.change_vm(&vm, |vm| vm.state = VmState::Running);
        test.host.change_vm(&vm, |vm| {
            vm.state = VmState::Off;
            vm.has_saved_state = true;
        });
        test.host.remove_vm(&vm);
        test.settle();
        assert_eq!(
            test.activity(),
            [
                "web removed",
                "web suspended to disk",
                "web resumed",
                "web paused",
                "web started",
            ]
        );
    });
}

#[test]
fn a_lost_connection_comes_back_by_itself() {
    with_fake(FakeProvider::full_capabilities(), |test| {
        let id = test.host.add_vm("web", VmState::Running);
        test.open();
        let vm = test.connection.vm(&id).unwrap();

        test.host.lose_connection();
        test.host.change_vm(&id, |vm| vm.state = VmState::Off);
        test.settle();
        assert_eq!(test.connection.state(), ConnectionState::Lost);
        assert!(test.connection.error().is_some());
        // The last known state stays.
        assert_eq!(vm.status(), Status::Running);

        test.wait_for(ConnectionState::Connected);
        assert_eq!(vm.status(), Status::Off);
        assert_eq!(test.connection.vm(&id), Some(vm));
        assert_eq!(test.activity(), ["Lost the connection to host"]);
    });
}

#[test]
fn an_unknown_address_fails_without_trying_again() {
    with_fake(Capabilities::default(), |test| {
        let other = test.library.add(Uri::parse("nope://host").unwrap());
        other.open();
        test.settle();
        assert_eq!(other.state(), ConnectionState::Failed);
        assert!(other.error().is_some());
        assert_eq!(test.library.iter().count(), 2);
    });
}

#[test]
fn a_job_keeps_its_vm_busy() {
    with_fake(FakeProvider::full_capabilities(), |test| {
        let id = test.host.add_vm("web", VmState::Off);
        test.open();
        let vm = test.connection.vm(&id).unwrap();
        let store = Rc::clone(test.library.jobs());
        let results = Rc::new(std::cell::RefCell::new(Vec::new()));
        store.connect_finished(glib::clone!(
            #[strong]
            results,
            move |job, result| {
                let text = job.done_text().to_owned();
                results.borrow_mut().push((text, result.is_ok()));
            }
        ));
        let start = |done: &str| {
            let (handle, context) = job::channel(JobSpec {
                title: "Copying web".into(),
                done: done.into(),
                can_cancel: true,
            });
            (store.add(handle, Some((&vm, "Copying…".into()))), context)
        };

        let (job, mut context) = start("Copied");
        assert_eq!(vm.status_text(), "Copying…");
        assert_eq!((job.fraction(), job.status()), (None, String::new()));
        context.plan(vec![JobStep::default(); 4]);
        context.step(1);
        test.settle();
        assert_eq!(job.fraction(), Some(0.25));
        assert_eq!(job.status(), "Step 2 of 4");
        let states: Vec<_> = job.steps().into_iter().map(|(_, state)| state).collect();
        assert_eq!(
            states[..3],
            [StepState::Done, StepState::Running, StepState::Waiting]
        );

        let (other, other_context) = start("Never");
        other.cancel();
        assert!(!other.can_cancel());
        assert!(other_context.cancel_token().is_cancelled());
        other_context.finish(Err(VcError::cancelled()));
        test.settle();
        assert_eq!(items::<VcJob>(store.jobs()), [job]);
        // The first job is still working on it.
        assert!(vm.busy().is_some());

        context.finish(Ok(()));
        test.settle();
        assert_eq!(vm.status_text(), "Shut off");
        assert_eq!(store.jobs().n_items(), 0);
        let results = results.borrow().clone();
        assert_eq!(results, [("Never".into(), false), ("Copied".into(), true)]);
    });
}

#[test]
fn the_host_tells_how_busy_it_is() {
    with_fake(FakeProvider::full_capabilities(), |test| {
        test.open();
        test.settle();
        assert_eq!(test.connection.host().network_count, Some(1));
        assert_eq!(test.connection.cpu_load(), None);
    });
}
