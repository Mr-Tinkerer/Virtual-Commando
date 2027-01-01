// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the user can do with a VM.

use virtual_commando_core::{
    AddressSource, Autostart, DeletePlan, GuestAddresses, KeepReason, NewName, PowerAction, VmFile,
    VmFileKind,
};

use super::*;
use crate::group_actions::{self, VmGroup};
use crate::library::{Status, VcVm, Work};
use crate::rename_dialog::VcRenameDialog;
use crate::sidebar_row::VcSidebarRow;
use crate::{rename_dialog, restart, settings, vm_actions};

/// An app with one VM, whose tab is open.
fn app_with_vm(state: VmState, capabilities: Capabilities) -> (App, VcVm) {
    set_up();
    let app = App::new(capabilities);
    let id = app.host.add_vm("web", state);
    app.start();
    app.view.open(app.vm(&id), true);
    let vm = app.connection.vm(&id).expect("the VM");
    (app, vm)
}

pub fn answer(app: &App, response: &str) {
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>();
    let dialog = dialog.expect("a question");
    // What a click on the button does.
    dialog.emit_by_name_with_details::<()>(
        "response",
        glib::Quark::from_str(response),
        &[&response],
    );
    dialog.force_close();
    settle();
}

fn check_buttons(widget: &gtk::Widget) -> Vec<gtk::CheckButton> {
    let mut found: Vec<_> = widget.downcast_ref().cloned().into_iter().collect();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(check_buttons(&widget));
        child = widget.next_sibling();
    }
    found
}

/// The labels in a menu, with those of its sections.
pub fn entries(menu: &impl IsA<gio::MenuModel>) -> Vec<String> {
    let mut found = Vec::new();
    for index in 0..menu.n_items() {
        if let Some(label) = menu.item_attribute_value(index, "label", None) {
            found.push(label.str().unwrap().replace('_', ""));
        }
        if let Some(section) = menu.item_link(index, "section") {
            found.extend(entries(&section));
        }
    }
    found
}

#[gtk::test]
fn power_actions_follow_the_state() {
    let (app, vm) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let check = |status: Status, enabled: &[&str]| {
        wait_until(|| vm.status() == status && vm.busy().is_none());
        for name in [
            "run",
            "pause",
            "shut-down",
            "reboot",
            "save",
            "force-off",
            "force-reset",
            "discard-saved-state",
        ] {
            let is_enabled = app.vm_action(name).is_enabled();
            assert_eq!(
                is_enabled,
                enabled.contains(&name),
                "{name} when {status:?}"
            );
        }
    };
    check(Status::Off, &["run"]);
    app.vm_action("run").activate(None);
    // Nothing else can happen meanwhile.
    assert_eq!(vm.busy().as_deref(), Some("Starting…"));
    assert!(!app.vm_action("run").is_enabled());
    let running = [
        "pause",
        "shut-down",
        "reboot",
        "save",
        "force-off",
        "force-reset",
    ];
    check(Status::Running, &running);
    app.vm_action("pause").activate(None);
    check(Status::Paused, &["run", "save", "force-off", "force-reset"]);
    app.vm_action("run").activate(None);
    check(Status::Running, &running);
    app.vm_action("save").activate(None);
    check(Status::Suspended, &["run", "discard-saved-state"]);
    app.vm_action("run").activate(None);
    check(Status::Running, &running);
    app.vm_action("shut-down").activate(None);
    check(Status::Off, &["run"]);
    assert!(has_text(&app.view, "Asked “web” to shut down"));

    app.host.lose_connection();
    wait_until(|| app.connection.state() != ConnectionState::Connected);
    assert!(!app.vm_action("run").is_enabled());
}

#[gtk::test]
fn losing_data_needs_a_yes() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.vm_action("force-reset").activate(None);
    settle();
    let question = app.dialog().expect("the question");
    wait_until(|| has_text(&question, "Force Reset “web”?"));
    answer(&app, "cancel");
    app.vm_action("force-off").activate(None);
    settle();
    answer(&app, "cancel");
    assert_eq!(vm.status(), Status::Running);

    app.vm_action("force-off").activate(None);
    settle();
    let question = app.dialog().expect("the question");
    wait_until(|| has_text(&question, "Force Off “web”?"));
    let dialog = question.downcast_ref::<adw::AlertDialog>().unwrap();
    let dont_ask = dialog.extra_child().and_downcast::<gtk::CheckButton>();
    dont_ask.unwrap().set_active(true);
    answer(&app, "go");
    wait_until(|| vm.status() == Status::Off && vm.busy().is_none());

    app.vm_action("run").activate(None);
    wait_until(|| vm.status() == Status::Running && vm.busy().is_none());
    app.vm_action("force-off").activate(None);
    wait_until(|| vm.status() == Status::Off);
    // The other questions still come.
    assert!(settings::app().boolean("ask-discard-saved-state"));
}

#[gtk::test]
fn a_failed_action_says_which() {
    let (app, vm) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let run = app.vm_action("run");
    // It goes away right before the click.
    let id = vm.id();
    app.host.remove_vm(&id);
    run.activate(None);
    wait_until(|| has_text(&app.window, "Could Not Start “web”"));
}

#[gtk::test]
fn a_host_without_an_action_greys_it_out() {
    let capabilities = Capabilities {
        power: vec![PowerAction::Start, PowerAction::ForceOff],
        ..FakeProvider::full_capabilities()
    };
    let (app, _vm) = app_with_vm(VmState::Running, capabilities);
    assert!(!app.vm_action("pause").is_enabled());
    assert!(!app.vm_action("shut-down").is_enabled());
    assert!(app.vm_action("force-off").is_enabled());
    let page = app.view.imp().tab_view.selected_page().unwrap().child();
    let page = page.downcast::<crate::tab::VcTab>().unwrap();
    let primary = page.vm_page().unwrap().imp().power.primary.clone();
    assert!(primary.is_mapped());
    assert_eq!(
        primary.tooltip_text().unwrap(),
        format!("{} can't do this", app.connection.provider_name())
    );
}

