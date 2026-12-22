// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Names of guest operating systems, from their libosinfo IDs. The database
//! itself comes with the wizard for new VMs.

use gettextrs::gettext;

/// What the settings of a VM offer. Any other ID also works.
pub const KNOWN: &[&str] = &[
    "http://almalinux.org/almalinux/10",
    "http://alpinelinux.org/alpinelinux/3.23",
    "http://archlinux.org/archlinux/rolling",
    "http://centos.org/centos-stream/10",
    "http://debian.org/debian/13",
    "http://debian.org/debian/12",
    "http://fedoraproject.org/fedora/44",
    "http://fedoraproject.org/fedora/43",
    "http://freebsd.org/freebsd/15.0",
    "http://libosinfo.org/linux/2024",
    "http://nixos.org/nixos/unstable",
    "http://openbsd.org/openbsd/7.8",
    "http://opensuse.org/opensuse/16.0",
    "http://opensuse.org/tumbleweed",
    "http://redhat.com/rhel/10.0",
    "http://redhat.com/rhel/9.6",
    "http://rockylinux.org/rocky/10",
    "http://ubuntu.com/ubuntu/26.04",
    "http://ubuntu.com/ubuntu/25.10",
    "http://ubuntu.com/ubuntu/24.04",
    "http://microsoft.com/win/11",
    "http://microsoft.com/win/10",
    "http://microsoft.com/win/7",
    "http://microsoft.com/win/2k25",
    "http://microsoft.com/win/2k22",
    "http://microsoft.com/win/2k19",
];

pub fn unknown() -> String {
    gettext("Unknown OS")
}

/// For example "Fedora 44" for `http://fedoraproject.org/fedora/44`.
pub fn name(id: &str) -> String {
    let path = id.split_once("://").map_or(id, |(_, rest)| rest);
    let mut parts = path.split('/').skip(1).filter(|part| !part.is_empty());
    let (Some(product), version) = (parts.next(), parts.next()) else {
        return unknown();
    };
    if product == "win" {
        return version.map_or_else(|| "Windows".into(), windows);
    }
    let product = match product {
        "almalinux" => "AlmaLinux",
        "alpinelinux" => "Alpine Linux",
        "archlinux" => "Arch Linux",
        "centos" => "CentOS",
        "centos-stream" => "CentOS Stream",
        "freebsd" => "FreeBSD",
        "gentoo" => "Gentoo",
        "kali" => "Kali Linux",
        "linux" => "Linux",
        "linuxmint" => "Linux Mint",
        "macosx" => "macOS",
        "manjaro" => "Manjaro",
        "netbsd" => "NetBSD",
        "nixos" => "NixOS",
        "openbsd" => "OpenBSD",
        "opensuse" | "leap" => "openSUSE Leap",
        "tumbleweed" => "openSUSE Tumbleweed",
        "ol" => "Oracle Linux",
        "popos" | "pop" => "Pop!_OS",
        "rhel" => "Red Hat Enterprise Linux",
        "rocky" => "Rocky Linux",
        "sle" | "sles" => "SUSE Linux Enterprise",
        other => &capitalized(other),
    };
    match version {
        // Rolling releases have a word instead of a number.
        Some(version) if version.starts_with(|c: char| c.is_ascii_digit()) => {
            format!("{product} {version}")
        }
        _ => product.into(),
    }
}

/// libosinfo calls Windows Server 2022 `2k22`.
fn windows(version: &str) -> String {
    let server = version.strip_prefix("2k").and_then(|rest| {
        let end = rest.find(|c: char| !c.is_ascii_digit());
        let (year, release) = rest.split_at(end.unwrap_or(rest.len()));
        let year: u32 = year.parse().ok()?;
        Some(format!(
            "Windows Server {} {}",
            2000 + year,
            release.to_uppercase()
        ))
    });
    match (version, server) {
        ("2k", _) => "Windows 2000".into(),
        ("xp", _) => "Windows XP".into(),
        ("vista", _) => "Windows Vista".into(),
        (_, Some(server)) => server.trim_end().into(),
        _ => format!("Windows {version}"),
    }
}

pub fn is_windows(id: &str) -> bool {
    id.contains("://microsoft.com/")
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_become_names() {
        for (id, expected) in [
            ("http://fedoraproject.org/fedora/44", "Fedora 44"),
            ("http://debian.org/debian/13", "Debian 13"),
            ("http://ubuntu.com/ubuntu/26.04", "Ubuntu 26.04"),
            ("http://archlinux.org/archlinux/rolling", "Arch Linux"),
            (
                "http://alpinelinux.org/alpinelinux/3.23",
                "Alpine Linux 3.23",
            ),
            ("http://microsoft.com/win/11", "Windows 11"),
            ("http://microsoft.com/win/2k22", "Windows Server 2022"),
            ("http://microsoft.com/win/2k12r2", "Windows Server 2012 R2"),
            ("http://microsoft.com/win/2k", "Windows 2000"),
            ("http://example.org/plan9/4", "Plan9 4"),
            ("nonsense", "Unknown OS"),
        ] {
            assert_eq!(name(id), expected);
        }
    }
}
