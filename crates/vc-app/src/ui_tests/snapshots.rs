// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Snapshots view, and what the user can do there.

use virtual_commando_core::{Snapshot, SnapshotChoices};

use super::screens::screenshot;
use super::vm_actions::{answer, entries};
use super::*;
use crate::library::{Work, test_snapshots};
use crate::snapshots_page::{SnapshotCard, VcSnapshotsPage};
use crate::{settings, vm_actions};

/// Two branches, with the VM on the first one.
const TREE: [&str; 5] = [
    "install",
    "drivers < install",
    "studio < drivers*",
    "update < drivers",
    "broken < update",
];

struct Setup {
    app: App,
    vm: VcVm,
    id: VmId,
    page: VcSnapshotsPage,
}

fn open(state: VmState, snapshots: &[&str]) -> Setup {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", state);
    app.host.set_screenshot(&id, screenshot(20));
    app.host.set_snapshots(&id, test_snapshots(snapshots));
    app.start();
    app.view
        .open_vm_at(&app.connection.vm(&id).expect("the VM"), "snapshots");
    let vm = app.connection.vm(&id).expect("the VM");
    wait_until(|| vm.snapshots().is_some());
    settle();
    let tab = app.view.current_tab().expect("a tab");
    let page = tab.vm_page().expect("the page").imp().snapshots.get();
    Setup { app, vm, id, page }
}

impl Setup {
    /// The name in the side panel.
    fn selected(&self) -> String {
        self.page.imp().name.label().into()
    }

    /// The names of the cards.
    fn cards(&self) -> Vec<String> {
        let cards = self.page.imp().tree.imp().cards.borrow();
        cards.iter().map(|it| it.snapshot().title.clone()).collect()
    }

    fn with_card<T>(&self, name: &str, read: impl FnOnce(&SnapshotCard) -> T) -> T {
        let cards = self.page.imp().tree.imp().cards.borrow();
        let card = cards.iter().find(|it| it.snapshot().name == name);
        read(card.expect("the card"))
    }

    /// As a click or the keyboard would.
    fn select(&self, name: &str) {
        let card = self.with_card(name, |card| card.widget.clone());
        card.grab_focus();
        settle();
        assert_eq!(self.selected(), name);
    }

    fn on_host(&self) -> Vec<Snapshot> {
        self.app.host.snapshots_of(&self.id)
    }

    fn current(&self) -> Option<String> {
        let all = self.on_host();
        let current = all.into_iter().find(|snapshot| snapshot.is_current);
        current.map(|snapshot| snapshot.name)
    }

    fn press_in_toast(&self, label: &str) {
        let toasts = self.app.view.imp().toasts.get();
        wait_until(|| has_text(&toasts, label));
        let button = buttons(toasts.upcast_ref())
            .into_iter()
            .find(|button| button.is_mapped() && has_text(button, label));
        button.expect("the button").emit_clicked();
        settle();
    }

    /// What is in the log of what happened, newest first.
    fn has_activity(&self, text: &str) -> bool {
        let entries = items::<crate::library::VcActivity>(self.app.library.activity().entries());
        entries.iter().any(|entry| entry.text() == text)
    }
}

fn buttons(widget: &gtk::Widget) -> Vec<gtk::Button> {
    let mut found: Vec<_> = widget.downcast_ref().cloned().into_iter().collect();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(buttons(&widget));
        child = widget.next_sibling();
    }
    found
}

#[gtk::test]
fn the_page_shows_the_tree_and_the_selected_snapshot() {
    let it = open(VmState::Off, &TREE);
    let imp = it.page.imp();
    assert_eq!(imp.stack.visible_child_name().unwrap(), "content");
    assert_eq!(imp.views.visible_child_name().unwrap(), "tree");
    assert_eq!(
        it.cards(),
        ["install", "drivers", "studio", "update", "broken"]
    );
    assert_eq!(it.selected(), "studio", "the current one");
    assert_eq!(imp.counts.label(), "5 snapshots · 2 branches");
    assert!(has_text(&it.page, "You are here"));
    it.select("drivers");
    assert!(has_text(&*imp.pills, "2 children"));
    assert!(has_text(&*imp.pills, "Disks Only"));
    assert!(!has_text(&*imp.pills, "Current"));

    // All of it is visible, until the user zooms.
    let zoom = imp.tree.zoom();
    assert!(zoom <= 1.0);
    imp.zoom_in.emit_clicked();
    settle();
    assert!(imp.tree.zoom() > zoom);
    imp.fit.emit_clicked();
    it.app.window.queue_draw();
    wait_until(|| (imp.tree.zoom() - zoom).abs() < 0.001);

    // Another program took one, and removed another.
    let mut all = test_snapshots(&TREE);
    all.remove(4);
    all.extend(test_snapshots(&["new < studio"]));
    it.app.host.set_snapshots(&it.id, all);
    it.vm.read_snapshots();
    wait_until(|| it.cards().len() == 5 && it.cards()[4] == "new");
    assert_eq!(it.selected(), "drivers");

    // The same in the table, which the app remembers.
    imp.view_switch.set_active_name(Some("list"));
    settle();
    assert_eq!(settings::app().string("snapshot-view"), "list");
    for name in ["install", "drivers", "studio", "update", "new"] {
        assert!(has_text(&*imp.list, name), "{name}");
    }
}

