// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the user can change on the Details page itself.

use super::*;
use crate::library::VcVm;
use crate::vm_details::VcVmDetails;
use crate::widgets::{VcNotesGroup, VcOsTile};

fn details(app: &App) -> VcVmDetails {
    fn find(widget: &gtk::Widget) -> Option<VcVmDetails> {
        if let Some(found) = widget.downcast_ref::<VcVmDetails>() {
            return Some(found.clone());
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
    find(app.view.upcast_ref()).expect("the details")
}

fn open() -> (App, VcVm) {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Off);
    app.start();
    app.view.open(app.vm(&id), true);
    app.run("win.show-details");
    let vm = app.connection.vm(&id).expect("the VM");
    (app, vm)
}

#[gtk::test]
fn notes_change_in_place() {
    let (app, vm) = open();
    let details = details(&app);
    let notes = details.imp().notes.imp();
    assert!(has_text(&details, "Nothing written down yet"));

    notes.edit.emit_clicked();
    notes
        .text
        .buffer()
        .set_text("  Backup on Sundays\n& more  ");
    notes.save.emit_clicked();
    let text = "Backup on Sundays\n& more";
    wait_until(|| vm.with(|vm| vm.notes.as_deref() == Some(text)));
    wait_until(|| has_text(&details, text));

    // What comes from another program does not disturb the user.
    notes.edit.emit_clicked();
    notes.text.buffer().set_text("My own");
    app.host
        .change_vm(&vm.id(), |vm| vm.notes = Some("Theirs".into()));
    settle();
    let buffer = notes.text.buffer();
    let (start, end) = buffer.bounds();
    assert_eq!(buffer.text(&start, &end, false), "My own");
    notes.cancel.emit_clicked();
    wait_until(|| has_text(&details, "Theirs"));
}

#[gtk::test]
fn a_picked_icon_replaces_the_letter() {
    let (app, vm) = open();
    let tile: VcOsTile = details(&app).imp().tile.get();
    assert!(has_text(&tile, "W"));
    let show = |icon: Option<&str>| {
        let icon = icon.map(str::to_owned);
        app.host.change_vm(&vm.id(), |vm| vm.icon = icon);
        settle();
        tile.child().unwrap()
    };
    let icon = show(Some("server")).downcast::<gtk::Image>().unwrap();
    assert_eq!(icon.icon_name().unwrap(), "network-server-symbolic");

    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/icons/hicolor/scalable/apps")
        .join(format!("{}.svg", config::APP_ID));
    let context = glib::MainContext::default();
    let image = context
        .block_on(crate::vm_icon::read_image(&gio::File::for_path(file)))
        .unwrap();
    let picture = show(Some(&image)).downcast::<gtk::Image>().unwrap();
    assert!(picture.paintable().is_some());

    show(None);
    assert!(has_text(&tile, "W"));
}

/// Writes notes for the VM of the current tab, and does not save them.
fn write_notes(app: &App, text: &str) -> VcNotesGroup {
    app.run("win.show-details");
    let page = app.view.current_tab().unwrap().vm_page().unwrap();
    let notes = page.notes();
    notes.imp().edit.emit_clicked();
    notes.imp().text.buffer().set_text(text);
    settle();
    notes
}

fn answer(app: &App, response: &str) {
    wait_until(|| app.dialog().is_some());
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    wait_until(|| has_text(&dialog, "Save the Notes of “web”?"));
    dialog.emit_by_name::<()>("response", &[&response]);
    dialog.force_close();
    settle();
}

#[gtk::test]
fn a_look_at_another_vm_keeps_the_notes() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let web = app.host.add_vm("web", VmState::Off);
    let mail = app.host.add_vm("mail", VmState::Off);
    app.start();
    app.view.open(app.vm(&web), false);
    let notes = write_notes(&app, "Mine");
    app.view.open(app.vm(&mail), false);
    settle();
    assert_eq!(app.tabs(), ["Home", "web", "mail*"]);
    app.view.open(app.vm(&web), false);
    settle();
    assert_eq!(app.tabs(), ["Home", "web*", "mail"]);
    assert!(notes.has_changes() && app.dialog().is_none());
}