#[gtk::test]
fn the_menu_shows_what_fits_the_state() {
    let (app, vm) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let menu = |is_open| entries(&vm_actions::menu(&vm, &app.view, is_open));
    let power = || {
        let menu = vm_actions::menu(&vm, &app.view, false);
        let section = menu.item_link(1, "section").unwrap();
        entries(&section.item_link(0, "submenu").unwrap())
    };
    assert_eq!(menu(false)[..3], ["Open in New Tab", "Power", "Settings"]);
    assert_eq!(power(), ["Start"]);
    // Its tab has the power buttons next to the menu.
    assert_eq!(menu(true)[0], "Settings");
    app.host.change_vm(&vm.id(), |vm| vm.has_saved_state = true);
    wait_until(|| vm.status() == Status::Suspended);
    assert_eq!(power(), ["Restore", "Discard Saved State"]);
}

fn details(app: &App) -> crate::vm_details::VcVmDetails {
    let page = app.view.imp().tab_view.selected_page().unwrap().child();
    let page = page.downcast::<crate::tab::VcTab>().unwrap();
    page.vm_page().unwrap().imp().details.get()
}

#[gtk::test]
fn a_new_name_is_checked_and_waits_for_the_vm() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let other = app.host.add_vm("mail", VmState::Off);
    app.host
        .change_vm(&other, |vm| vm.pending_rename = Some("post".into()));
    // Now "post" is its real name.
    let other = || app.connection.vm(&other);
    wait_until(|| other().is_some_and(|vm| vm.with(|vm| vm.name == "post")));

    app.vm_action("rename").activate(None);
    settle();
    let dialog = app.dialog().and_downcast::<VcRenameDialog>();
    let dialog = dialog.expect("the rename dialog");
    let imp = dialog.imp();
    assert!(imp.waits.is_revealed());
    for (name, hint, is_good) in [
        ("web", "Internal name: web", false),
        (" ", "Enter a name", false),
        // Another VM has the internal name, but may have the same display name.
        ("post", "Internal name: post_2", true),
        ("web/2", "Internal name: web_2", true),
        ("Wéb & 2", "Internal name: W_b_2", true),
        ("2", "Internal name: vm_2", true),
        (" web 2 ", "Internal name: web_2", true),
    ] {
        imp.name_row.set_text(name);
        assert_eq!(imp.hint.label(), hint, "{name}");
        assert_eq!(imp.rename.is_sensitive(), is_good, "{name}");
    }
    imp.name_row.set_text("web 2 ");
    imp.rename.emit_clicked();
    wait_until(|| vm.display_name() == "web 2" && vm.busy().is_none());
    assert_eq!(vm.with(|vm| vm.name.clone()), "web");
    let details = details(&app);
    let row = &details.imp().name_row;
    assert!(row.subtitle().unwrap().contains("Still called “web”"));

    app.vm_action("shut-down").activate(None);
    wait_until(|| vm.with(|vm| vm.name == "web_2" && vm.pending_rename.is_none()));
    // The internal name says nothing new.
    assert_eq!(row.subtitle().unwrap(), "web 2");
}

#[gtk::test]
fn a_temporary_vm_only_gets_another_display_name() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.host.change_vm(&vm.id(), |vm| vm.persistent = false);
    wait_until(|| !vm.with(|vm| vm.persistent));
    app.vm_action("rename").activate(None);
    settle();
    let dialog = app.dialog().and_downcast::<VcRenameDialog>().unwrap();
    let imp = dialog.imp();
    assert!(imp.waits.is_revealed() && imp.waits.title().contains("is temporary"));
    imp.name_row.set_text("mail");
    assert_eq!(imp.hint.label(), "Internal name: web");
    imp.rename.emit_clicked();
    wait_until(|| vm.display_name() == "mail" && vm.busy().is_none());
    assert_eq!(app.host.renames(), [None]);
    // Its internal name stays, so the same name again changes nothing.
    assert!(!rename_dialog::is_new(&vm, "mail"));
}

#[gtk::test]
fn autostart_follows_the_switches() {
    let (app, vm) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let autostart = || vm.with(|vm| vm.autostart);
    let group = details(&app).imp().autostart.get();
    let (always, once) = (group.imp().always.get(), group.imp().once.get());
    assert!(!once.is_mapped());
    always.set_active(true);
    wait_until(|| autostart() == Autostart::Always);
    once.set_active(true);
    wait_until(|| autostart() == Autostart::Once);
    // It was the next time.
    app.host
        .change_vm(&vm.id(), |vm| vm.autostart = Autostart::Never);
    wait_until(|| !always.is_active());
    assert_eq!(autostart(), Autostart::Never);
}

#[gtk::test]
fn addresses_show_while_the_vm_runs() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Running);
    app.host.set_addresses(
        &id,
        GuestAddresses {
            addresses: vec!["192.0.2.7".parse().unwrap(), "2001:db8::7".parse().unwrap()],
            source: AddressSource::GuestAgent,
        },
    );
    settings::app().set_string("vm-view", "list").unwrap();
    app.start();
    wait_until(|| has_text(&app.view, "192.0.2.7"));

    app.view.open(app.vm(&id), true);
    app.run("win.show-details");
    let row = details(&app).imp().address_row.get();
    wait_until(|| has_text(&row, "IP address · from the guest agent · +1"));
    app.host.change_vm(&id, |vm| vm.state = VmState::Off);
    wait_until(|| !row.is_visible());
}

/// Three disks, of which the second is shared and the third is missing, the UEFI
/// settings, and a TPM in a folder with something else.
fn files() -> DeletePlan {
    let disk = |target: &str, keep| VmFile {
        kind: VmFileKind::Disk(target.into()),
        path: format!("/images/web-{target}.qcow2"),
        size: Some(2 << 30),
        keep,
        backing: None,
    };
    DeletePlan {
        files: vec![
            disk("vda", None),
            disk("vdb", Some(KeepReason::UsedBy("mail".into()))),
            disk("vdc", Some(KeepReason::Missing)),
            VmFile {
                kind: VmFileKind::Nvram,
                path: "/nvram/web.fd".into(),
                size: None,
                keep: None,
                backing: None,
            },
            VmFile {
                kind: VmFileKind::TpmState,
                path: "/data/tpm/".into(),
                size: None,
                keep: Some(KeepReason::OtherContents(Some("disk.img".into()))),
                backing: None,
            },
        ],
        snapshots: 1,
    }
}

