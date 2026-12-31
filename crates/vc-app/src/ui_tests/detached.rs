// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Tabs in windows of their own. Drags can't be made up here, so the tests
//! call what libadwaita calls after one.

use std::cell::Cell;

use super::vm_actions::entries;
use super::*;
use crate::library::Status;
use crate::tab::VcTab;

fn app_with_vms() -> (App, VmId, VmId) {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let web = app.host.add_vm("web", VmState::Running);
    let mail = app.host.add_vm("mail", VmState::Off);
    app.start();
    for id in [&web, &mail] {
        app.view.open(app.vm(id), true);
    }
    settle();
    (app, web, mail)
}

fn titles(view: &VcMainView) -> Vec<String> {
    view.tabs().iter().map(|(_, tab)| tab.title()).collect()
}

fn page(view: &VcMainView, title: &str) -> adw::TabPage {
    let mut tabs = view.tabs().into_iter();
    let found = tabs.find(|(_, tab)| tab.title() == title);
    found.unwrap_or_else(|| panic!("no tab {title}")).0
}

/// What the menu of a tab does: first it opens for the tab.
fn choose(view: &VcMainView, title: &str, action: &str) {
    let page = page(view, title);
    let tab_view = view.imp().tab_view.get();
    tab_view.emit_by_name::<()>("setup-menu", &[&Some(&page)]);
    let tab_bar = view.imp().tab_bar.get();
    tab_bar.activate_action(action, None).unwrap();
    tab_view.emit_by_name::<()>("setup-menu", &[&None::<adw::TabPage>]);
    settle();
}

/// The views next to the main one.
fn detached(app: &App) -> Vec<VcMainView> {
    app.view.views().split_off(1)
}

fn saved_tabs() -> Vec<String> {
    let tabs = settings::app().strv("open-tabs");
    tabs.iter().map(|tab| tab.to_string()).collect()
}

#[gtk::test]
fn the_menu_of_a_tab_is_about_its_vm() {
    let (app, web, _) = app_with_vms();
    let tab_view = app.view.imp().tab_view.get();
    let labels = |title: &str| {
        let page = page(&app.view, title);
        tab_view.emit_by_name::<()>("setup-menu", &[&Some(&page)]);
        let labels = entries(&tab_view.menu_model().unwrap());
        tab_view.emit_by_name::<()>("setup-menu", &[&None::<adw::TabPage>]);
        labels
    };
    let of_vm = [
        "Power",
        "Settings",
        "Snapshots",
        "Detach Tab",
        "Close Tab",
        "Close Others",
        "Close All",
    ];
    assert_eq!(labels("web"), of_vm);
    let vm = app.connection.vm(&web).unwrap();
    let menu = gio::Menu::new();
    crate::vm_actions::fill_tab_menu(&menu, &vm);
    let power = entries(&menu.item_link(0, "submenu").unwrap());
    assert_eq!(power[..3], ["Pause", "Shut Down", "Reboot"]);
    assert_eq!(labels("Home"), of_vm[3..]);
    assert_eq!(labels("mail"), of_vm);

    // It is not the one in front.
    assert_eq!(app.tabs(), ["Home", "web", "mail*"]);
    choose(&app.view, "web", "tab-vm.pause");
    wait_until(|| vm.status() == Status::Paused);
    assert_eq!(app.tabs(), ["Home", "web", "mail*"]);

    choose(&app.view, "web", "tab-vm.snapshots");
    assert_eq!(app.tabs(), ["Home", "web*", "mail"]);
    let vm_page = app.view.current_tab().unwrap().vm_page().unwrap();
    assert_eq!(vm_page.visible_view().as_deref(), Some("snapshots"));

    // Apply & Reboot does this.
    app.view.open(Node::Home, true);
    app.view.open_vm_at(&vm, "console");
    assert_eq!(app.tabs(), ["Home", "web*", "mail"]);
    assert_eq!(vm_page.visible_view().as_deref(), Some("console"));
}

