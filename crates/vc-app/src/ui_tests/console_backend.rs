// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Choosing between the console for SPICE and the one for libmks (Beta).

use std::sync::atomic::{AtomicUsize, Ordering};

use virtual_commando_console::ConsoleState;
use virtual_commando_core::ConsoleKind::{self, DBus, Spice};

use super::*;
use crate::console::VcConsolePage;
use crate::console::backend;
use crate::library::{Status, VcVm};

const HAS_LIBMKS: bool = cfg!(feature = "libmks");

fn open_vm(state: VmState, displays: &[ConsoleKind]) -> (App, VcVm, VmId) {
    open_vm_at("fake:///here", state, displays)
}

fn open_vm_at(uri: &str, state: VmState, displays: &[ConsoleKind]) -> (App, VcVm, VmId) {
    set_up();
    let capabilities = Capabilities {
        consoles: vec![Spice, DBus],
        ..FakeProvider::full_capabilities()
    };
    let app = App::at(uri, capabilities);
    let id = app.host.add_vm("web", state);
    let displays = displays.to_vec();
    app.host.change_vm(&id, move |vm| vm.displays = displays);
    app.start();
    app.view.open(app.vm(&id), true);
    settle();
    let vm = app.connection.vm(&id).expect("the VM");
    (app, vm, id)
}

fn console(app: &App) -> VcConsolePage {
    let page = app.view.current_tab().and_then(|tab| tab.vm_page());
    page.expect("the tab of a VM").console().clone()
}

fn prefer(name: &str) {
    settings::app().set_string(backend::SETTING, name).unwrap();
    settle();
}

/// What the console is for, by its class.
fn shown(app: &App) -> ConsoleKind {
    match console(app).screen().type_().name() {
        "VcMksConsole" => DBus,
        "VcSpiceConsole" => Spice,
        other => panic!("{other}"),
    }
}

/// Without libmks in the app, it always is SPICE.
fn fast() -> ConsoleKind {
    if HAS_LIBMKS { DBus } else { Spice }
}

#[gtk::test]
fn the_user_chooses_the_console() {
    let (app, vm, id) = open_vm(VmState::Running, &[Spice, DBus]);
    assert_eq!(shown(&app), Spice);
    let pixels = glib::Bytes::from_owned(vec![200; 64 * 48 * 4]);
    let format = gtk::gdk::MemoryFormat::R8g8b8a8;
    let picture = gtk::gdk::MemoryTexture::new(64, 48, format, &pixels, 64 * 4);
    console(&app).screen().show_picture(picture.upcast_ref());

    // At once, and the picture stays until there is a new one.
    prefer("libmks");
    assert_eq!(shown(&app), fast());
    assert_eq!(console(&app).screen().guest_size(), (64, 48));
    let choose = |kind| {
        app.host.change_vm(&id, move |vm| vm.console = kind);
        settle();
        shown(&app)
    };
    assert_eq!(choose(Some(Spice)), Spice);
    assert_eq!(choose(Some(DBus)), fast());
    prefer("spice");
    assert_eq!(shown(&app), fast());
    assert_eq!(choose(None), Spice);
    assert!(vm.with(|vm| vm.state.is_active()));
}

#[gtk::test]
fn a_vm_without_the_display_uses_the_other_one() {
    let (app, _, id) = open_vm(VmState::Running, &[Spice]);
    prefer("libmks");
    assert_eq!(shown(&app), Spice);
    assert!(!has_text(&console(&app), "Can't Show This Display"));
    app.host.change_vm(&id, |vm| vm.displays = vec![DBus]);
    prefer("spice");
    let is_missing = has_text(&console(&app), "Can't Show This Display");
    assert_eq!(is_missing, !HAS_LIBMKS);
    assert_eq!(shown(&app), fast());
}

#[gtk::test]
fn a_remote_vm_always_uses_spice() {
    let (app, vm, id) = open_vm_at("fake://host/", VmState::Off, &[Spice]);
    prefer("libmks");
    app.host.change_vm(&id, |vm| vm.console = Some(DBus));
    app.vm_action("run").activate(None);
    wait_until(|| vm.status() == Status::Running && vm.busy().is_none());
    assert_eq!(vm.with(|vm| vm.displays.clone()), [Spice]);
    app.host.change_vm(&id, |vm| vm.displays.push(DBus));
    settle();
    assert_eq!(shown(&app), Spice);
}

#[gtk::test]
fn a_vm_gets_the_display_when_it_starts() {
    let (app, vm, id) = open_vm(VmState::Off, &[Spice]);
    let displays = || vm.with(|vm| vm.displays.clone());
    let start = || {
        app.vm_action("run").activate(None);
        wait_until(|| vm.status() == Status::Running && vm.busy().is_none());
        settle();
    };
    let stop = |has_saved_state| {
        app.host.change_vm(&id, move |vm| {
            vm.state = VmState::Off;
            vm.has_saved_state = has_saved_state;
        });
        settle();
    };
    start();
    assert_eq!(displays(), [Spice]);
    prefer("libmks");
    assert_eq!(displays(), [Spice]);
    // The saved state does not fit to another display.
    stop(true);
    start();
    assert_eq!(displays(), [Spice]);
    stop(false);
    start();
    assert_eq!(displays().contains(&DBus), HAS_LIBMKS);
    assert_eq!(shown(&app), fast());
}

#[gtk::test]
fn the_preferences_only_offer_what_the_app_has() {
    set_up();
    let preferences = crate::preferences::VcPreferences::default();
    let imp = preferences.imp();
    let choices = || {
        (
            imp.backend_spice.is_active(),
            imp.backend_libmks.is_active(),
        )
    };
    assert_eq!(choices(), (true, false));
    assert_eq!(imp.backend_libmks_row.is_sensitive(), HAS_LIBMKS);
    prefer("libmks");
    assert_eq!(choices(), (!HAS_LIBMKS, HAS_LIBMKS));
    if HAS_LIBMKS {
        imp.backend_spice.set_active(true);
        assert_eq!(settings::app().string(backend::SETTING), "spice");
        imp.backend_libmks.set_active(true);
        assert_eq!(settings::app().string(backend::SETTING), "libmks");
        assert_eq!(choices(), (false, true));
    }
}

#[gtk::test]
fn a_display_that_hangs_up_can_be_opened_again() {
    let (app, vm, _) = open_vm(VmState::Running, &[DBus]);
    if !HAS_LIBMKS {
        return;
    }
    let count = Arc::new(AtomicUsize::new(0));
    let opened = Arc::clone(&count);
    app.host.set_display(Arc::new(move || {
        opened.fetch_add(1, Ordering::Relaxed);
        // The other end closes right away.
        let (ours, _) = std::os::unix::net::UnixStream::pair().unwrap();
        Box::pin(std::future::ready(Ok(ours.into())))
    }));
    app.run("win.close-tab");
    app.view.open(Node::Vm(vm), true);
    let console = console(&app);
    let is_lost = || {
        matches!(
            console.screen().state(),
            ConsoleState::Disconnected(Some(_))
        )
    };
    wait_until(is_lost);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    let banner = console.imp().banner.get();
    wait_until(|| banner.is_revealed());
    banner.emit_by_name::<()>("button-clicked", &[]);
    wait_until(|| count.load(Ordering::Relaxed) == 2 && is_lost());
}