fn checks(widget: &gtk::Widget) -> Vec<gtk::CheckButton> {
    if let Some(check) = widget.downcast_ref::<gtk::CheckButton>() {
        return vec![check.clone()];
    }
    let mut found = Vec::new();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(checks(&widget));
        child = widget.next_sibling();
    }
    found
}

#[gtk::test]
fn deleting_a_vm_lists_its_files() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.host.set_files(&vm.id(), files());
    app.vm_action("delete").activate(None);
    settle();
    let dialog = app.dialog().expect("the first question");
    wait_until(|| has_text(&dialog, "“web” Is Still On"));
    answer(&app, "force-off");
    wait_until(|| {
        let dialog = app.dialog();
        dialog.is_some_and(|dialog| has_text(&dialog, "web-vda.qcow2"))
    });
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    assert_eq!(dialog.response_label("delete"), "_Delete VM and 1 Disk");
    assert!(dialog.body().contains("Its 1 snapshot goes too."));
    assert!(has_text(&dialog, "Frees 2 GiB"));
    let checks = checks(dialog.upcast_ref());
    let ticked: Vec<bool> = checks.iter().map(CheckButtonExt::is_active).collect();
    assert_eq!(ticked, [true, false, false, true, false]);
    assert!(has_text(
        &dialog,
        "/data/tpm/\nThe whole folder goes, with everything in it\n“disk.img” is in it too"
    ));
    assert!(checks[1].is_sensitive() && !checks[2].is_sensitive());
    checks[1].set_active(true);
    assert_eq!(dialog.response_label("delete"), "_Delete VM and 2 Disks");
    checks[1].set_active(false);

    answer(&app, "delete");
    wait_until(|| app.connection.vm(&vm.id()).is_none());
    let deleted: Vec<String> = app
        .host
        .deleted_files()
        .into_iter()
        .map(|f| f.path)
        .collect();
    assert_eq!(deleted, ["/images/web-vda.qcow2", "/nvram/web.fd"]);
    wait_until(|| app.tabs() == ["Home*"]);
    assert!(!has_text(&app.view, "web no longer exists"));
}

#[gtk::test]
fn deleting_asks_again_before_it_forces_the_next_run() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.vm_action("delete").activate(None);
    settle();
    let set_run = |state, run: Option<&str>| {
        app.host.change_vm(&vm.id(), |vm| {
            vm.state = state;
            vm.run = run.map(Into::into);
        });
        settle();
    };
    let refuses = || {
        answer(&app, "force-off");
        assert_eq!(vm.status(), Status::Running);
        let dialog = app.dialog().expect("the question again");
        wait_until(|| has_text(&dialog, "“web” Is Still On"));
    };
    set_run(VmState::Running, Some("2"));
    refuses();
    // libvirt restarted, and gives out the same number again.
    set_run(VmState::Off, None);
    set_run(VmState::Running, Some("2"));
    refuses();
    // Nobody knows what happened meanwhile.
    lose_connection_for_a_moment(&app);
    refuses();

    let files = vm.mark_busy("Renaming…".into());
    answer(&app, "force-off");
    assert_eq!(vm.status(), Status::Running);
    assert!(app.dialog().is_none());
    drop(files);

    app.vm_action("delete").activate(None);
    settle();
    answer(&app, "force-off");
    wait_until(|| vm.status() == Status::Off);
}

#[gtk::test]
fn deleting_waits_for_the_new_names_of_the_files() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let set_files = |name: &str, keep| {
        let disk = VmFile {
            kind: VmFileKind::Disk("vda".into()),
            path: format!("/images/{name}.qcow2"),
            size: Some(1 << 30),
            keep,
            backing: None,
        };
        let plan = DeletePlan {
            files: vec![disk],
            snapshots: 0,
        };
        app.host.set_files(&vm.id(), plan);
    };
    app.host
        .change_vm(&vm.id(), |vm| vm.pending_rename = Some("mail".into()));
    app.host.hold_renames();
    set_files("web", Some(KeepReason::Missing));
    let release = || {
        // Without the focus, the end of a job is a notification of the
        // desktop, which the tests don't have.
        app.window.present();
        wait_until(|| app.window.is_active());
        app.host.release_renames();
    };
    let ask = || {
        app.vm_action("delete").activate(None);
        settle();
        answer(&app, "force-off");
        wait_until(|| vm.status() == Status::Off && app.dialog().is_some());
        // Long enough for a list that does not wait.
        let start = Instant::now();
        wait_until(|| start.elapsed() > Duration::from_millis(500));
    };
    ask();
    assert_eq!(vm.busy().as_deref(), Some("Renaming…"));
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    assert!(!has_text(&dialog, "web.qcow2"));
    assert!(!dialog.is_response_enabled("delete"));

    set_files("mail", None);
    release();
    wait_until(|| has_text(&dialog, "mail.qcow2"));
    assert_eq!(dialog.response_label("delete"), "_Delete VM and 1 Disk");
    answer(&app, "cancel");

    // A name that fails does not keep the VM from being deleted.
    app.host.add_vm("post", VmState::Off);
    app.host.hold_renames();
    app.host.change_vm(&vm.id(), |vm| {
        vm.state = VmState::Running;
        vm.pending_rename = Some("post".into());
    });
    wait_until(|| vm.status() == Status::Running);
    ask();
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    assert!(!has_text(&dialog, "mail.qcow2"));
    release();
    wait_until(|| has_text(&dialog, "mail.qcow2"));
}

fn lose_connection_for_a_moment(app: &App) {
    app.host.lose_connection();
    wait_until(|| app.connection.state() == ConnectionState::Lost);
    wait_until(|| app.connection.state() == ConnectionState::Connected);
    settle();
}

