// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Console view, as far as it goes without a real screen.

use std::sync::atomic::{AtomicUsize, Ordering};

use virtual_commando_core::{ConsoleKind, PowerAction, VmSummary};

use super::*;
use crate::console::VcConsolePage;
use crate::console::devices::DeviceIcons;
use crate::library::{Status, VcVm, Work};
use crate::providers::{DeviceKind, QuickAction, StatusDevice};

fn open_vm(state: VmState) -> (App, VcVm, VmId) {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", state);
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

/// Lets the app connect to a screen that does not answer, and counts how often
/// it tries.
fn silent_display(app: &App) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let opened = Arc::clone(&count);
    app.host.set_display(Arc::new(move || {
        opened.fetch_add(1, Ordering::Relaxed);
        let (ours, _) = std::os::unix::net::UnixStream::pair().unwrap();
        Box::pin(std::future::ready(Ok(ours.into())))
    }));
    count
}

#[gtk::test]
fn a_vm_opens_on_its_console() {
    let (app, vm, id) = open_vm(VmState::Off);
    let page = app.view.current_tab().unwrap().vm_page().unwrap();
    assert_eq!(page.visible_view().as_deref(), Some("console"));
    let console = console(&app);
    let shows = |text: &str| has_text(&console, text);
    assert!(shows("Start"));
    assert!(shows("Start Paused"));
    assert!(!shows("Discard Saved State"));

    app.host.change_vm(&id, |vm| vm.has_saved_state = true);
    settle();
    assert!(shows("Restore"));
    assert!(shows("Discard Saved State"));

    app.vm_action("start-paused").activate(None);
    wait_until(|| vm.status() == Status::Paused && vm.busy().is_none());
    settle();
    assert!(shows("Resume"));
    assert!(!shows("Start Paused"));
    app.vm_action("run").activate(None);
    wait_until(|| vm.status() == Status::Running && vm.busy().is_none());
    settle();
    assert!(!shows("Resume"));
}

#[gtk::test]
fn the_console_shows_how_far_a_suspend_is() {
    let (app, vm, id) = open_vm(VmState::Running);
    let console = console(&app);
    let imp = console.imp();
    let bar = || imp.cover_bar.is_visible().then(|| imp.cover_bar.fraction());
    let has_spinner = || imp.cover.is_visible() && imp.cover_spinner.is_visible();

    let saving = vm.mark_busy_with(Work::Saving, "Suspending…".into());
    settle();
    assert!(has_text(&console, "Suspending…"));
    assert!(has_spinner() && bar().is_none(), "no numbers yet");
    app.host.set_save_progress(Some(0.5));
    wait_until(|| bar() == Some(0.5));
    assert!(!has_spinner());
    assert_eq!(imp.cover_bar.text().as_deref(), Some("50 %"));
    // libvirt pauses it, and has no numbers at the end.
    app.host.change_vm(&id, |vm| vm.state = VmState::Paused);
    app.host.set_save_progress(None);
    wait_until(|| vm.status() == Status::Paused);
    settle();
    assert_eq!(bar(), Some(0.5));
    assert!(!has_text(&console, "Resume"));
    app.host.change_vm(&id, |vm| {
        vm.state = VmState::Off;
        vm.has_saved_state = true;
    });
    drop(saving);
    wait_until(|| has_text(&console, "Restore"));
    assert_eq!(bar(), None);

    // There are never any for that.
    app.host.set_save_progress(Some(0.5));
    let restoring = vm.mark_busy_with(Work::Restoring, "Restoring…".into());
    app.host.change_vm(&id, |vm| vm.state = VmState::Paused);
    wait_until(|| vm.status() == Status::Paused);
    settle();
    assert!(has_spinner() && bar().is_none());
    assert!(has_text(&console, "Restoring…") && !has_text(&console, "Resume"));
    drop(restoring);

    // The next time starts from the beginning.
    app.host.set_save_progress(None);
    let saving = vm.mark_busy_with(Work::Saving, "Suspending…".into());
    settle();
    assert!(has_spinner() && bar().is_none());
    drop(saving);

    // A snapshot has a bar from the start, even if nobody knows how far it is.
    app.host.change_vm(&id, |vm| vm.state = VmState::Running);
    wait_until(|| vm.status() == Status::Running);
    let taking = vm.mark_busy_with(Work::Snapshot, "Taking a snapshot…".into());
    settle();
    assert!(has_text(&console, "Taking a snapshot…"));
    assert!(bar().is_some() && !has_spinner());
    assert_eq!(imp.cover_bar.text().as_deref(), Some(""));
    app.host.set_save_progress(Some(0.3));
    wait_until(|| imp.cover_bar.text().as_deref() == Some("30 %"));
    assert_eq!(bar(), Some(0.3));
    drop(taking);
    wait_until(|| bar().is_none());

    // The guest goes on while one is deleted, and so does its screen.
    let _deleting = vm.mark_busy_with(Work::DeletingSnapshot, "Deleting…".into());
    settle();
    assert!(!has_text(&console, "Deleting…"));
}

