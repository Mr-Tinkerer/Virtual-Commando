// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Send Keys menu, for what the desktop would keep to itself.

use gettextrs::gettext;
use gtk::{gio, prelude::*};
use virtual_commando_console::{
    KEY_BACKSPACE, KEY_DELETE, KEY_F, KEY_LEFTALT, KEY_LEFTCTRL, KEY_PRINT,
};

/// Linux codes of the letters that the kernel knows after SysRq.
const SYSRQ: [(&str, u32); 6] = [
    ("r", 19),
    ("e", 18),
    ("i", 23),
    ("s", 31),
    ("u", 22),
    ("b", 48),
];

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
    let sysrq = gio::Menu::new();
    for ((name, _), label) in SYSRQ.iter().zip([
        gettext("Take the Keyboard Back (R)"),
        gettext("Ask All Programs to Quit (E)"),
        gettext("Force All Programs to Quit (I)"),
        gettext("Write Everything to Disk (S)"),
        gettext("Make Disks Read-Only (U)"),
        gettext("Reboot at Once (B)"),
    ]) {
        entry(&sysrq, &label, &format!("sysrq-{name}"));
    }
    common.append_submenu(Some(&gettext("_SysRq")), &sysrq);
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
        let (_, key) = SYSRQ.iter().find(|(name, _)| *name == letter)?;
        return Some(vec![KEY_LEFTALT, KEY_PRINT, *key]);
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
