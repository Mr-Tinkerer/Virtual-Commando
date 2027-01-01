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

/// Such as "1.5 MiB/s".
pub fn speed(bytes_per_second: f64) -> String {
    gettextrs::gettext("{size}/s").replace("{size}", &bytes(bytes_per_second as u64))
}

/// Such as "8%", or "0.4%" if it is less than one.
pub fn percent(fraction: f64) -> String {
    let percent = fraction * 100.0;
    let text = if percent < 0.95 {
        number(percent)
    } else {
        format!("{percent:.0}")
    };
    gettextrs::gettext("{percent}%").replace("{percent}", &text)
}

/// The two largest units, such as "2 h 14 min".
pub fn duration(milliseconds: i64) -> String {
    let seconds = milliseconds.max(0) / 1000;
    let units = [
        (86_400, gettextrs::gettext("{n} d")),
        (3600, gettextrs::gettext("{n} h")),
        (60, gettextrs::gettext("{n} min")),
        (1, gettextrs::gettext("{n} s")),
    ];
    let first = units.iter().position(|(length, _)| seconds >= *length);
    let first = first.unwrap_or(units.len() - 1);
    let mut left = seconds;
    let mut parts = Vec::new();
    for (length, text) in units.iter().skip(first).take(2) {
        let count = left / length;
        left %= length;
        if count > 0 || parts.is_empty() {
            parts.push(text.replace("{n}", &count.to_string()));
        }
    }
    parts.join(" ")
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
    fn stats_are_short() {
        assert_eq!(speed(1536.7), "1.5 KiB/s");
        let percents = [0.0, 0.004, 0.0096, 0.086, 1.0].map(percent);
        assert_eq!(percents, ["0%", "0.4%", "1%", "9%", "100%"]);
        for (seconds, text) in [
            (0, "0 s"),
            (59, "59 s"),
            (60, "1 min"),
            (2 * 3600 + 14 * 60 + 50, "2 h 14 min"),
            (86_400 + 120, "1 d"),
        ] {
            assert_eq!(duration(seconds * 1000 + 999), text);
        }
    }

    #[test]
    fn counts_have_plurals() {
        assert_eq!((vcpus(1), vcpus(4)), ("1 vCPU".into(), "4 vCPUs".into()));
        assert_eq!((vms(0), vms(1)), ("no VMs".into(), "1 VM".into()));
    }
}