#[gtk::test]
fn a_paused_screen_is_gray() {
    let (app, _, id) = open_vm(VmState::Running);
    let console = console(&app);
    let is_gray = || {
        let is_gray = console.screen().has_css_class("paused");
        let cover = &console.imp().cover;
        assert_eq!(is_gray, cover.is_visible() && cover.has_css_class("dim"));
        is_gray
    };
    assert!(!is_gray());
    app.host.change_vm(&id, |vm| vm.state = VmState::Paused);
    settle();
    assert!(is_gray());
    app.host.change_vm(&id, |vm| vm.state = VmState::Running);
    settle();
    assert!(!is_gray());
}

fn picture() -> gtk::gdk::Texture {
    let bytes = glib::Bytes::from_owned(vec![200_u8; 64 * 48 * 4]);
    let format = gtk::gdk::MemoryFormat::R8g8b8x8;
    gtk::gdk::MemoryTexture::new(64, 48, format, &bytes, 64 * 4).upcast()
}

#[gtk::test]
fn a_suspended_vm_keeps_its_picture_after_a_restart() {
    let suspend = |vm: &mut VmSummary| {
        vm.state = VmState::Off;
        vm.run = None;
        vm.has_saved_state = true;
    };
    let (app, vm, id) = open_vm(VmState::Running);
    let screen = console(&app).screen().clone();
    screen.show_picture(&picture());
    console(&app)
        .imp()
        .run
        .replace(vm.with(|vm| vm.run.clone()));
    app.host.change_vm(&id, suspend);
    settle();
    assert!(vm.last_picture().is_some());
    drop((app, vm, screen));

    // Only what is on the disk is left.
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Off);
    app.host.change_vm(&id, suspend);
    app.start();
    app.view.open(app.vm(&id), true);
    let vm = app.connection.vm(&id).expect("the VM");
    let size = || console(&app).screen().guest_size();
    wait_until(|| size() == (64, 48));

    settings::app()
        .set_boolean("ask-discard-saved-state", false)
        .unwrap();
    app.vm_action("discard-saved-state").activate(None);
    wait_until(|| vm.status() == Status::Off && vm.busy().is_none());
    settle();
    assert_eq!(size(), (0, 0));
    assert!(vm.last_picture().is_none());
    app.run("win.close-tab");
    app.host.change_vm(&id, suspend);
    app.view.open(Node::Vm(vm.clone()), true);
    settle();
    assert!(
        glib::MainContext::default()
            .block_on(vm.load_picture())
            .is_none()
    );
}

#[gtk::test]
fn a_saved_state_that_is_gone_takes_its_picture_along() {
    let (app, vm, id) = open_vm(VmState::Running);
    let console = draw(&app, &vm);
    app.host.change_vm(&id, |vm| {
        vm.state = VmState::Off;
        vm.run = None;
        vm.has_saved_state = true;
    });
    settle();
    assert_eq!(console.screen().guest_size(), (64, 48));
    assert!(app.vm_action("discard-saved-state").is_enabled());

    // Another program discards it.
    app.host.change_vm(&id, |vm| vm.has_saved_state = false);
    settle();
    assert_eq!(console.screen().guest_size(), (0, 0));
    assert!(vm.last_picture().is_none());
    assert!(!app.vm_action("discard-saved-state").is_enabled());
    assert!(has_text(&console, "Start") && !has_text(&console, "Restore"));
}