#[gtk::test]
fn an_image_stays_with_those_that_are_based_on_it() {
    let (app, vm) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let file = |kind, name: &str, keep, backing: Option<&str>| VmFile {
        kind,
        path: format!("/images/{name}"),
        size: Some(1 << 30),
        keep,
        backing: backing.map(|name| format!("/images/{name}")),
    };
    let image = || VmFileKind::Image("vda".into());
    let disk = VmFileKind::Disk("vda".into());
    let plan = DeletePlan {
        // The order must not matter.
        files: vec![
            file(image(), "web.base", Some(KeepReason::BaseImage), None),
            file(image(), "web.old", None, Some("web.base")),
            file(image(), "web.one", None, Some("web.old")),
            file(disk, "web.two", None, Some("web.one")),
            file(VmFileKind::SnapshotMemory, "web.mem", None, None),
        ],
        snapshots: 2,
    };
    app.host.set_files(&vm.id(), plan);
    app.vm_action("delete").activate(None);
    wait_until(|| {
        let dialog = app.dialog();
        dialog.is_some_and(|dialog| has_text(&dialog, "web.two"))
    });
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    let checks = checks(dialog.upcast_ref());
    let state = || -> Vec<_> {
        let states = checks.iter().map(|it| (it.is_active(), it.is_sensitive()));
        states.collect()
    };
    let (on, off, grey) = ((true, true), (false, true), (false, false));
    assert_eq!(state(), [off, on, on, on, on]);
    assert_eq!(dialog.response_label("delete"), "_Delete VM and 3 Disks");
    assert!(has_text(&dialog, "Frees 4 GiB"));
    assert!(has_text(
        &dialog,
        "Another image of disk vda · 1 GiB · /images/web.old\n“web.one” is based on it and breaks without it"
    ));

    checks[3].set_active(false);
    assert_eq!(state(), [grey, grey, grey, off, on]);
    assert_eq!(dialog.response_label("delete"), "_Delete VM");
    checks[3].set_active(true);
    assert_eq!(state(), [grey, grey, off, on, on]);
    answer(&app, "cancel");
}

#[gtk::test]
fn a_crashed_vm_that_is_kept_on_can_be_forced_off() {
    let (app, vm) = app_with_vm(VmState::Preserved, FakeProvider::full_capabilities());
    let is_enabled = |name| app.vm_action(name).is_enabled();
    settle();
    assert_eq!(vm.status_text(), "Crashed");
    assert!(has_text(&app.view, "The Virtual Machine Crashed"));
    assert!(!is_enabled("run") && !is_enabled("start-paused") && !is_enabled("shut-down"));
    assert!(is_enabled("force-off"));

    // The new name waits until it is off.
    app.host
        .change_vm(&vm.id(), |vm| vm.pending_rename = Some("mail".into()));
    settle();
    assert_eq!(vm.with(|vm| vm.name.clone()), "web");
    app.vm_action("delete").activate(None);
    settle();
    let dialog = app.dialog().expect("the first question");
    wait_until(|| has_text(&dialog, "“web” Is Still On"));
    answer(&app, "force-off");
    wait_until(|| vm.status() == Status::Off && vm.with(|vm| vm.name == "mail"));
    wait_until(|| is_enabled("run"));
}

#[gtk::test]
fn only_what_can_be_deleted_offers_it() {
    let capabilities = Capabilities {
        delete: false,
        rename: false,
        ..FakeProvider::full_capabilities()
    };
    let (app, vm) = app_with_vm(VmState::Off, capabilities);
    let menu = || entries(&vm_actions::menu(&vm, &app.view, true));
    assert_eq!(
        menu(),
        [
            "Settings",
            "Take Snapshot…",
            "Move to Folder",
            "Change Icon…",
            "Show Logs"
        ]
    );
    assert!(!app.vm_action("delete").is_enabled());
    app.host.set_capabilities(FakeProvider::full_capabilities());
    app.host.lose_connection();
    wait_until(|| {
        menu()
            == [
                "Settings",
                "Take Snapshot…",
                "Rename…",
                "Move to Folder",
                "Change Icon…",
                "Show Logs",
                "Delete…",
            ]
    });
    app.host.change_vm(&vm.id(), |vm| vm.persistent = false);
    let kept = [
        "Settings",
        "Take Snapshot…",
        "Rename…",
        "Move to Folder",
        "Change Icon…",
        "Show Logs",
    ];
    wait_until(|| menu() == kept);
}

#[gtk::test]
fn vms_move_between_folders() {
    let (app, vm) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let mail = app.host.add_vm("mail", VmState::Off);
    app.host
        .change_vm(&mail, |vm| vm.folder = Some("My_Work".into()));
    let folders = || entries(&crate::folders::menu(&vm));
    wait_until(|| folders() == ["MyWork", "Not in a Folder", "New Folder…"]);
    let folder = || vm.with(|vm| vm.folder.clone());

    let move_to = app.vm_action("move-to-folder");
    move_to.activate(Some(&"My_Work".to_variant()));
    wait_until(|| folder().as_deref() == Some("My_Work"));
    assert_eq!(move_to.state(), Some("My_Work".to_variant()));
    move_to.activate(Some(&"".to_variant()));
    wait_until(|| folder().is_none());

    app.vm_action("move-to-new-folder").activate(None);
    settle();
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    assert!(!dialog.is_response_enabled("go"));
    let name = dialog.extra_child().unwrap().first_child();
    let name = name.and_downcast::<adw::EntryRow>().unwrap();
    name.set_text(" Lab ");
    assert!(dialog.is_response_enabled("go"));
    answer(&app, "go");
    wait_until(|| folder().as_deref() == Some("Lab"));
}

/// A VM that was added while the app runs.
fn arrived(app: &App, id: &VmId) -> VcVm {
    wait_until(|| app.connection.vm(id).is_some());
    app.connection.vm(id).unwrap()
}

