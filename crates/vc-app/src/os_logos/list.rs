// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Where the logos of operating systems come from, and which systems they
//! belong to (doc 03, section 2.1).
//!
//! The app has no logos, only these addresses. To take out a logo, remove its
//! entry: the VMs then get their letter tiles back.

/// A collection of logos that anyone may use under the Apache License 2.0. The
/// CDN is the one that its README recommends.
const COLLECTION: &str = "https://cdn.jsdelivr.net/gh/homarr-labs/dashboard-icons";

#[derive(Debug, PartialEq, Eq)]
pub struct Logo {
    /// The name of the file without its extension. VMs keep it if the user picks
    /// the logo, so it must stay.
    pub name: &'static str,
    /// Product names are the same in every language.
    pub title: &'static str,
    source: Source,
    /// Starts of libosinfo IDs without `http://`. The longest one that fits
    /// counts. They end where a part of the ID ends.
    systems: &'static [&'static str],
    /// Parts of it cannot be seen on a dark background.
    pub is_dark: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Source {
    Svg,
    /// The collection has no SVG of it.
    Png,
    /// The site of the project, if the collection does not have it.
    Site(&'static str),
}

const fn logo(
    name: &'static str,
    title: &'static str,
    source: Source,
    systems: &'static [&'static str],
) -> Logo {
    Logo {
        name,
        title,
        source,
        systems,
        is_dark: false,
    }
}

const fn dark(logo: Logo) -> Logo {
    Logo {
        is_dark: true,
        ..logo
    }
}

/// The ones that most people know come first.
pub const LOGOS: &[Logo] = &[
    logo(
        "windows-11",
        "Windows 11",
        Source::Svg,
        &["microsoft.com/win/11"],
    ),
    logo(
        "windows-10",
        "Windows 10",
        Source::Svg,
        &["microsoft.com/win/10"],
    ),
    logo("fedora", "Fedora", Source::Svg, &["fedoraproject.org"]),
    logo("ubuntu-linux", "Ubuntu", Source::Svg, &["ubuntu.com"]),
    dark(logo("debian-linux", "Debian", Source::Svg, &["debian.org"])),
    logo("linux-mint", "Linux Mint", Source::Svg, &["linuxmint.com"]),
    logo("arch-linux", "Arch Linux", Source::Svg, &["archlinux.org"]),
    logo("manjaro-linux", "Manjaro", Source::Svg, &["manjaro.org"]),
    logo("opensuse", "openSUSE", Source::Svg, &["opensuse.org"]),
    dark(logo(
        "alpine-linux",
        "Alpine Linux",
        Source::Svg,
        &["alpinelinux.org"],
    )),
    logo("kali-linux", "Kali Linux", Source::Svg, &["kali.org"]),
    logo(
        "pop-os",
        "Pop!_OS",
        Source::Site("https://upload.wikimedia.org/wikipedia/commons/4/46/Pop!_OS_Icon.svg"),
        &["system76.com"],
    ),
    logo(
        "zorin-linux",
        "Zorin OS",
        Source::Svg,
        &["zorin.com", "zorinos.com"],
    ),
    logo(
        "endeavouros-linux",
        "EndeavourOS",
        Source::Svg,
        &["endeavouros.com"],
    ),
    logo("cachyos-linux", "CachyOS", Source::Svg, &["cachyos.org"]),
    logo(
        "garuda-linux",
        "Garuda Linux",
        Source::Svg,
        &["garudalinux.org"],
    ),
    logo(
        "redhat-linux",
        "Red Hat Enterprise Linux",
        Source::Svg,
        &["redhat.com"],
    ),
    logo("centos", "CentOS", Source::Svg, &["centos.org"]),
    logo(
        "rocky-linux",
        "Rocky Linux",
        Source::Svg,
        &["rockylinux.org"],
    ),
    logo("alma-linux", "AlmaLinux", Source::Svg, &["almalinux.org"]),
    logo(
        "oracle",
        "Oracle Linux",
        Source::Svg,
        &["oracle.com/ol", "oracle.com/oel"],
    ),
    logo("gentoo-linux", "Gentoo", Source::Svg, &["gentoo.org"]),
    logo("nixos", "NixOS", Source::Svg, &["nixos.org"]),
    dark(logo(
        "void-linux",
        "Void Linux",
        Source::Svg,
        &["voidlinux.org"],
    )),
    logo(
        "solus",
        "Solus",
        Source::Svg,
        &["getsol.us", "solus-project.com"],
    ),
    logo(
        "freebsd",
        "FreeBSD",
        Source::Site("https://www.freebsd.org/favicon.svg"),
        &["freebsd.org"],
    ),
    logo(
        "openbsd",
        "OpenBSD",
        // Its artwork page only has whole pictures.
        Source::Site("https://www.openbsd.org/favicon.ico"),
        &["openbsd.org"],
    ),
    logo(
        "netbsd",
        "NetBSD",
        Source::Site("https://www.netbsd.org/images/NetBSD-tb.png"),
        &["netbsd.org"],
    ),
    logo("haiku", "Haiku", Source::Svg, &["haiku-os.org"]),
    logo(
        "microsoft-windows",
        "Windows Server",
        Source::Svg,
        &["microsoft.com/win", "microsoft.com/winnt"],
    ),
    logo(
        "windows-7",
        "Windows 7",
        Source::Png,
        &["microsoft.com/win/7"],
    ),
    logo(
        "windows-vista",
        "Windows Vista",
        Source::Png,
        &["microsoft.com/win/vista"],
    ),
    logo(
        "windows-xp",
        "Windows XP",
        Source::Png,
        &["microsoft.com/win/xp"],
    ),
    dark(logo(
        "windows-98",
        "Windows 98",
        Source::Png,
        &["microsoft.com/win/98"],
    )),
    dark(logo(
        "windows-95",
        "Windows 95",
        Source::Svg,
        &["microsoft.com/win/95"],
    )),
];