#[gtk::test]
fn the_last_picture_outlives_its_tab() {
    let (app, vm, id) = open_vm(VmState::Running);
    let run = |vm: &VcVm| vm.with(|vm| vm.run.clone());
    let first = console(&app);
    first.imp().run.replace(run(&vm));
    first.screen().show_picture(&picture());
    app.host.change_vm(&id, |vm| {
        vm.state = VmState::Off;
        vm.run = None;
        vm.has_saved_state = true;
    });
    settle();
    app.run("win.close-tab");
    settle();
    app.view.open(Node::Vm(vm.clone()), true);
    settle();
    let second = console(&app);
    assert_ne!(first, second);
    assert_eq!(second.screen().guest_size(), (64, 48));

    // It ran again without a tab, so nobody knows what it shows.
    app.run("win.close-tab");
    app.host.change_vm(&id, |vm| {
        vm.state = VmState::Running;
        vm.run = Some("2".into());
    });
    settle();
    assert!(vm.last_picture().is_none());
}

/// Shows a picture on its screen, as if the VM had drawn it in this run.
fn draw(app: &App, vm: &VcVm) -> VcConsolePage {
    let console = console(app);
    console.imp().run.replace(vm.with(|vm| vm.run.clone()));
    console.screen().show_picture(&picture());
    console
}

#[gtk::test]
fn the_screen_of_a_vm_that_is_off_is_black() {
    let (app, vm, id) = open_vm(VmState::Running);
    let start = |run: &str| {
        app.host.change_vm(&id, |vm| {
            vm.state = VmState::Running;
            vm.run = Some(run.into());
        });
        settle();
    };
    let stop = |state: VmState| {
        app.host.change_vm(&id, |vm| {
            vm.state = state;
            vm.run = None;
        });
        settle();
    };
    let size = |console: &VcConsolePage| console.screen().guest_size();

    let page = draw(&app, &vm);
    stop(VmState::Off);
    assert_eq!(size(&page), (0, 0));
    assert!(vm.last_picture().is_none());

    // The VM turns off after its tab is closed.
    start("2");
    draw(&app, &vm);
    app.run("win.close-tab");
    settle();
    assert!(vm.last_picture().is_some());
    stop(VmState::Off);
    assert!(vm.last_picture().is_none());
    app.view.open(Node::Vm(vm.clone()), true);
    settle();
    assert_eq!(size(&console(&app)), (0, 0));

    // The picture of a crash can show what went wrong.
    start("3");
    let page = draw(&app, &vm);
    stop(VmState::Crashed);
    assert_eq!(size(&page), (64, 48));
    app.run("win.close-tab");
    settle();
    app.view.open(Node::Vm(vm.clone()), true);
    settle();
    assert_eq!(size(&console(&app)), (64, 48));
}

#[gtk::test]
fn the_sysrq_entries_explain_themselves() {
    let (app, _, _) = open_vm(VmState::Running);
    let button = console(&app).imp().header_keys.clone();
    button.popup();
    settle();
    fn explained(widget: &gtk::Widget) -> usize {
        let mut count = usize::from(widget.tooltip_text().is_some());
        let mut child = widget.first_child();
        while let Some(widget) = child {
            count += explained(&widget);
            child = widget.next_sibling();
        }
        count
    }
    let popover = button.popover().expect("the menu");
    assert_eq!(explained(popover.upcast_ref()), 6);
    button.popdown();
}