/// The row of the sidebar with this title.
fn sidebar_row(app: &App, title: &str) -> VcSidebarRow {
    fn find(widget: &gtk::Widget, title: &str) -> Option<VcSidebarRow> {
        if let Some(row) = widget.downcast_ref::<VcSidebarRow>() {
            return Some(row.clone()).filter(|row| texts(row).iter().any(|text| text == title));
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            if let Some(row) = find(&widget, title) {
                return Some(row);
            }
            child = widget.next_sibling();
        }
        None
    }
    let sidebar = app.view.imp().sidebar.get();
    wait_until(|| find(sidebar.upcast_ref(), title).is_some());
    find(sidebar.upcast_ref(), title).unwrap()
}

/// Drags can't be made up here, so this calls what comes after one.
#[gtk::test]
fn a_vm_can_be_dropped_on_a_folder() {
    let (app, vm) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let mail = app.host.add_vm("mail", VmState::Off);
    app.host
        .change_vm(&mail, |vm| vm.folder = Some("Work".into()));
    let folder = || vm.with(|vm| vm.folder.clone());
    let mail = arrived(&app, &mail);

    assert!(
        !sidebar_row(&app, "Work").take(std::slice::from_ref(&mail)),
        "it is there"
    );
    assert!(!sidebar_row(&app, "Networks").take(std::slice::from_ref(&vm)));
    assert!(sidebar_row(&app, "Work").take(std::slice::from_ref(&vm)));
    wait_until(|| folder().as_deref() == Some("Work"));
    // The connection stands for no folder, and a VM for its own.
    let connection = app.connection.label();
    assert!(sidebar_row(&app, &connection).take(std::slice::from_ref(&vm)));
    wait_until(|| folder().is_none() && vm.busy().is_none());
    assert!(sidebar_row(&app, "mail").take(std::slice::from_ref(&vm)));
    wait_until(|| folder().as_deref() == Some("Work"));

    let busy = vm.mark_busy("Busy…".into());
    assert!(!sidebar_row(&app, &connection).take(std::slice::from_ref(&vm)));
    drop(busy);
}

#[gtk::test]
fn a_folder_turns_off_all_of_its_vms() {
    let (app, web) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let ids = [
        app.host.add_vm("mail", VmState::Running),
        app.host.add_vm("old", VmState::Off),
        app.host.add_vm("other", VmState::Running),
    ];
    for id in [&web.id(), &ids[0], &ids[1]] {
        app.host.change_vm(id, |vm| vm.folder = Some("Work".into()));
    }
    let [mail, old, other] = ids.map(|id| arrived(&app, &id));
    let actions = || {
        settle();
        let folder = sidebar_row(&app, "Work").group().unwrap();
        assert_eq!(folder.vms.len(), 3);
        group_actions::actions(&folder, &app.view)
    };
    wait_until(|| {
        [&web, &old]
            .iter()
            .all(|vm| vm.with(|vm| vm.folder.is_some()))
    });
    let all_are = |status: Status| {
        let vms = [&web, &mail];
        wait_until(|| {
            vms.iter()
                .all(|vm| vm.status() == status && vm.busy().is_none())
        });
        assert_eq!(
            (old.status(), other.status()),
            (Status::Off, Status::Running)
        );
    };
    let start = || {
        for vm in [&web, &mail] {
            vm_actions::run(&app.view, vm);
        }
        all_are(Status::Running);
    };

    actions().activate_action("shut-down", None);
    all_are(Status::Off);
    wait_until(|| has_text(&app.view, "Asked 2 VMs to shut down"));
    // Nothing is left to do.
    for name in ["shut-down", "reboot", "save", "force-off", "force-reset"] {
        assert!(!actions().is_action_enabled(name), "{name}");
    }
    start();
    actions().activate_action("save", None);
    all_are(Status::Suspended);
    start();

    // One question for all, which names them.
    actions().activate_action("force-off", None);
    settle();
    let question = app.dialog().expect("the question");
    wait_until(|| has_text(&question, "Force Off 2 VMs?"));
    assert!(
        texts(&question)
            .iter()
            .any(|text| text.ends_with("\nmail, web"))
    );
    answer(&app, "cancel");
    all_are(Status::Running);
    actions().activate_action("force-off", None);
    settle();
    answer(&app, "go");
    all_are(Status::Off);
}

/// Selects the rows from the first VM to the last, as Shift does.
fn select(app: &App, first: &str, last: &str) {
    let sidebar = app.view.imp().sidebar.get();
    let selection = sidebar.imp().selection.get().unwrap();
    let position = |name: &str| {
        let rows = items::<glib::Object>(selection);
        let position = rows.iter().position(|row| {
            let row = row.downcast_ref::<gtk::TreeListRow>().unwrap();
            let item = row.item().and_downcast::<crate::library::VcTreeItem>();
            matches!(item.unwrap().node(), Node::Vm(vm) if vm.display_name() == name)
        });
        position.expect("the row") as u32
    };
    let (first, last) = (position(first), position(last));
    selection.select_range(first, last - first + 1, true);
    settle();
}