#[gtk::test]
fn the_first_snapshot_is_taken_from_the_empty_page() {
    let it = open(VmState::Running, &[]);
    let imp = it.page.imp();
    assert_eq!(imp.stack.visible_child_name().unwrap(), "empty");
    assert!(!it.app.vm_action("revert-to-current").is_enabled());
    it.app.run("vm.take-snapshot");
    let dialog = it.app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    let rows = entry_rows(dialog.upcast_ref());
    let [name, description] = rows.as_slice() else {
        panic!("{rows:?}");
    };
    assert_eq!(name.text(), "Snapshot 1");
    for (text, is_fine) in [(" ", false), (" a/b ", true)] {
        name.set_text(text);
        assert_eq!(dialog.is_response_enabled("take"), is_fine, "{text}");
    }
    description.set_text("For the test");
    answer(&it.app, "take");
    wait_until(|| it.cards() == ["a/b"] && it.vm.busy().is_none());
    assert_eq!(imp.stack.visible_child_name().unwrap(), "content");
    assert_eq!(it.selected(), "a/b");
    assert_eq!(imp.description.label(), "For the test");
    // With what was on the screen.
    assert!(imp.picture.is_visible());
    assert!(imp.picture.paintable().is_some());
    assert!(it.has_activity("Snapshot “a/b” taken on web"));
    assert!(it.app.vm_action("revert-to-current").is_enabled());

    // The next one can't have the same name.
    it.app.run("vm.take-snapshot");
    let dialog = it.app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    let name = entry_rows(dialog.upcast_ref()).remove(0);
    assert_eq!(name.text(), "Snapshot 2");
    name.set_text("a/b");
    assert!(!dialog.is_response_enabled("take"));
    wait_until(|| has_text(&dialog, "There already is a snapshot with this name"));
    answer(&it.app, "cancel");
    assert_eq!(it.on_host().len(), 1);
}

/// The rows for the type and the memory.
fn options(it: &Setup) -> (adw::ComboRow, adw::SwitchRow) {
    fn find<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
        if let Some(found) = widget.downcast_ref() {
            return Some(T::clone(found));
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            if let Some(found) = find(&widget) {
                return Some(found);
            }
            child = widget.next_sibling();
        }
        None
    }
    wait_until(|| it.app.dialog().is_some());
    let dialog = it.app.dialog().expect("the dialog");
    let dialog = dialog.upcast_ref();
    (
        find(dialog).expect("the type"),
        find(dialog).expect("the memory"),
    )
}

#[gtk::test]
fn a_snapshot_is_external_unless_the_user_or_the_disks_want_another() {
    let it = open(VmState::Running, &[]);
    let newest = || it.on_host().pop().expect("a snapshot");
    let has_taken = |count| wait_until(|| it.on_host().len() == count && it.vm.busy().is_none());
    it.app.run("vm.take-snapshot");
    let (kind, memory) = options(&it);
    let count = |kind: &adw::ComboRow| kind.model().map(|model| model.n_items());
    assert_eq!((count(&kind), kind.selected()), (Some(2), 0));
    assert!(memory.is_visible() && memory.is_active());
    memory.set_active(false);
    answer(&it.app, "take");
    has_taken(1);
    assert!(newest().is_external && !newest().has_memory);

    // Internal ones always have the memory.
    it.app.run("vm.take-snapshot");
    let (kind, memory) = options(&it);
    memory.set_active(false);
    kind.set_selected(1);
    assert!(memory.is_active() && !memory.is_sensitive());
    kind.set_selected(0);
    assert!(memory.is_sensitive());
    kind.set_selected(1);
    answer(&it.app, "take");
    has_taken(2);
    assert!(!newest().is_external && newest().has_memory);

    // As with a raw disk.
    it.app.host.set_snapshot_choices(SnapshotChoices {
        no_internal: Some("The disk <a> is raw.".into()),
        ..SnapshotChoices::default()
    });
    it.app.run("vm.take-snapshot");
    let (kind, _) = options(&it);
    assert_eq!(count(&kind), Some(1));
    wait_until(|| {
        it.app
            .dialog()
            .is_some_and(|it| has_text(&it, "The disk <a> is raw."))
    });
    answer(&it.app, "cancel");

    // The question before a revert has no dialog for that.
    it.app.host.set_snapshot_choices(SnapshotChoices {
        no_external: Some("There are internal ones.".into()),
        ..SnapshotChoices::default()
    });
    it.app.run("vm.revert-to-current");
    answer(&it.app, "take");
    has_taken(3);
    wait_until(|| it.app.host.reverts().len() == 1 && it.vm.busy().is_none());
    assert!(!newest().is_external);

    it.app.host.set_snapshot_choices(SnapshotChoices {
        no_external: Some("No files.".into()),
        no_internal: Some("No qcow2.".into()),
    });
    it.app.run("vm.take-snapshot");
    wait_until(|| {
        it.app
            .dialog()
            .is_some_and(|dialog| has_text(&dialog, "No files. No qcow2."))
    });
}