impl Logo {
    pub fn address(&self) -> String {
        match self.source {
            Source::Svg => format!("{COLLECTION}/svg/{}.svg", self.name),
            Source::Png => format!("{COLLECTION}/png/{}.png", self.name),
            Source::Site(address) => address.into(),
        }
    }

    /// GTK needs the extension to read the file. An ICO file becomes a PNG one.
    pub fn file_name(&self) -> String {
        let is_png = match self.source {
            Source::Svg => false,
            Source::Png => true,
            Source::Site(address) => !address.ends_with(".svg"),
        };
        format!("{}.{}", self.name, if is_png { "png" } else { "svg" })
    }
}

pub fn by_name(name: &str) -> Option<&'static Logo> {
    LOGOS.iter().find(|logo| logo.name == name)
}

/// The logo of a system, by its libosinfo ID.
pub fn of_system(id: &str) -> Option<&'static Logo> {
    let (_, id) = id.split_once("://")?;
    let fits = |start: &str| {
        let rest = id.strip_prefix(start);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let longest = |logo: &Logo| {
        let starts = logo.systems.iter().filter(|start| fits(start));
        starts.map(|start| start.len()).max()
    };
    let found = LOGOS.iter().filter_map(|logo| Some((longest(logo)?, logo)));
    found
        .max_by_key(|(length, _)| *length)
        .map(|(_, logo)| logo)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::os;

    #[test]
    fn systems_have_their_logos() {
        for (id, expected) in [
            ("http://microsoft.com/win/11", Some("windows-11")),
            ("http://microsoft.com/win/10", Some("windows-10")),
            ("http://microsoft.com/win/2k22", Some("microsoft-windows")),
            ("http://microsoft.com/win/8.1", Some("microsoft-windows")),
            ("http://microsoft.com/winnt/4.0", Some("microsoft-windows")),
            ("http://microsoft.com/msdos/6.22", None),
            ("http://fedoraproject.org/silverblue/44", Some("fedora")),
            ("http://opensuse.org/tumbleweed", Some("opensuse")),
            ("http://oracle.com/ol/9.6", Some("oracle")),
            ("http://oracle.com/solaris/11", None),
            ("http://system76.com/popos/22.04", Some("pop-os")),
            ("http://debian.org.example/debian/13", None),
            ("http://libosinfo.org/linux/2024", None),
            ("nonsense", None),
        ] {
            assert_eq!(of_system(id).map(|logo| logo.name), expected, "{id}");
        }
    }

    #[test]
    fn known_systems_have_logos() {
        for id in os::KNOWN {
            let is_generic = id.starts_with("http://libosinfo.org/");
            assert_eq!(of_system(id).is_none(), is_generic, "{id}");
        }
    }

    #[test]
    fn every_entry_is_secure_and_different() {
        let mut names = HashSet::new();
        let mut systems = HashSet::new();
        for logo in LOGOS {
            assert!(names.insert(logo.name), "{}", logo.name);
            assert!(logo.address().starts_with("https://"), "{}", logo.name);
            let address = logo.address();
            let is_svg = logo.file_name().ends_with(".svg");
            assert_eq!(address.ends_with(".svg"), is_svg, "{}", logo.name);
            let is_known = [".svg", ".png", ".ico"]
                .iter()
                .any(|end| address.ends_with(end));
            assert!(is_known, "{}", logo.name);
            for system in logo.systems {
                assert!(systems.insert(*system), "{system}");
            }
        }
    }
}