#[gtk::test]
fn selected_vms_are_used_together() {
    let (app, web) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let [a, b] = ["a", "b"].map(|name| {
        let id = app.host.add_vm(name, VmState::Off);
        arrived(&app, &id)
    });
    sidebar_row(&app, "a");
    settle();
    let group = |title: &str| sidebar_row(&app, title).group();
    let run = |group: &VmGroup, action: &str| {
        let actions = group_actions::actions(group, &app.view);
        assert!(actions.is_action_enabled(action), "{action}");
        actions.activate_action(action, None);
        settle();
    };
    let folders = || [&a, &b, &web].map(|vm| vm.with(|vm| vm.folder.clone().unwrap_or_default()));
    let tabs = app.tabs();

    assert!(group("a").is_none());
    let sidebar = app.view.imp().sidebar.get();
    let is_blue = || sidebar.imp().list.has_css_class("picked");
    assert!(!is_blue());
    select(&app, "a", "b");
    assert_eq!(app.tabs(), tabs, "only a single one opens");
    assert!(is_blue());
    // A new row does not end it.
    let late = app.host.add_vm("late", VmState::Off);
    arrived(&app, &late);
    sidebar_row(&app, "late");
    settle();
    let both = group("a").expect("the selected ones");
    assert_eq!(both.vms, [a.clone(), b.clone()]);
    assert!(both.folder.is_none() && group("web").is_none());
    assert_eq!(
        entries(&group_actions::menu(&both)),
        ["2 VMs", "Power", "Group in New Folder…", "Move to Folder"]
    );

    run(&both, "start");
    let both_are = |status: Status| {
        wait_until(|| {
            [&a, &b]
                .iter()
                .all(|vm| vm.status() == status && vm.busy().is_none())
        });
    };
    both_are(Status::Running);
    // Start also goes on with those that are not off.
    run(&both, "save");
    both_are(Status::Suspended);
    run(&both, "start");
    both_are(Status::Running);
    assert!(!group_actions::actions(&both, &app.view).is_action_enabled("start"));
    assert_eq!(web.status(), Status::Off);

    let name = |name: &str| {
        let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
        let row = dialog.extra_child().unwrap().first_child();
        let row = row.and_downcast::<adw::EntryRow>().unwrap();
        assert!(!dialog.is_response_enabled("go"));
        row.set_text(name);
        assert!(dialog.is_response_enabled("go"));
        answer(&app, "go");
    };
    run(&both, "move-to-new-folder");
    name("Lab");
    wait_until(|| folders() == ["Lab", "Lab", ""]);
    let lab = group("Lab").expect("the folder");
    assert_eq!(
        entries(&group_actions::menu(&lab)),
        ["Power", "Rename…", "Ungroup"]
    );
    run(&lab, "rename");
    name("Work");
    wait_until(|| folders() == ["Work", "Work", ""]);
    // From Home over the connection and the folder, but only the VMs count.
    let selection = sidebar.imp().selection.get().unwrap();
    selection.select_range(0, selection.n_items(), true);
    assert_eq!(sidebar.selected_vms().len(), 4);
    assert_eq!(selection.selection().size(), 4);
    // Without any VM, it goes back to the current tab.
    selection.select_range(0, 3, true);
    assert_eq!(sidebar.selected_key(), Some(Node::Vm(web.clone()).key()));
    assert!(!is_blue());
    assert_eq!(app.tabs(), tabs);
    run(&group("Work").unwrap(), "ungroup");
    wait_until(|| folders() == ["", "", ""]);

    settle();
    select(&app, "a", "web");
    let all = group("web").unwrap();
    assert_eq!(all.vms.len(), 4);
    app.host
        .change_vm(&late, |vm| vm.folder = Some("Old".into()));
    assert!(sidebar_row(&app, "Old").take(&all.vms));
    wait_until(|| folders() == ["Old", "Old", "Old"]);
}

#[gtk::test]
fn the_vms_of_a_folder_fail_together() {
    let (app, web) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let mail = app.host.add_vm("mail", VmState::Running);
    let mail = arrived(&app, &mail);
    let folder = VmGroup {
        folder: None,
        vms: vec![mail.clone(), web.clone()],
    };
    let actions = group_actions::actions(&folder, &app.view);
    // They go away right before the click.
    app.host.remove_vm(&mail.id());
    app.host.remove_vm(&web.id());
    actions.activate_action("shut-down", None);
    wait_until(|| has_text(&app.window, "Could Not Shut Down “mail”, “web”"));
    assert!(!has_text(&app.view, "Asked 0 VMs to shut down"));
}

#[gtk::test]
fn a_restart_shuts_down_and_starts_again() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let jobs = app.library.jobs().jobs().clone();
    let was_off = std::rc::Rc::new(std::cell::Cell::new(false));
    vm.connect_closure(
        "changed",
        false,
        glib::closure_local!(
            #[strong]
            was_off,
            move |vm: VcVm| was_off.set(was_off.get() || vm.status() == Status::Off)
        ),
    );
    restart::restart(&app.view, &vm);
    assert_eq!(jobs.n_items(), 1);
    assert!(!vm_actions::is_ready(&vm));
    wait_until(|| jobs.n_items() == 0);
    assert!(was_off.get());
    assert_eq!(vm.status(), Status::Running);
    assert!(app.dialog().is_none());
}

#[gtk::test]
fn a_temporary_vm_is_not_shut_down_for_a_restart() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.host.change_vm(&vm.id(), |vm| vm.persistent = false);
    wait_until(|| !vm.with(|vm| vm.persistent));
    let was_off = std::rc::Rc::new(std::cell::Cell::new(false));
    vm.connect_closure(
        "changed",
        false,
        glib::closure_local!(
            #[strong]
            was_off,
            move |vm: VcVm| was_off.set(was_off.get() || vm.status() == Status::Off)
        ),
    );
    restart::restart(&app.view, &vm);
    wait_until(|| vm.busy().is_none());
    settle();
    assert!(!was_off.get());
    assert_eq!(vm.status(), Status::Running);
}

#[gtk::test]
fn a_restart_asks_when_the_guest_does_not_listen() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let jobs = app.library.jobs().jobs().clone();
    app.host.ignore_shut_down(true);
    let restart = || restart::restart_with(&app.view, &vm, Duration::from_millis(100));
    let is_asked = || app.dialog().is_some();
    restart();
    wait_until(is_asked);
    answer(&app, "wait");
    wait_until(is_asked);
    assert_eq!(vm.status(), Status::Running);
    answer(&app, "force");
    wait_until(|| jobs.n_items() == 0);
    assert_eq!(vm.status(), Status::Running);

    // The guest makes it before the user answers.
    restart();
    wait_until(is_asked);
    app.host.change_vm(&vm.id(), |vm| vm.state = VmState::Off);
    wait_until(|| jobs.n_items() == 0 && !is_asked());
    assert_eq!(vm.status(), Status::Running);
}

/// Clicks an action of the VM, and says yes to its question.
fn force(app: &App, action: &str, note: &str) {
    assert!(app.vm_action(action).is_enabled(), "{action} is grey");
    app.vm_action(action).activate(None);
    settle();
    let question = app.dialog().expect("the question");
    wait_until(|| texts(&question).iter().any(|text| text.contains(note)));
    answer(app, "go");
}

