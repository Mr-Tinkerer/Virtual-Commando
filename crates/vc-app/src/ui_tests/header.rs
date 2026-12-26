// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The header bar and the pages in the smallest window, with three window
//! buttons.

use super::*;
use crate::tab::VcTab;

/// See `window.rs`.
const SMALLEST: i32 = 360;
const LONG: &str = "a-name-that-does-not-fit-into-a-small-window-at-all";

fn make_small(view: &VcMainView) {
    view.window().unwrap().set_default_size(SMALLEST, 600);
    // The content is gone until everything has its new place.
    let header = view.imp().header.get();
    wait_until(|| view.width() == SMALLEST && header.is_mapped());
    settle();
}

fn make_wide(view: &VcMainView) {
    view.window().unwrap().set_default_size(1200, 700);
    let header = view.imp().header.get();
    wait_until(|| view.width() > 1100 && header.is_mapped());
    settle();
}

/// The current tab must fit, with everything in the header bar.
fn check(view: &VcMainView) -> VcTab {
    let tab = view.current_tab().unwrap();
    let name = tab.title();
    let min = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Horizontal, -1).0;
    let header = view.imp().header.get();
    let controls = find(header.upcast_ref(), &|widget| {
        widget.is::<gtk::WindowControls>() && widget.is_visible()
    });
    let buttons = controls.expect("window buttons");
    assert!(min(&buttons) > 100, "all three are there");
    let content = view.imp().content.get();
    assert!(min(header.upcast_ref()) <= SMALLEST, "header of {name}");
    assert!(min(content.upcast_ref()) <= SMALLEST, "{name}");
    tab
}

fn find(widget: &gtk::Widget, fits: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if fits(widget) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(found) = find(&widget, fits) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

/// The actions in the menu of the VM.
fn menu_actions(view: &VcMainView) -> Vec<String> {
    let vm = view.current_tab().and_then(|tab| tab.vm()).unwrap();
    let menu = crate::vm_actions::menu(&vm, view, true);
    actions_in(menu.upcast_ref())
}

fn actions_in(menu: &gio::MenuModel) -> Vec<String> {
    let mut found = Vec::new();
    for item in 0..menu.n_items() {
        let action = menu.item_attribute_value(item, "action", None);
        found.extend(action.and_then(|action| action.get::<String>()));
        for link in ["section", "submenu"] {
            let link = menu.item_link(item, link);
            found.extend(link.iter().flat_map(actions_in));
        }
    }
    found
}

fn app() -> (App, VmId) {
    set_up();
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_decoration_layout(Some(":minimize,maximize,close"));
    let app = App::new(FakeProvider::full_capabilities());
    let vm = app.host.add_vm(LONG, VmState::Running);
    app.start();
    (app, vm)
}

#[gtk::test]
fn every_tab_fits_into_the_smallest_window() {
    let (app, vm) = app();
    let imp = app.view.imp();
    make_small(&app.view);
    let connection = || app.connection.clone();
    let nodes = [
        Node::Home,
        Node::Connection(connection()),
        Node::Networks(connection()),
        Node::Storage(connection()),
        app.vm(&vm),
    ];
    for node in nodes {
        app.view.open(node, true);
        settle();
        check(&app.view);
        assert!(imp.sidebar_button.is_mapped());
    }
    assert!(imp.settings_button.is_mapped() && imp.vm_menu.is_mapped());
    for name in ["details", "snapshots", "console"] {
        app.run(&format!("win.show-{name}"));
        check(&app.view);
    }

    app.run("win.logs");
    let page = check(&app.view).logs_page().unwrap();
    // Also with the texts of a session that crashed and of a VM.
    for dropdown in [&page.imp().start, &page.imp().vms] {
        dropdown.set_model(Some(&gtk::StringList::new(&[LONG])));
        settle();
        check(&app.view);
        assert!(dropdown.is_mapped());
    }
    let report = || actions_in(page.imp().report_menu.upcast_ref());
    assert!(!page.imp().report.is_visible());
    assert_eq!(report(), ["logs.report"]);

    make_wide(&app.view);
    assert!(page.imp().report.is_mapped());
    assert!(report().is_empty());
}

#[gtk::test]
fn a_detached_tab_fits_into_the_smallest_window() {
    let (app, vm) = app();
    let detach = |node: Node| {
        app.view.open(node, true);
        settle();
        let page = app.view.imp().tab_view.selected_page().unwrap();
        app.view.detach(&page);
        settle();
        let view = app.view.views().pop().unwrap();
        assert!(view.is_detached());
        view
    };
    let view = detach(app.vm(&vm));
    make_wide(&view);
    let imp = view.imp();
    let are_shown = || imp.attach_button.is_mapped() && imp.settings_button.is_mapped();
    let attach = "win.attach-tab".to_owned();
    assert!(are_shown() && !menu_actions(&view).contains(&attach));
    make_small(&view);
    check(&view);
    assert!(!imp.attach_button.is_visible() && !imp.settings_button.is_visible());
    let actions = menu_actions(&view);
    assert!(actions.contains(&attach) && actions.contains(&"vm.settings".into()));
    assert!(imp.vm_menu.is_mapped());
    make_wide(&view);
    assert!(are_shown());

    // These have no menu that could take the button.
    for node in [Node::Logs, Node::Connection(app.connection.clone())] {
        let view = detach(node);
        make_small(&view);
        check(&view);
        assert!(view.imp().attach_button.is_mapped());
    }
}
