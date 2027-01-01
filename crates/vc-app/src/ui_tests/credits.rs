// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The dialog that names everything by others.

use super::*;
use crate::credits::VcCredits;

#[gtk::test]
fn the_credits_have_a_search_and_license_texts() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.run("win.credits");
    wait_until(|| app.dialog().is_some());
    let dialog = app.dialog().and_downcast::<VcCredits>().unwrap();
    let imp = dialog.imp();
    for text in ["Libraries", "Rust Crates", "GTK", "Dashboard Icons", "ureq"] {
        assert!(has_text(&dialog, text), "{text}");
    }

    imp.search.set_text("simon tatham's");
    wait_until(|| has_text(&dialog, "Nothing Found"));
    imp.search.set_text("qemu");
    wait_until(|| has_text(&dialog, "QEMU") && !has_text(&dialog, "GTK"));
    assert!(!has_text(&dialog, "Libraries"));
    imp.search.set_text("");
    wait_until(|| has_text(&dialog, "GTK"));

    let rows = imp.rows.borrow();
    for (_, rows) in &*rows {
        let row = &rows[0];
        adw::prelude::ActionRowExt::activate(row);
        let page = imp.pages.visible_page().unwrap();
        assert_eq!(page.title(), row.title());
        wait_until(|| has_text(&page, "Website"));
        imp.pages.pop();
    }
    // The longest text, in the smallest window.
    app.window.set_default_size(360, 600);
    adw::prelude::ActionRowExt::activate(&rows[0].1[0]);
    settle();
    let shown = texts(&imp.pages.visible_page().unwrap());
    assert!(
        shown
            .iter()
            .any(|text| text.contains("GNU LESSER GENERAL PUBLIC LICENSE"))
    );
}
