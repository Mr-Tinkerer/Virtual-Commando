// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the user can do with a VM.

use virtual_commando_core::PowerAction;

use super::*;
use crate::library::{Status, VcVm};
use crate::vm_actions;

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

fn answer(app: &App, response: &str) {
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

/// The labels in a menu, with those of its sections.
fn entries(menu: &impl IsA<gio::MenuModel>) -> Vec<String> {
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
    let primary = page.vm_page().unwrap().imp().primary.clone();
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
    assert_eq!(menu(false)[..2], ["Open in New Tab", "Start"]);
    assert_eq!(menu(true)[0], "Start");
    app.host.change_vm(&vm.id(), |vm| vm.has_saved_state = true);
    wait_until(|| vm.status() == Status::Suspended);
    assert_eq!(menu(true)[..2], ["Restore", "Discard Saved State"]);
}