#[gtk::test]
fn a_restarting_vm_can_be_forced() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let jobs = app.library.jobs().jobs().clone();
    app.host.ignore_shut_down(true);
    restart::restart(&app.view, &vm);
    settle();
    for name in ["shut-down", "reboot", "pause", "save", "delete", "rename"] {
        assert!(!app.vm_action(name).is_enabled(), "{name}");
    }
    // The job goes on with the start.
    force(&app, "force-off", "The VM then starts again");
    wait_until(|| jobs.n_items() == 0);
    assert_eq!(vm.status(), Status::Running);

    // It stays on, so there is nothing to start.
    restart::restart(&app.view, &vm);
    settle();
    force(&app, "force-reset", "This also cancels the restart");
    wait_until(|| jobs.n_items() == 0 && vm.busy().is_none());
    assert_eq!(vm.status(), Status::Running);
    wait_until(|| has_text(&app.view, "Reset “web”. Its new settings keep waiting."));
    assert!(app.dialog().is_none());
}

#[gtk::test]
fn nothing_is_forced_while_the_files_are_in_use() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let forced = || ["force-off", "force-reset"].map(|name| app.vm_action(name).is_enabled());
    assert_eq!(forced(), [true, true]);
    app.vm_action("force-off").activate(None);
    settle();
    let _asking = vm.mark_busy_with(Work::Asking, "Rebooting…".into());
    assert_eq!(forced(), [true, true]);
    let saving = vm.mark_busy_with(Work::Changing, "Suspending…".into());
    assert_eq!(forced(), [true, false]);
    drop(saving);
    let files = vm.mark_busy("Renaming…".into());
    assert_eq!(forced(), [false, false]);
    // The question is older than that.
    answer(&app, "go");
    assert_eq!(vm.status(), Status::Running);
    drop(files);
    assert_eq!(forced(), [true, true]);
}

#[gtk::test]
fn an_old_question_does_not_force_the_next_run() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.vm_action("force-off").activate(None);
    settle();
    app.host.change_vm(&vm.id(), |vm| vm.run = Some("2".into()));
    wait_until(|| vm.with(|vm| vm.run.as_deref() == Some("2")));
    answer(&app, "go");
    assert_eq!(vm.status(), Status::Running);

    // It has the same number after libvirt restarted.
    app.vm_action("force-off").activate(None);
    settle();
    lose_connection_for_a_moment(&app);
    answer(&app, "go");
    assert_eq!(vm.status(), Status::Running);
}

#[gtk::test]
fn a_question_about_the_guest_ends_with_the_connection() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.host.ignore_shut_down(true);
    let patience = Duration::from_secs(2);
    let work = vm_actions::power_with(&app.view, &vm, PowerAction::ShutDown, patience);
    glib::spawn_future_local(work);
    wait_until(|| app.dialog().is_some());
    lose_connection_for_a_moment(&app);
    assert!(app.dialog().is_none());
    assert_eq!(vm.status(), Status::Running);
}

/// Moves the only tab to a window of its own.
fn detach_tab(app: &App) -> VcMainView {
    let page = app.view.imp().tab_view.selected_page().unwrap();
    app.view.detach(&page);
    settle();
    let view = app.view.views().pop().unwrap();
    assert!(view.is_detached());
    view
}

fn move_back(app: &App, view: VcMainView) {
    let page = view.imp().tab_view.selected_page().unwrap();
    view.attach(&page);
    drop((page, view));
    wait_until(|| app.view.views().len() == 1);
}

#[gtk::test]
fn the_question_about_a_guest_comes_after_its_window_is_gone() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.host.ignore_shut_down(true);
    let patience = Duration::from_millis(500);
    let is_asked = || app.dialog().is_some();

    // The tab moves back.
    let view = detach_tab(&app);
    let work = vm_actions::power_with(&view, &vm, PowerAction::ShutDown, patience);
    glib::spawn_future_local(work);
    settle();
    move_back(&app, view);
    wait_until(is_asked);
    answer(&app, "stop");
    wait_until(|| !is_asked());

    // The window closes, and the tab with it.
    let view = detach_tab(&app);
    restart::restart_with(&view, &vm, patience);
    settle();
    view.window().unwrap().close();
    drop(view);
    wait_until(is_asked);
    answer(&app, "stop");
    let jobs = app.library.jobs().jobs().clone();
    wait_until(|| jobs.n_items() == 0 && vm.busy().is_none());
    assert_eq!(vm.status(), Status::Running);
}

#[gtk::test]
fn the_question_about_a_guest_moves_when_its_window_goes() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.host.ignore_shut_down(true);
    let view = detach_tab(&app);
    let patience = Duration::from_millis(100);
    let work = vm_actions::power_with(&view, &vm, PowerAction::ShutDown, patience);
    glib::spawn_future_local(work);
    let window = view.window().and_downcast::<adw::ApplicationWindow>();
    let window = window.expect("our window");
    wait_until(|| window.visible_dialog().is_some());
    assert!(app.dialog().is_none());
    // Such as when its tab is dropped in the main window.
    window.destroy();
    drop((window, view));
    wait_until(|| app.dialog().is_some());
    answer(&app, "force");
    wait_until(|| vm.status() == Status::Off);
}

#[gtk::test]
fn an_error_comes_after_the_window_of_its_vm_is_gone() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let view = detach_tab(&app);
    let work = vm_actions::power(&view, &vm, PowerAction::Start);
    move_back(&app, view);
    glib::spawn_future_local(work);
    wait_until(|| app.dialog().is_some());
}