#[gtk::test]
fn the_other_tabs_or_all_close_at_once() {
    let (app, web, mail) = app_with_vms();
    app.view.open(Node::Logs, true);
    let is_enabled = |title: &str, action: &str| {
        let page = page(&app.view, title);
        let tab_view = app.view.imp().tab_view.get();
        tab_view.emit_by_name::<()>("setup-menu", &[&Some(&page)]);
        app.view.imp().tab_actions.is_action_enabled(action)
    };
    // Home always stays.
    choose(&app.view, "web", "tab.close-others");
    assert_eq!(app.tabs(), ["Home", "web*"]);
    assert!(!is_enabled("web", "close-others") && is_enabled("web", "close-all"));
    assert!(is_enabled("Home", "close-others") && !is_enabled("Home", "close"));
    choose(&app.view, "Home", "tab.close-all");
    assert_eq!(app.tabs(), ["Home*"]);
    assert!(!is_enabled("Home", "close-others") && !is_enabled("Home", "close-all"));

    // Notes that are not saved still ask, one after the other.
    let mut notes = Vec::new();
    for id in [&web, &mail] {
        app.view.open(app.vm(id), true);
        app.run("win.show-details");
        let group = app.view.current_tab().unwrap().vm_page().unwrap().notes();
        group.imp().edit.emit_clicked();
        group.imp().text.buffer().set_text("My own");
        notes.push(group);
    }
    app.view.open(Node::Logs, true);
    choose(&app.view, "Home", "tab.close-all");
    assert_eq!(app.tabs(), ["Home", "web*", "mail"]);
    let answer = |answer: &str| {
        let dialog = app.dialog().and_downcast::<adw::AlertDialog>();
        let dialog = dialog.expect("a question");
        dialog.emit_by_name::<()>("response", &[&answer]);
        dialog.force_close();
        settle();
    };
    answer("discard");
    assert_eq!(app.tabs(), ["Home", "mail*"]);
    answer("cancel");
    assert_eq!(app.tabs(), ["Home", "mail*"]);
    assert!(notes[1].has_changes() && app.dialog().is_none());
}

#[gtk::test]
fn a_tab_moves_to_its_own_window_and_back() {
    let (app, web, mail) = app_with_vms();
    let (_, tab) = app.view.tabs().remove(1);
    assert_eq!(tab.title(), "web");
    let saved = saved_tabs();
    assert_eq!(saved.len(), 2);

    // The tab of the menu, not the one in front.
    choose(&app.view, "web", "tab.detach");
    assert_eq!(app.tabs(), ["Home", "mail*"]);
    let [view] = detached(&app).try_into().unwrap();
    assert_eq!(view.current_tab(), Some(tab.clone()), "it is the same one");
    let window = view.window().unwrap();
    assert_ne!(window, app.window);
    let title = window.title().unwrap();
    assert_eq!(title, "web – Virtual Commando");
    wait_until(|| tab.is_mapped());
    // The header went along, and the VM can be used.
    let bar = view.imp().header.get();
    let start = tab.start_widget().unwrap();
    assert!(start.is_ancestor(&bar) && start.is_mapped());
    let actions = view.imp().vm_actions.borrow().clone().unwrap();
    assert_eq!(actions.0, app.connection.vm(&web).unwrap());
    // No tab is forgotten.
    let mut now = saved_tabs();
    now.sort();
    let mut before = saved;
    before.sort();
    assert_eq!(now, before);

    // One VM never has two tabs.
    let opened = app.view.open(app.vm(&web), false);
    assert_eq!(opened, view);
    settle();
    assert_eq!(app.tabs(), ["Home", "mail*"]);
    assert_eq!(app.row(), Some(app.vm(&mail).key()));
    assert_eq!(view.open(app.vm(&mail), true), app.view);

    gtk::prelude::WidgetExt::activate_action(&view, "win.attach-tab", None).unwrap();
    settle();
    assert_eq!(app.tabs(), ["Home", "mail", "web*"]);
    assert_eq!(app.view.current_tab(), Some(tab));
    assert!(detached(&app).is_empty());
    assert!(window.application().is_none(), "the empty window closed");
}

#[gtk::test]
fn a_dropped_tab_gets_a_window() {
    let (app, ..) = app_with_vms();
    let tab_view = app.view.imp().tab_view.get();
    let new = tab_view.emit_by_name::<Option<adw::TabView>>("create-window", &[]);
    let [view] = detached(&app).try_into().unwrap();
    let new = new.unwrap();
    // libadwaita's handlers lend it, while the value here takes it.
    std::mem::forget(new.clone());
    assert_eq!(new, view.imp().tab_view.get());
    tab_view.transfer_page(&page(&app.view, "web"), &new, 0);
    // A second one joins it.
    tab_view.transfer_page(&page(&app.view, "mail"), &new, 1);
    settle();
    assert_eq!(app.tabs(), ["Home*"]);
    assert_eq!(titles(&view), ["web", "mail"]);
    choose(&view, "mail", "tab.detach");
    assert_eq!(detached(&app).len(), 2);
    assert_eq!(titles(&view), ["web"]);
    // It would only change windows.
    choose_is_off(&view, "web", "detach");
    choose_is_off(&app.view, "Home", "detach");
}

fn choose_is_off(view: &VcMainView, title: &str, action: &str) {
    let page = page(view, title);
    let tab_view = view.imp().tab_view.get();
    tab_view.emit_by_name::<()>("setup-menu", &[&Some(&page)]);
    let before = view.views().len();
    let _ = view
        .imp()
        .tab_bar
        .activate_action(&format!("tab.{action}"), None);
    settle();
    assert_eq!(view.views().len(), before);
    assert!(titles(view).contains(&title.to_owned()));
}

