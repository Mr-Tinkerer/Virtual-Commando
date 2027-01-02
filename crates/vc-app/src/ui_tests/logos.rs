// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The logos of operating systems come with one click, and never before.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::os_logos::test_server::{Answer, SVG, TestServer, png};
use crate::os_logos::{self, LOGOS};
use crate::widgets::{VcLogosRow, VcOsTile};

/// The server has all logos except those of Debian, until it is repaired.
fn server() -> (TestServer, Arc<AtomicBool>) {
    let is_whole = Arc::new(AtomicBool::new(false));
    let knows_all = Arc::clone(&is_whole);
    let server = TestServer::new(move |path| {
        if path.contains("debian") && !knows_all.load(Ordering::SeqCst) {
            Answer::Status(404)
        } else if path.ends_with(".png") {
            Answer::Data(png(32))
        } else {
            Answer::Data(SVG.into())
        }
    });
    let logos = os_logos::logos();
    logos.remove();
    logos.use_test_server(Some(server.address.clone()));
    (server, is_whole)
}

fn file_count() -> usize {
    LOGOS.iter().map(|logo| logo.files().len()).sum()
}

/// The first one that can be seen.
fn find<W: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<W> {
    if let Some(found) = widget.downcast_ref::<W>()
        && found.is_mapped()
    {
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

fn has_subtitle(row: &VcLogosRow, start: &str) -> bool {
    row.subtitle().is_some_and(|text| text.starts_with(start))
}

fn has_logo(tile: &VcOsTile) -> bool {
    let image = tile.child().and_downcast::<gtk::Image>();
    image.is_some_and(|image| image.paintable().is_some())
}

#[gtk::test]
fn logos_come_with_one_click() {
    set_up();
    let (server, is_whole) = server();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Off);
    let set_os = |os: &str| {
        let os = Some(format!("http://{os}"));
        app.host.change_vm(&id, |vm| vm.os = os);
        settle();
    };
    app.start();
    app.view.open(app.vm(&id), true);
    app.run("win.show-details");
    set_os("fedoraproject.org/fedora/44");
    let tile = find::<VcOsTile>(app.view.imp().content.upcast_ref()).unwrap();
    assert!(has_text(&tile, "W"));

    let first_run = app.view.imp().first_run.get();
    app.view.imp().root.set_visible_child_name("first-run");
    first_run.show_checks(&[]);
    settle();
    let row = find::<VcLogosRow>(first_run.upcast_ref()).unwrap();
    assert!(has_subtitle(&row, "Show each system’s real logo"));
    assert!(!row.imp().remove.is_mapped());
    assert_eq!(server.requests(), [""; 0], "nothing before the click");

    row.imp().download.emit_clicked();
    wait_until(|| row.imp().download.label().as_deref() == Some("_Try Again"));
    assert_eq!(server.requests().len(), file_count());
    let text = "Downloaded, but these are not available right now: Debian";
    assert_eq!(row.subtitle().as_deref(), Some(text));
    wait_until(|| has_logo(&tile));
    set_os("debian.org/debian/13");
    assert!(!has_logo(&tile));

    // Only what is missing.
    is_whole.store(true, Ordering::SeqCst);
    row.imp().download.emit_clicked();
    wait_until(|| has_subtitle(&row, "Downloaded · Windows 11, Windows 10, Fedora"));
    assert_eq!(server.requests().len(), file_count() + 1);
    wait_until(|| has_logo(&tile));
    assert!(!row.imp().download.is_mapped());
}

#[gtk::test]
fn the_preferences_update_and_remove_logos() {
    set_up();
    let (server, is_whole) = server();
    is_whole.store(true, Ordering::SeqCst);
    let window = gtk::Window::new();
    let row = VcLogosRow::default();
    let tile = VcOsTile::default();
    tile.set_os(Some("http://microsoft.com/win/11"), "Windows 11");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let group = adw::PreferencesGroup::new();
    group.add(&row);
    content.append(&group);
    content.append(&tile);
    window.set_child(Some(&content));
    window.present();
    settle();
    let imp = row.imp();
    assert!(imp.download.is_mapped() && !imp.check.is_mapped() && !imp.remove.is_mapped());

    imp.download.emit_clicked();
    wait_until(|| imp.check.is_mapped() && imp.remove.is_mapped());
    wait_until(|| tile.child().unwrap().has_css_class("picture"));
    imp.check.emit_clicked();
    wait_until(|| has_subtitle(&row, "Up to date · "));
    assert_eq!(server.requests().len(), file_count() * 2);

    imp.remove.emit_clicked();
    wait_until(|| has_subtitle(&row, "Show each system’s real logo"));
    assert!(!tile.child().unwrap().has_css_class("picture"));

    os_logos::logos().use_test_server(Some("http://127.0.0.1:1".into()));
    imp.download.emit_clicked();
    wait_until(|| has_subtitle(&row, "Could not download the logos. Check your internet"));
    assert!(imp.download.is_mapped());
    os_logos::logos().remove();
    window.destroy();
}

#[gtk::test]
fn a_logo_can_be_picked() {
    set_up();
    let (_server, is_whole) = server();
    is_whole.store(true, Ordering::SeqCst);
    let logos = os_logos::logos();
    let context = glib::MainContext::default();
    context.block_on(logos.download(LOGOS.iter().collect(), false));

    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Off);
    app.start();
    app.view.open(app.vm(&id), true);
    app.run("win.show-details");
    let tile = find::<VcOsTile>(app.view.imp().content.upcast_ref()).unwrap();
    assert!(has_text(&tile, "W"));
    let vm = app.connection.vm(&id).unwrap();
    crate::icon_dialog::ask(&app.view, &vm);
    wait_until(|| app.dialog().is_some());
    let dialog = app.dialog().unwrap();
    let buttons = all_buttons(dialog.upcast_ref());
    let kali = buttons
        .iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Kali Linux"));
    kali.expect("the logo").emit_clicked();
    wait_until(|| vm.with(|vm| vm.icon.as_deref() == Some("os-logo:kali-linux")));
    wait_until(|| has_logo(&tile));

    // Without the files, it looks as if nothing was picked.
    logos.remove();
    assert!(has_text(&tile, "W"));
}

fn all_buttons(widget: &gtk::Widget) -> Vec<gtk::Button> {
    let mut found: Vec<_> = widget.downcast_ref().cloned().into_iter().collect();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(all_buttons(&widget));
        child = widget.next_sibling();
    }
    found
}