#[gtk::test]
fn closing_asks_about_notes() {
    let (app, vm) = open();
    let notes = write_notes(&app, "Mine");
    let is_open = || app.window.application().is_some();
    app.run("win.close-tab");
    answer(&app, "cancel");
    assert_eq!(app.tabs(), ["Home", "web*"]);
    assert!(notes.has_changes());
    app.window.close();
    answer(&app, "cancel");
    assert!(is_open() && notes.has_changes());

    app.run("win.close-tab");
    answer(&app, "save");
    wait_until(|| app.tabs().len() == 1);
    assert_eq!(vm.with(|vm| vm.notes.clone()).as_deref(), Some("Mine"));

    app.view.open(app.vm(&vm.id()), true);
    write_notes(&app, "Mine");
    app.run("win.close-tab");
    // Nothing is different.
    assert_eq!(app.tabs(), ["Home*"]);

    app.view.open(app.vm(&vm.id()), true);
    write_notes(&app, "Other");
    app.window.close();
    answer(&app, "discard");
    wait_until(|| !is_open());
    assert_eq!(vm.with(|vm| vm.notes.clone()).as_deref(), Some("Mine"));
}

#[gtk::test]
fn the_window_of_a_tab_asks_about_notes() {
    let (app, _vm) = open();
    let notes = write_notes(&app, "Mine");
    let (page, _) = app.view.tabs().remove(1);
    app.view.detach(&page);
    settle();
    let view = app.view.views().remove(1);
    let window = view.window().and_downcast::<adw::ApplicationWindow>();
    let window = window.unwrap();
    window.close();
    wait_until(|| window.visible_dialog().is_some());
    assert!(notes.has_changes());
    let dialog = window.visible_dialog().unwrap();
    dialog.emit_by_name::<()>("response", &[&"discard"]);
    dialog.force_close();
    wait_until(|| window.application().is_none());
}

#[gtk::test]
fn notes_go_with_their_vm() {
    let (app, vm) = open();
    write_notes(&app, "Mine");
    app.host.remove_vm(&vm.id());
    wait_until(|| app.tabs().len() == 1);
    assert!(app.dialog().is_none());
}

#[gtk::test]
fn graphs_only_measure_while_somebody_looks() {
    use std::time::{Duration, Instant};
    use virtual_commando_core::{MemoryUse, Usage, VmStats};

    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Running);
    let start = Instant::now();
    let tell = |half_seconds: u32| {
        let second = Duration::from_secs(1) * half_seconds / 2;
        app.host.set_stats(
            &id,
            VmStats {
                // One of two vCPUs is busy.
                cpu_time: Some(second),
                memory: Some(MemoryUse {
                    usage: Usage {
                        used: 1 << 30,
                        total: 4 << 30,
                    },
                    is_from_guest: false,
                }),
                disk_read: Some(u64::from(half_seconds) << 20),
                disk_written: Some(0),
                ..VmStats::new(start + second)
            },
        );
    };
    tell(0);
    app.start();
    app.view.open(app.vm(&id), true);
    app.run("win.show-console");
    settle();
    assert_eq!(app.host.stats_requests().len(), 0);

    app.run("win.show-details");
    wait_until(|| app.host.stats_requests().len() == 1);
    tell(2);
    let details = details(&app);
    wait_until(|| has_text(&details, "50%"));
    for text in [
        "1 GiB",
        "of 4 GiB · on the host",
        "2 MiB/s",
        "Read 2 MiB/s",
        "Write 0 B/s",
        // The network.
        "Unknown",
    ] {
        assert!(has_text(&details, text), "{text}: {:?}", texts(&details));
    }

    settings::app().set_boolean("stats-devices", false).unwrap();
    wait_until(|| {
        app.host
            .stats_requests()
            .last()
            .is_some_and(|it| !it.devices)
    });
    assert!(!details.imp().performance.imp().disks.is_visible());
    settings::app().reset("stats-devices");

    app.run("win.show-console");
    settle();
    let count = app.host.stats_requests().len();
    std::thread::sleep(Duration::from_millis(1100));
    settle();
    assert_eq!(app.host.stats_requests().len(), count);
}

#[gtk::test]
fn a_vm_that_is_off_shows_its_last_run() {
    use virtual_commando_core::{LastRun, Time, Usage};

    let (app, vm) = open();
    let details = details(&app);
    assert!(has_text(&details, "Last Run") && !has_text(&details, "Performance"));
    assert!(has_text(&details, "Unknown"));
    // It was just opened, and the host could not tell.
    assert!(!details.imp().performance.imp().storage_row.is_visible());

    app.host.set_disk_usage(Some(Usage {
        used: 3 << 30,
        total: 20 << 30,
    }));
    app.run("win.show-console");
    app.run("win.show-details");
    let now = Time::now().0;
    app.host.change_vm(&vm.id(), |vm| {
        vm.last_run = Some(LastRun {
            started: Some(Time(now - 3_720_000)),
            stopped: Some(Time(now)),
        });
    });
    wait_until(|| has_text(&details, "1 h 2 min"));
    wait_until(|| has_text(&details, "3 of 20 GiB"));
    assert!(
        texts(&details)
            .iter()
            .any(|text| text.starts_with("Today, "))
    );
}