#[gtk::test]
fn a_detached_tab_closes_with_its_window_or_its_vm() {
    let (app, web, mail) = app_with_vms();
    choose(&app.view, "web", "tab.detach");
    choose(&app.view, "mail", "tab.detach");
    let [first, second] = detached(&app).try_into().unwrap();
    let left: [glib::WeakRef<VcTab>; 2] =
        [&first, &second].map(|view| view.current_tab().unwrap().downgrade());

    first.window().unwrap().close();
    settle();
    assert_eq!(detached(&app), std::slice::from_ref(&second));
    assert_eq!(saved_tabs(), [app.vm(&mail).key()]);
    // Its console must not stay connected.
    drop(first);
    settle();
    wait_until(|| left[0].upgrade().is_none());

    app.host.remove_vm(&mail);
    settle();
    assert!(detached(&app).is_empty());
    wait_until(|| has_text(&app.view, "mail no longer exists"));
    drop(second);
    wait_until(|| left[1].upgrade().is_none());

    app.view.open(app.vm(&web), true);
    assert_eq!(app.tabs(), ["Home", "web*"]);
}

#[gtk::test]
fn the_main_window_takes_the_others_along() {
    let (app, web, mail) = app_with_vms();
    choose(&app.view, "web", "tab.detach");
    let window = detached(&app)[0].window().unwrap();
    app.window.close();
    settle();
    assert!(window.application().is_none());
    // They come back next time.
    assert_eq!(saved_tabs(), [app.vm(&mail).key(), app.vm(&web).key()]);
}

/// Like the settings of a VM with changes. Counts how often it had to ask.
fn dialog_with_changes(view: &VcMainView) -> (adw::Dialog, Rc<Cell<u32>>) {
    let dialog = adw::Dialog::builder().can_close(false).build();
    let asked = Rc::new(Cell::new(0));
    let count = Rc::clone(&asked);
    dialog.connect_close_attempt(move |dialog| {
        count.set(count.get() + 1);
        adw::AlertDialog::new(Some("Apply Changes?"), None).present(Some(dialog));
    });
    dialog.present(Some(view));
    settle();
    (dialog, asked)
}

#[gtk::test]
fn the_main_window_waits_for_changes_in_the_others() {
    let (app, ..) = app_with_vms();
    choose(&app.view, "web", "tab.detach");
    let [view] = detached(&app).try_into().unwrap();
    let window = view.window().unwrap();
    let is_open = || app.window.application().is_some() && window.application().is_some();
    let (dialog, asked) = dialog_with_changes(&view);

    app.window.close();
    settle();
    assert!(is_open());
    assert_eq!(asked.get(), 1);
    // The question is still there.
    for window in [&app.window, &window] {
        window.close();
        settle();
    }
    assert!(is_open());
    assert_eq!(asked.get(), 1);

    // Nothing gets lost any more.
    dialog.force_close();
    settle();
    let own_window = window.downcast_ref::<adw::ApplicationWindow>().unwrap();
    let question = own_window.visible_dialog();
    question.into_iter().for_each(|dialog| dialog.force_close());
    app.window.close();
    settle();
    assert!(app.window.application().is_none() && window.application().is_none());
}

#[gtk::test]
fn quit_anyway_is_only_about_the_jobs() {
    let (app, ..) = app_with_vms();
    choose(&app.view, "web", "tab.detach");
    let [view] = detached(&app).try_into().unwrap();
    let (handle, _context) = job::channel(JobSpec {
        title: "Copying mail".into(),
        done: String::new(),
        can_cancel: true,
    });
    app.library.jobs().add(handle, None);
    app.window.close();
    settle();
    let question = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    // The other window can still be used.
    let (_dialog, asked) = dialog_with_changes(&view);
    question.emit_by_name::<()>("response", &[&"quit"]);
    settle();
    assert_eq!(asked.get(), 1);
    assert!(app.window.application().is_some());
}

#[gtk::test]
fn fullscreen_stays_in_the_window_of_the_tab() {
    let (app, ..) = app_with_vms();
    choose(&app.view, "web", "tab.detach");
    let [view] = detached(&app).try_into().unwrap();
    let run = |action: &str| {
        gtk::prelude::WidgetExt::activate_action(&view, action, None).unwrap();
        settle();
    };
    run("win.fullscreen");
    assert!(view.is_fullscreen() && !app.view.is_fullscreen());
    // It must not take the main window with it.
    run("win.attach-tab");
    assert!(!app.view.is_fullscreen());
    let console = app.view.current_tab().unwrap().vm_page().unwrap();
    assert!(!console.console().is_fullscreen());
    assert!(settings::app().boolean("show-sidebar"));
}

#[gtk::test]
fn the_logs_open_where_they_are() {
    let (app, ..) = app_with_vms();
    choose(&app.view, "web", "tab.detach");
    let [view] = detached(&app).try_into().unwrap();
    gtk::prelude::WidgetExt::activate_action(&view, "win.logs", None).unwrap();
    settle();
    assert_eq!(app.tabs(), ["Home", "mail", "Logs*"]);
    choose(&app.view, "Logs", "tab.detach");
    app.run("win.logs");
    assert_eq!(app.tabs(), ["Home", "mail*"]);
}
