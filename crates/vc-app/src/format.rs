// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Numbers as text.

use gettextrs::ngettext;

/// Binary units, such as "8 GiB" or "1.5 TiB".
pub fn bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = "";
    for name in UNITS {
        value /= 1024.0;
        unit = name;
        // 1023.96 would be shown as 1024.0.
        if value < 1023.95 {
            break;
        }
    }
    format!("{} {unit}", number(value))
}

/// At most one decimal place, and none for whole numbers.
fn number(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
}

/// Both in the unit of the total, such as "22.4 of 64 GiB".
pub fn usage(used: u64, total: u64) -> String {
    let total_text = bytes(total);
    let unit = total_text.split(' ').nth(1).unwrap_or_default();
    let used_text = bytes(used);
    let used_text = used_text
        .strip_suffix(&format!(" {unit}"))
        .unwrap_or(&used_text);
    gettextrs::gettext("{used} of {total}")
        .replace("{used}", used_text)
        .replace("{total}", &total_text)
}

pub fn vcpus(count: u32) -> String {
    ngettext("{n} vCPU", "{n} vCPUs", count).replace("{n}", &count.to_string())
}

pub fn vms(count: u32) -> String {
    match count {
        0 => gettextrs::gettext("no VMs"),
        _ => ngettext("{n} VM", "{n} VMs", count).replace("{n}", &count.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn sizes_are_short() {
        for (size, text) in [
            (0, "0 B"),
            (512, "512 B"),
            (2 << 20, "2 MiB"),
            (GIB * 3 / 2, "1.5 GiB"),
            (1024 * GIB - 1, "1 TiB"),
            (64 * GIB, "64 GiB"),
        ] {
            assert_eq!(bytes(size), text);
        }
        assert_eq!(usage(GIB * 45 / 2, 64 * GIB), "22.5 of 64 GiB");
        assert_eq!(usage(GIB / 2, 64 * GIB), "512 MiB of 64 GiB");
    }

    #[test]
    fn counts_have_plurals() {
        assert_eq!((vcpus(1), vcpus(4)), ("1 vCPU".into(), "4 vCPUs".into()));
        assert_eq!((vms(0), vms(1)), ("no VMs".into(), "1 VM".into()));
    }
}