#[gtk::test]
fn the_page_shows_how_far_a_snapshot_is() {
    let it = open(VmState::Running, &[]);
    let imp = it.page.imp();
    assert!(!imp.progress.reveals_child());
    let taking = it
        .vm
        .mark_busy_with(Work::Snapshot, "Taking a snapshot…".into());
    settle();
    assert!(imp.progress.reveals_child(), "also on the empty page");
    wait_until(|| has_text(&*imp.progress, "Taking a snapshot…"));
    assert_eq!(imp.progress_percent.label(), "");
    it.app.host.set_save_progress(Some(0.5));
    wait_until(|| imp.progress_percent.label() == "50 %");
    drop(taking);
    wait_until(|| !imp.progress.reveals_child());

    // That starts from the beginning.
    it.app.host.set_save_progress(None);
    let reverting = it.vm.mark_busy_with(Work::Snapshot, "Reverting…".into());
    settle();
    wait_until(|| has_text(&*imp.progress, "Reverting…"));
    assert_eq!(imp.progress_percent.label(), "");
    drop(reverting);
    let _starting = it.vm.mark_busy("Starting…".into());
    settle();
    assert!(!imp.progress.reveals_child());
}

#[gtk::test]
fn external_snapshots_go_with_those_that_need_them() {
    let it = open(VmState::Off, &[]);
    let mut all = test_snapshots(&TREE);
    for snapshot in &mut all {
        snapshot.is_external = true;
    }
    it.app.host.set_snapshots(&it.id, all);
    it.vm.read_snapshots();
    wait_until(|| it.cards().len() == 5);
    let question = |name: &str| {
        it.select(name);
        it.page.imp().delete.emit_clicked();
        settle();
        it.app.dialog().and_downcast::<adw::AlertDialog>().unwrap()
    };
    // Its only child is where the VM is.
    assert!(question("install").has_response("one"));
    answer(&it.app, "cancel");
    // Two children, and one that the VM does not use.
    for name in ["drivers", "update"] {
        let dialog = question(name);
        assert!(!dialog.has_response("one"), "{name}");
        assert!(dialog.has_response("all"));
        answer(&it.app, "cancel");
    }
}

fn entry_rows(widget: &gtk::Widget) -> Vec<adw::EntryRow> {
    let mut found: Vec<_> = widget.downcast_ref().cloned().into_iter().collect();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(entry_rows(&widget));
        child = widget.next_sibling();
    }
    found
}

#[gtk::test]
fn reverting_offers_to_keep_the_current_state() {
    let it = open(VmState::Off, &TREE);
    it.select("update");
    it.page.imp().revert.emit_clicked();
    settle();
    answer(&it.app, "cancel");
    assert!(it.app.host.reverts().is_empty());

    // Enter does the same.
    it.page.imp().tree.emit_by_name::<()>("activated", &[]);
    settle();
    answer(&it.app, "take");
    wait_until(|| it.app.host.reverts() == ["update"] && it.vm.busy().is_none());
    assert_eq!(it.current().unwrap(), "update");
    let kept = it.on_host().pop().unwrap();
    assert_eq!(kept.title, "Before reverting to update");
    assert_eq!(kept.parent.as_deref(), Some("studio"));
    assert!(it.has_activity("web went back to snapshot “update”"));
    // The state is the news, not how it changed on the way.
    assert!(!it.has_activity("web was started"));

    // Two reverts right after each other, and both branches stay.
    it.select("broken");
    it.page.imp().revert.emit_clicked();
    settle();
    answer(&it.app, "revert");
    wait_until(|| it.app.host.reverts().len() == 2 && it.vm.busy().is_none());
    assert_eq!(it.on_host().len(), 6);

    // The header button goes back to the current one, without a question.
    settings::app()
        .set_boolean("ask-revert-snapshot", false)
        .unwrap();
    it.app.run("vm.revert-to-current");
    wait_until(|| it.app.host.reverts().len() == 3);
    assert_eq!(it.app.host.reverts()[2], "broken");
    assert!(it.app.dialog().is_none());
}

