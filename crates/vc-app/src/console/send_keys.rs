// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Send Keys menu, for what the desktop would keep to itself.

use gettextrs::gettext;
use gtk::{gio, prelude::*};
use virtual_commando_console::{
    KEY_BACKSPACE, KEY_DELETE, KEY_F, KEY_LEFTALT, KEY_LEFTCTRL, KEY_PRINT,
};

/// Asks the kernel of a Linux guest for something, even if the rest hangs.
struct SysRq {
    name: &'static str,
    /// The Linux code of the letter.
    key: u32,
    label: String,
    help: String,
}

fn sysrq() -> [SysRq; 6] {
    let entry = |name, key, label, help| SysRq {
        name,
        key,
        label,
        help,
    };
    [
        entry(
            "r",
            19,
            gettext("Take the Keyboard Back (R)"),
            gettext(
                "Takes the keyboard away from a desktop that hangs, so that Ctrl+Alt+F3 can open a text console again.",
            ),
        ),
        entry(
            "e",
            18,
            gettext("Ask All Programs to Quit (E)"),
            gettext(
                "Asks every program except the first one (init) to quit, so that they can still save their data. The desktop ends too.",
            ),
        ),
        entry(
            "i",
            23,
            gettext("Force All Programs to Quit (I)"),
            gettext(
                "Ends every program except the first one (init) at once. What they did not save is lost.",
            ),
        ),
        entry(
            "s",
            31,
            gettext("Write Everything to Disk (S)"),
            gettext(
                "Writes everything to the disks that is still only in memory. It harms nothing, and is good to do before a forced reboot.",
            ),
        ),
        entry(
            "u",
            22,
            gettext("Make Disks Read-Only (U)"),
            gettext(
                "Stops all writing to the disks, so that a forced reboot does not damage them. The system is hardly usable until it reboots.",
            ),
        ),
        entry(
            "b",
            48,
            gettext("Reboot at Once (B)"),
            gettext(
                "Restarts right away, without quitting programs or writing to the disks. Use the two entries above first.",
            ),
        ),
    ]
}

/// GTK has no tooltips for the entries of a menu, so this looks for the
/// buttons that it made of them.
pub fn explain(popover: &gtk::Popover) {
    fn visit(widget: &gtk::Widget, entries: &[SysRq]) {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            let entry = entries.iter().find(|entry| entry.label == label.text());
            if let (Some(entry), Some(button)) = (entry, label.parent()) {
                let mut help = entry.help.clone();
                // Writing to the disks is all that systemd allows by default.
                if entry.name != "s" {
                    help.push_str("\n\n");
                    help.push_str(&gettext(
                        "Many Linux systems ignore this unless kernel.sysrq is set to 1 in them.",
                    ));
                }
                button.set_tooltip_text(Some(&help));
            }
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            visit(&widget, entries);
            child = widget.next_sibling();
        }
    }
    popover.connect_map(|popover| visit(popover.upcast_ref(), &sysrq()));
}

pub fn menu() -> gio::Menu {
    let entry = |menu: &gio::Menu, label: &str, name: &str| {
        let item = gio::MenuItem::new(Some(label), None);
        item.set_action_and_target_value(Some("console.send-keys"), Some(&name.to_variant()));
        menu.append_item(&item);
    };
    let common = gio::Menu::new();
    entry(&common, &gettext("Ctrl+Alt+_Del"), "ctrl-alt-del");
    entry(
        &common,
        &gettext("Ctrl+Alt+_Backspace"),
        "ctrl-alt-backspace",
    );
    let functions = gio::Menu::new();
    for number in 1..=KEY_F.len() {
        let label = gettext("Ctrl+Alt+F{n}").replace("{n}", &number.to_string());
        entry(&functions, &label, &format!("ctrl-alt-f{number}"));
    }
    common.append_submenu(Some(&gettext("Ctrl+Alt+_F1 … F12")), &functions);
    let keys = gio::Menu::new();
    for SysRq { name, label, .. } in sysrq() {
        entry(&keys, &label, &format!("sysrq-{name}"));
    }
    let about = gio::Menu::new();
    about.append_section(Some(&gettext("For Linux Guests That Hang")), &keys);
    common.append_submenu(Some(&gettext("_SysRq")), &about);
    let others = gio::Menu::new();
    entry(&others, &gettext("_Print Screen"), "print");
    others.append(
        Some(&gettext("_Custom Key Combo…")),
        Some("console.custom-keys"),
    );
    let paste = gio::Menu::new();
    paste.append(
        Some(&gettext("Paste Clipboard as _Keystrokes")),
        Some("console.paste"),
    );
    let menu = gio::Menu::new();
    for section in [common, others, paste] {
        menu.append_section(None, &section);
    }
    menu
}

/// What an entry of the menu presses, in this order.
pub fn keys(name: &str) -> Option<Vec<u32>> {
    if name == "print" {
        return Some(vec![KEY_PRINT]);
    }
    if let Some(letter) = name.strip_prefix("sysrq-") {
        let entry = sysrq().into_iter().find(|entry| entry.name == letter)?;
        return Some(vec![KEY_LEFTALT, KEY_PRINT, entry.key]);
    }
    let last = match name.strip_prefix("ctrl-alt-")? {
        "del" => KEY_DELETE,
        "backspace" => KEY_BACKSPACE,
        function => {
            let number: usize = function.strip_prefix('f')?.parse().ok()?;
            *KEY_F.get(number.checked_sub(1)?)?
        }
    };
    Some(vec![KEY_LEFTCTRL, KEY_LEFTALT, last])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_presses_something() {
        fn check(menu: &gio::MenuModel, count: &mut usize) {
            for index in 0..menu.n_items() {
                if let Some(name) = menu.item_attribute_value(index, "target", None) {
                    let name = name.str().unwrap();
                    assert!(keys(name).is_some(), "{name}");
                    *count += 1;
                }
                for link in ["section", "submenu"] {
                    if let Some(menu) = menu.item_link(index, link) {
                        check(&menu, count);
                    }
                }
            }
        }
        let mut count = 0;
        check(menu().upcast_ref(), &mut count);
        assert_eq!(count, 21);
        assert_eq!(keys("ctrl-alt-f12"), Some(vec![29, 56, 88]));
        assert_eq!(keys("ctrl-alt-f0"), None);
        assert_eq!(keys("sysrq-x"), None);
    }
}