/// A menu reads its devices again when it opens, which can change them.
#[gtk::test]
fn a_device_menu_stays_open_when_its_devices_change() {
    let (_app, vm, _) = open_vm(VmState::Running);
    let place = gtk::Box::default();
    let window = gtk::Window::builder().child(&place).build();
    window.present();
    let icons = DeviceIcons::default();
    let show = |is_on: bool| {
        let device = |kind, id: &str, is_on, action| StatusDevice {
            kind,
            id: id.into(),
            title: id.into(),
            summary: String::new(),
            is_on,
            activity: None,
            page: String::new(),
            action,
        };
        let action = if is_on {
            QuickAction::Unplug
        } else {
            QuickAction::PlugIn
        };
        let devices = vec![
            device(DeviceKind::Disk, "vda", true, None),
            device(DeviceKind::Network, "card", is_on, Some(action)),
        ];
        icons.update(&place, &vm, devices);
        settle();
        let button = place.last_child().and_downcast::<gtk::MenuButton>();
        button.expect("the network")
    };
    let is_open = |button: &gtk::MenuButton| button.popover().unwrap().is_visible();
    assert!(!is_open(&show(true)));
    assert!(!is_open(&show(false)));
    let button = show(true);
    button.popup();
    wait_until(|| is_open(&button));
    let button = show(false);
    wait_until(|| is_open(&button));
    assert!(texts(&button.popover().unwrap()).contains(&"Connect".to_owned()));
    window.destroy();
}

#[gtk::test]
fn starting_with_a_new_nvram_asks_every_time() {
    let (app, vm, id) = open_vm(VmState::Off);
    let action = || app.vm_action("start-with-new-nvram");
    assert!(!action().is_enabled(), "it has no NVRAM");
    app.host.change_vm(&id, |vm| vm.has_nvram = true);
    settle();
    action().activate(None);
    settle();
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>();
    let dialog = dialog.expect("the question");
    dialog.emit_by_name_with_details::<()>("response", glib::Quark::from_str("go"), &[&"go"]);
    dialog.force_close();
    wait_until(|| vm.status() == Status::Running);
}

#[gtk::test]
fn it_says_why_there_is_no_screen() {
    let (app, _, id) = open_vm(VmState::Running);
    let console = console(&app);
    let show = |displays: Vec<ConsoleKind>| {
        app.host.change_vm(&id, |vm| vm.displays = displays);
        settle();
        texts(&console)
    };
    let has = |texts: &[String], text: &str| texts.iter().any(|other| other == text);
    let found = show(Vec::new());
    assert!(has(&found, "No Screen"), "{found:?}");
    assert!(has(&found, "Open Settings"), "{found:?}");
    let found = show(vec![ConsoleKind::Vnc]);
    assert!(has(&found, "Can't Show This Display"), "{found:?}");
    let found = show(vec![ConsoleKind::Vnc, ConsoleKind::Spice]);
    assert!(!has(&found, "Can't Show This Display"), "{found:?}");

    // As on Ubuntu without the package.
    app.host.set_capabilities(Capabilities {
        consoles: vec![ConsoleKind::Vnc],
        ..FakeProvider::full_capabilities()
    });
    app.host.change_vm(&id, |vm| vm.state = VmState::Off);
    settle();
    let found = texts(&console);
    assert!(has(&found, "SPICE Is Missing"), "{found:?}");
}

#[gtk::test]
fn a_lost_screen_can_be_opened_again() {
    let (app, _, id) = open_vm(VmState::Off);
    let console = console(&app);
    let count = silent_display(&app);
    let is_lost = || has_text(&console, "Reconnect");
    app.vm_action("run").activate(None);
    wait_until(is_lost);
    let tries = count.load(Ordering::Relaxed);
    assert!(tries > 0);

    // The VM was off for a moment, but there was no time to see that.
    app.host.change_vm(&id, |vm| vm.run = Some("2".into()));
    wait_until(|| count.load(Ordering::Relaxed) > tries);
    wait_until(is_lost);

    app.host.change_vm(&id, |vm| vm.state = VmState::Off);
    wait_until(|| !is_lost());
}