#[gtk::test]
fn a_deleted_snapshot_can_come_back() {
    let it = open(VmState::Off, &TREE);
    it.select("broken");
    it.page.imp().delete.emit_clicked();
    settle();
    assert!(it.app.dialog().is_none(), "no other is based on it");
    assert_eq!(it.cards().len(), 4);
    assert_eq!(it.on_host().len(), 5, "not yet");
    it.press_in_toast("Undo");
    assert_eq!(it.cards().len(), 5);
    let toasts = it.app.view.imp().toasts.get();
    toasts.dismiss_all();
    settle();
    assert_eq!(it.on_host().len(), 5);

    it.select("broken");
    it.page.imp().delete.emit_clicked();
    settle();
    assert_eq!(it.cards().len(), 4);
    toasts.dismiss_all();
    wait_until(|| it.on_host().len() == 4 && it.vm.busy().is_none());
    assert_eq!(it.cards().len(), 4);
}

#[gtk::test]
fn the_children_of_a_deleted_snapshot_can_stay() {
    let it = open(VmState::Off, &TREE);
    let toasts = it.app.view.imp().toasts.get();
    it.select("update");
    assert_eq!(it.page.imp().delete.label().unwrap(), "_Delete…");
    it.page.imp().delete.emit_clicked();
    settle();
    answer(&it.app, "one");
    assert_eq!(it.cards(), ["install", "drivers", "studio", "broken"]);
    // A second one before the first is really gone.
    it.select("drivers");
    it.page.imp().delete.emit_clicked();
    settle();
    answer(&it.app, "all");
    assert_eq!(it.cards(), ["install"]);
    wait_until(|| it.on_host().len() == 4);
    toasts.dismiss_all();
    wait_until(|| it.on_host().len() == 1 && it.vm.busy().is_none());
    assert_eq!(it.cards(), ["install"]);
    assert_eq!(it.selected(), "install");
    assert_eq!(it.current().unwrap(), "install");
}

#[gtk::test]
fn taking_a_snapshot_finishes_the_deletion_first() {
    let it = open(VmState::Off, &["old*"]);
    it.page.imp().delete.emit_clicked();
    settle();
    assert_eq!(it.page.imp().stack.visible_child_name().unwrap(), "empty");
    it.app.run("vm.take-snapshot");
    // With the name of the one that only seems to be gone.
    let dialog = it.app.dialog().expect("the dialog");
    entry_rows(dialog.upcast_ref())[0].set_text("old");
    answer(&it.app, "take");
    wait_until(|| it.cards() == ["old"] && it.vm.busy().is_none());
    let all = it.on_host();
    assert_eq!(all.len(), 1);
    assert_ne!(all[0].created, test_snapshots(&["old"])[0].created);
}

#[gtk::test]
fn a_suspended_vm_only_goes_back() {
    let it = open(VmState::Running, &TREE);
    it.app.host.change_vm(&it.id, |vm| {
        vm.state = VmState::Off;
        vm.has_saved_state = true;
    });
    settle();
    assert!(!it.app.vm_action("take-snapshot").is_enabled());
    assert!(it.page.imp().take.tooltip_text().is_some());
    it.app.run("vm.revert-to-current");
    let dialog = it.app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    assert!(!dialog.has_response("take"));
    answer(&it.app, "revert");
    wait_until(|| it.app.host.reverts() == ["studio"]);
}

#[gtk::test]
fn only_hosts_with_snapshots_show_them() {
    let it = open(VmState::Off, &TREE);
    let has_entry = |vm: &VcVm| {
        let menu = entries(&vm_actions::menu(vm, &it.app.view, false));
        menu.contains(&"Take Snapshot…".to_owned())
    };
    assert!(has_entry(&it.vm));
    let tab = it.app.view.current_tab().unwrap().vm_page().unwrap();
    assert!(tab.imp().snapshot_buttons.is_visible());
    let details = tab.imp().details.get();
    assert_eq!(details.imp().snapshot_row.subtitle().unwrap(), "studio");

    it.app.host.set_capabilities(Capabilities::default());
    it.app.host.lose_connection();
    settle();
    wait_until(|| it.app.connection.state() == ConnectionState::Connected);
    settle();
    assert!(!has_entry(&it.vm));
    assert!(!tab.imp().snapshot_buttons.is_visible());
    assert!(!details.imp().snapshot_row.is_visible());
    assert!(!it.app.vm_action("take-snapshot").is_enabled());
}