#[gtk::test]
fn a_guest_that_does_not_listen_can_be_forced() {
    let (app, vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    app.host.ignore_shut_down(true);
    let ask = |action| {
        let patience = Duration::from_millis(100);
        let work = vm_actions::power_with(&app.view, &vm, action, patience);
        glib::spawn_future_local(work);
    };
    let is_asked = || app.dialog().is_some();
    let wait_a_moment = || {
        let end = std::time::Instant::now() + Duration::from_millis(700);
        wait_until(|| std::time::Instant::now() > end);
    };

    ask(PowerAction::ShutDown);
    wait_until(is_asked);
    wait_until(|| has_text(&app.dialog().unwrap(), "“web” Does Not Shut Down"));
    assert!(vm_actions::is_ready(&vm));
    answer(&app, "wait");
    wait_until(is_asked);
    answer(&app, "stop");
    wait_a_moment();
    assert!(!is_asked());
    assert_eq!(vm.status(), Status::Running);

    // A reset ends a restart, and the VM stays on.
    ask(PowerAction::Reboot);
    wait_until(is_asked);
    wait_until(|| has_text(&app.dialog().unwrap(), "“web” Does Not Restart"));
    let reboots = vm.reboots();
    answer(&app, "force");
    wait_until(|| vm.reboots() == reboots + 1);
    wait_a_moment();
    assert!(!is_asked());
    assert_eq!(vm.status(), Status::Running);

    // The newer request counts, and only one question comes.
    ask(PowerAction::Reboot);
    ask(PowerAction::ShutDown);
    wait_until(is_asked);
    wait_until(|| has_text(&app.dialog().unwrap(), "“web” Does Not Shut Down"));
    answer(&app, "force");
    wait_until(|| vm.status() == Status::Off);
    wait_a_moment();
    assert!(!is_asked());

    // A guest that listens is left alone.
    app.host.ignore_shut_down(false);
    app.vm_action("run").activate(None);
    wait_until(|| vm.status() == Status::Running && vm.busy().is_none());
    ask(PowerAction::Reboot);
    wait_a_moment();
    assert!(!is_asked());

    // The question goes away when the guest makes it after all.
    app.host.ignore_shut_down(true);
    ask(PowerAction::ShutDown);
    wait_until(is_asked);
    app.host.change_vm(&vm.id(), |vm| vm.state = VmState::Off);
    wait_until(|| !is_asked());
}

#[gtk::test]
fn shortcuts_do_not_reach_a_vm_behind_the_welcome_page() {
    let (app, _vm) = app_with_vm(VmState::Running, FakeProvider::full_capabilities());
    let has_vm = || app.view.imp().vm_actions.borrow().is_some();
    assert!(has_vm());
    app.view.imp().root.set_visible_child_name("first-run");
    assert!(!has_vm());
    app.view.imp().root.set_visible_child_name("library");
    assert!(has_vm());
}

#[gtk::test]
fn other_names_only_change_after_a_question() {
    let (app, vm) = app_with_vm(VmState::Off, FakeProvider::full_capabilities());
    let disk = |path: &str| VmFile {
        kind: VmFileKind::Disk("vda".into()),
        path: path.into(),
        size: None,
        keep: None,
        backing: None,
    };
    let rename = |name: &str| rename_dialog::rename(&app.view, &vm, name);
    let last = || app.host.renames().last().cloned().flatten();
    let is_done = |name: &str| vm.display_name() == name && vm.busy().is_none();
    let new = |name: &str, files: &[&str]| {
        let mut new = NewName::new(name);
        new.files = files.iter().map(|&file| file.into()).collect();
        Some(new)
    };
    let web = "/images/web.qcow2";

    // The disk has the name of the VM, so there is nothing to ask.
    let plan = DeletePlan {
        files: vec![disk("/images/web.qcow2")],
        snapshots: 0,
    };
    app.host.set_files(&vm.id(), plan);
    rename("mail 1");
    wait_until(|| is_done("mail 1") && vm.with(|vm| vm.name == "mail_1"));
    assert_eq!(last(), new("mail_1", &[]));

    // The disk still has the old one here, because nothing moves it.
    rename("mail 2");
    wait_until(|| app.dialog().is_some());
    wait_until(|| has_text(&app.dialog().unwrap(), "→ mail_2.qcow2"));
    answer(&app, "cancel");
    assert_eq!(vm.display_name(), "mail 1");
    rename("mail 2");
    wait_until(|| app.dialog().is_some());
    let dialog = || {
        let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
        let checks = check_buttons(dialog.upcast_ref());
        (dialog, checks)
    };
    // "Select All" is hidden for a single one.
    let (question, checks) = dialog();
    assert!(!checks[0].is_mapped() && !question.is_response_enabled("rename"));
    checks[1].set_active(true);
    assert!(question.is_response_enabled("rename"));
    assert_eq!(question.response_label("rename"), "_Rename It");
    answer(&app, "rename");
    wait_until(|| is_done("mail 2"));
    assert_eq!(last(), new("mail_2", &[web]));

    // Now the internal name is different.
    app.host
        .change_vm(&vm.id(), |vm| vm.title = Some("Other".into()));
    wait_until(|| is_done("Other"));
    let choose = |response: &str| {
        wait_until(|| app.dialog().is_some());
        answer(&app, response);
    };
    rename("Next");
    choose("keep");
    wait_until(|| is_done("Next"));
    assert_eq!(last(), None);
    assert_eq!(vm.with(|vm| vm.name.clone()), "mail_2");

    // Only the file, and not the internal name.
    rename("Again");
    wait_until(|| app.dialog().is_some());
    let (question, checks) = dialog();
    let [all, internal, file, dont_ask] = &checks[..] else {
        panic!("{} check buttons", checks.len());
    };
    all.set_active(true);
    assert!(internal.is_active() && file.is_active() && dont_ask.is_sensitive());
    assert_eq!(question.response_label("rename"), "_Rename Them");
    internal.set_active(false);
    assert!(all.is_inconsistent() && !all.is_active() && file.is_active());
    assert!(!dont_ask.is_sensitive());
    assert_eq!(question.response_label("rename"), "_Rename It");
    file.set_active(false);
    assert!(!all.is_inconsistent() && !question.is_response_enabled("rename"));
    file.set_active(true);
    answer(&app, "rename");
    wait_until(|| is_done("Again"));
    let only_file = NewName {
        name: "mail_2".into(),
        file_name: "Again".into(),
        files: vec![web.into()],
        keep: Vec::new(),
    };
    assert_eq!(last(), Some(only_file));

    settings::app()
        .set_string("rename-others", "always")
        .unwrap();
    rename("Last");
    wait_until(|| is_done("Last") && vm.with(|vm| vm.name == "Last"));
    assert_eq!(last(), new("Last", &[web]));
    settings::app().reset("rename-others");
}