#[gtk::test]
fn fullscreen_leaves_only_the_console() {
    let (app, vm, _) = open_vm(VmState::Running);
    let imp = app.view.imp();
    let console = console(&app);
    let toolbar = || console.is_fullscreen() && has_text(&console, "web");
    let check = |is_fullscreen: bool| {
        settle();
        assert_eq!(app.view.is_fullscreen(), is_fullscreen);
        assert_eq!(console.is_fullscreen(), is_fullscreen);
        assert_eq!(imp.content.reveals_top_bars(), !is_fullscreen);
        assert_eq!(imp.split_view.shows_sidebar(), !is_fullscreen);
    };
    check(false);
    app.run("win.fullscreen");
    check(true);
    wait_until(toolbar);
    app.run("win.fullscreen");
    check(false);

    // Everything else needs the rest of the window.
    app.run("win.fullscreen");
    app.run("win.show-details");
    check(false);
    app.run("win.fullscreen");
    check(true);
    let page = app.view.current_tab().unwrap().vm_page().unwrap();
    assert_eq!(page.visible_view().as_deref(), Some("console"));
    app.run("win.home");
    check(false);
    assert!(!app.is_enabled("fullscreen"));

    app.view.open(Node::Vm(vm), true);
    app.run("win.fullscreen");
    app.run("win.close-tab");
    settle();
    assert!(!app.view.is_fullscreen());
    assert!(imp.content.reveals_top_bars());
}

#[gtk::test]
fn the_buttons_move_on_a_narrow_window() {
    let (app, _, _) = open_vm(VmState::Running);
    let console = console(&app);
    let bar = app.view.imp().header.get();
    let header = || console.imp().header.clone();
    assert!(header().is_ancestor(&bar));
    app.window.set_default_size(420, 600);
    wait_until(|| app.view.imp().split_view.is_collapsed());
    settle();
    assert!(header().is_ancestor(&console));
    app.window.set_default_size(1200, 700);
    wait_until(|| !app.view.imp().split_view.is_collapsed());
    settle();
    assert!(header().is_ancestor(&bar));
}

#[gtk::test]
fn one_way_to_release_the_input_stays() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let preferences = VcPreferences::default();
    preferences.present(Some(&app.view));
    let imp = preferences.imp();
    let settings = crate::console::capture_settings;
    assert!(imp.mouse_lock_clear.is_visible());
    imp.mouse_lock_clear.emit_clicked();
    assert_eq!(settings().mouse_lock, None);
    assert!(!imp.mouse_lock_clear.is_visible());

    // Nothing there can turn it off, and an empty setting does not either.
    let key = "console-toggle-shortcut";
    assert!(!imp.capture_reset.is_visible());
    settings::app().set_string(key, "<Control>k").unwrap();
    assert_eq!(settings().capture.to_string(), "<Control>k");
    imp.capture_reset.emit_clicked();
    assert_eq!(settings().capture.to_string(), "<Control><Alt>");
    settings::app().set_string(key, "").unwrap();
    assert_eq!(settings().capture.to_string(), "<Control><Alt>");
    preferences.force_close();
}

#[gtk::test]
fn starting_paused_needs_a_host_that_can_do_it() {
    let (app, _, _) = open_vm(VmState::Off);
    // The host cannot do it, so it must not be there at all.
    let mut capabilities = FakeProvider::full_capabilities();
    capabilities
        .power
        .retain(|action| *action != PowerAction::StartPaused);
    app.host.set_capabilities(capabilities);
    app.host.lose_connection();
    wait_until(|| app.connection.state() == ConnectionState::Lost);
    wait_until(|| app.connection.state() == ConnectionState::Connected);
    settle();
    assert!(has_text(&console(&app), "Start"));
    assert!(!has_text(&console(&app), "Start Paused"));
}

/// GTK crashes if a label that the pointer goes to is removed on the way, and
/// both signals can come then.
#[gtk::test]
fn the_hint_stays_until_gtk_is_done_with_the_pointer() {
    let (app, _, _) = open_vm(VmState::Running);
    let console = console(&app);
    for signal in ["notify::has-focus", "grab-changed"] {
        let old = console.imp().hint.last_child().expect("a label");
        match signal.strip_prefix("notify::") {
            Some(property) => console.screen().notify(property),
            None => console.screen().emit_by_name::<()>(signal, &[]),
        }
        assert!(old.parent().is_some(), "{signal} removed it at once");
        settle();
        assert!(old.parent().is_none(), "{signal} did not update the hint");
    }
}
