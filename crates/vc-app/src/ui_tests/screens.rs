// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The screens of VMs on the cards of Home.

use virtual_commando_core::{PowerAction, Screenshot};

use super::*;
use crate::library::Status;

/// A screen that is as wide as given, so that the tests can tell them apart.
pub fn screenshot(width: u32) -> Screenshot {
    Screenshot::Rgb {
        width,
        height: 10,
        pixels: vec![90; width as usize * 30],
    }
}

/// With one VM, whose card is on the screen.
fn app_with_vm(name: &str, state: VmState) -> (App, VcVm, VmId) {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm(name, state);
    app.host.set_screenshot(&id, screenshot(20));
    app.start();
    let vm = app.connection.vm(&id).expect("the VM");
    (app, vm, id)
}

/// The width of the screen on the card of the only VM, or `None` if it shows
/// the tile.
fn shown(app: &App) -> Option<i32> {
    let card = cards(app.view.upcast_ref()).remove(0);
    let imp = card.imp();
    let has_screen = imp.screen.is_visible();
    assert_eq!(imp.tile.is_visible(), !has_screen);
    assert_eq!(imp.small_tile.is_visible(), has_screen);
    let picture = imp.screen.paintable();
    picture
        .filter(|_| has_screen)
        .map(|picture| picture.intrinsic_width())
}

fn change(app: &App, id: &VmId, state: VmState, is_saved: bool) {
    app.host.change_vm(id, |vm| {
        vm.state = state;
        vm.has_saved_state = is_saved;
    });
    settle();
}

#[gtk::test]
fn the_card_of_a_running_vm_shows_its_screen() {
    let (app, vm, id) = app_with_vm("screen-running", VmState::Running);
    wait_until(|| shown(&app) == Some(20));
    app.host.set_screenshot(&id, screenshot(30));
    vm.read_screen();
    wait_until(|| shown(&app) == Some(30));
    // Two at once are one.
    let before = app.host.screenshot_requests(&id);
    vm.read_screen();
    vm.read_screen();
    settle();
    assert_eq!(app.host.screenshot_requests(&id), before + 1);

    // The context menu still finds the VM.
    let card = cards(app.view.upcast_ref()).remove(0);
    assert!(card.imp().small_tile.vm().is_some_and(|shown| shown == vm));
}

#[gtk::test]
fn a_paused_vm_is_only_looked_at_once() {
    // Already before the app started.
    let (app, vm, id) = app_with_vm("screen-paused", VmState::Paused);
    wait_until(|| shown(&app) == Some(20));
    vm.read_screen();
    settle();
    assert_eq!(app.host.screenshot_requests(&id), 1);

    change(&app, &id, VmState::Running, false);
    wait_until(|| app.host.screenshot_requests(&id) == 2);
    app.host.set_screenshot(&id, screenshot(30));
    change(&app, &id, VmState::Paused, false);
    wait_until(|| shown(&app) == Some(30));
    let requests = app.host.screenshot_requests(&id);
    vm.read_screen();
    settle();
    assert_eq!(app.host.screenshot_requests(&id), requests);
}

#[gtk::test]
fn the_last_screen_is_still_there_after_a_restart() {
    for (name, is_saved) in [("screen-off", false), ("screen-saved", true)] {
        let (app, _, id) = app_with_vm(name, VmState::Running);
        wait_until(|| shown(&app) == Some(20));
        change(&app, &id, VmState::Off, is_saved);
        assert_eq!(shown(&app), Some(20));
        drop(app);

        let app = App::new(FakeProvider::full_capabilities());
        let id = app.host.add_vm(name, VmState::Off);
        app.host.change_vm(&id, |vm| vm.has_saved_state = is_saved);
        app.start();
        wait_until(|| shown(&app) == Some(20));
        assert_eq!(app.host.screenshot_requests(&id), 0);

        // A start replaces it.
        app.host.set_screenshot(&id, screenshot(30));
        change(&app, &id, VmState::Running, false);
        wait_until(|| shown(&app) == Some(30));
        change(&app, &id, VmState::Off, false);

        // It goes away with the VM.
        app.host.remove_vm(&id);
        settle();
        app.host.add_vm(name, VmState::Off);
        settle();
        let vm = app.connection.vm(&id).expect("the VM");
        vm.read_screen();
        // The files are read in order, so this is later.
        glib::MainContext::default().block_on(vm.load_picture());
        settle();
        assert_eq!(shown(&app), None);
    }
}

#[gtk::test]
fn suspending_looks_at_the_screen_first() {
    let (app, vm, id) = app_with_vm("screen-suspend", VmState::Running);
    wait_until(|| shown(&app) == Some(20));
    app.host.set_screenshot(&id, screenshot(30));
    // Nobody looks at the card.
    app.view.open(Node::Vm(vm.clone()), true);
    settle();
    let saved = crate::vm_actions::power(&app.view, &vm, PowerAction::Save);
    assert!(glib::MainContext::default().block_on(saved));
    wait_until(|| vm.status() == Status::Suspended);
    let width = |picture: Option<gtk::gdk::Texture>| picture.map(|picture| picture.width());
    assert_eq!(width(vm.screen()), Some(30));
    // For the console too.
    assert_eq!(width(vm.last_picture()), Some(30));
}

#[gtk::test]
fn a_vm_without_a_screen_shows_its_icon() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("screen-none", VmState::Running);
    app.start();
    wait_until(|| app.host.screenshot_requests(&id) > 0);
    settle();
    assert_eq!(shown(&app), None);

    // The screen of an older run is not that of this one.
    app.host.set_screenshot(&id, screenshot(20));
    let vm = app.connection.vm(&id).expect("the VM");
    vm.read_screen();
    wait_until(|| shown(&app) == Some(20));
    change(&app, &id, VmState::Off, false);
    app.host
        .set_screenshot(&id, Screenshot::Png(b"broken".to_vec()));
    app.host.change_vm(&id, |vm| {
        vm.state = VmState::Running;
        vm.run = Some("2".into());
    });
    settle();
    wait_until(|| shown(&app).is_none());
}
