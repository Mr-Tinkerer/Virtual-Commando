// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the user can change on the Details page itself.

use super::*;
use crate::library::VcVm;
use crate::vm_details::VcVmDetails;
use crate::widgets::VcOsTile;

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
