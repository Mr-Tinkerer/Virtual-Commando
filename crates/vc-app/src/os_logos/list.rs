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
/// An icon theme under the GPL 3.0. The CDN refuses it, because it is too large.
const PAPIRUS: &str = "https://raw.githubusercontent.com/PapirusDevelopmentTeam/papirus-icon-theme/20250501/Papirus/64x64/apps/distributor-logo-";
/// Logos for VMs, under the MIT License.
const QUICKEMU: &str = "https://cdn.jsdelivr.net/gh/quickemu-project/quickemu-icons@b6086e499b3bea172a87967876bdab983e96357e/src/distro-icons";
/// Logos in a single color, in the public domain.
const FONT_LOGOS: &str = "https://cdn.jsdelivr.net/gh/Lukas-W/font-logos@v1.3.0/vectors";

#[derive(Debug, PartialEq, Eq)]
pub struct Logo {
    /// The name of the file without its extension. VMs keep it if the user picks
    /// the logo, so it must stay. With another picture, a logo needs another
    /// name, or else the old file stays.
    pub name: &'static str,
    /// Product names are the same in every language.
    pub title: &'static str,
    source: Source,
    /// Starts of libosinfo IDs without `http://`. The longest one that fits
    /// counts. They end where a part of the ID ends.
    systems: &'static [&'static str],
    /// The file of the collection for the dark style, if this one is too dark
    /// for it.
    light: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
enum Source {
    Svg,
    /// The collection has no SVG of it.
    Png,
    Papirus(&'static str),
    Quickemu(&'static str),
    /// With the color of the project, because black cannot be seen on a dark
    /// background.
    FontLogos(&'static str, &'static str),
    Tinted(&'static str, &'static str),
    Other(&'static str),
}

/// A file to download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogoFile {
    /// GTK needs the extension to read the file.
    pub name: String,
    pub address: String,
    /// What a black SVG gets painted with.
    pub tint: Option<&'static str>,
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
        light: None,
    }
}

const fn with_light(logo: Logo, light: &'static str) -> Logo {
    Logo {
        light: Some(light),
        ..logo
    }
}

/// The ones that most people know come first. Systems without a logo that can be
/// downloaded anywhere have the penguin of Linux.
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
        &[
            "microsoft.com/win/10",
            "microsoft.com/win/8",
            "microsoft.com/win/8.1",
            "microsoft.com/win/2k12",
            "microsoft.com/win/2k12r2",
        ],
    ),
    logo("fedora-alt", "Fedora", Source::Svg, &["fedoraproject.org"]),
    logo("ubuntu-linux", "Ubuntu", Source::Svg, &["ubuntu.com"]),
    logo(
        "debian",
        "Debian",
        Source::FontLogos("debian", "#d70a53"),
        &["debian.org"],
    ),
    logo(
        "linuxmint",
        "Linux Mint",
        Source::Papirus("linux-mint"),
        &["linuxmint.com"],
    ),
    logo("arch-linux", "Arch Linux", Source::Svg, &["archlinux.org"]),
    logo("manjaro-linux", "Manjaro", Source::Svg, &["manjaro.org"]),
    logo("opensuse", "openSUSE", Source::Svg, &["opensuse.org"]),
    logo(
        "opensuse-leap",
        "openSUSE Leap",
        Source::Other("https://cdn.jsdelivr.net/gh/selfhst/icons/svg/opensuse-leap.svg"),
        &["opensuse.org/opensuse/15", "opensuse.org/opensuse/16"],
    ),
    logo(
        "tumbleweed",
        "openSUSE Tumbleweed",
        Source::Tinted(
            "https://cdn.jsdelivr.net/gh/selfhst/icons/svg/opensuse-tumbleweed.svg",
            "#35b9ab",
        ),
        &[
            "opensuse.org/tumbleweed",
            "opensuse.org/opensuse/tumbleweed",
        ],
    ),
    logo(
        "suse",
        "SUSE Linux Enterprise",
        Source::Tinted(
            "https://cdn.jsdelivr.net/npm/simple-icons@16.42.0/icons/suse.svg",
            "#30ba78",
        ),
        &["suse.com"],
    ),
    logo(
        "alpine",
        "Alpine Linux",
        Source::Quickemu("alpine"),
        &["alpinelinux.org"],
    ),
    logo("kali-linux", "Kali Linux", Source::Svg, &["kali.org"]),
    logo(
        "pop-os",
        "Pop!_OS",
        Source::Papirus("pop-os"),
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
        "elementary",
        "elementary OS",
        Source::FontLogos("elementary", "#64baff"),
        &["elementary.io"],
    ),
    logo(
        "redhat-linux",
        "Red Hat Enterprise Linux",
        Source::Svg,
        &["redhat.com"],
    ),
    logo(
        "red-hat-classic",
        "Red Hat Linux",
        Source::Other(
            "https://cdn.jsdelivr.net/gh/ngeenx/operating-system-logos@26fa244ed86397ccb62bb5e6e47b364768add2c6/src/128x128/RHT.png",
        ),
        &["redhat.com/rhl"],
    ),
    logo(
        "centos-stream",
        "CentOS Stream",
        Source::Quickemu("centos-stream"),
        &["centos.org/centos-stream"],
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
    logo(
        "circle",
        "Circle Linux",
        Source::Other(
            "https://cdn.jsdelivr.net/gh/circle-linux/branding@6d7186992d06f49068bc4977c202f7e6742d80b4/logo-cclinux.svg",
        ),
        &["cclinux.org"],
    ),
    logo(
        "coreos",
        "Fedora CoreOS",
        Source::Svg,
        &["fedoraproject.org/coreos"],
    ),
    logo("gentoo-linux", "Gentoo", Source::Svg, &["gentoo.org"]),
    logo("nixos", "NixOS", Source::Svg, &["nixos.org"]),
    logo(
        "guix",
        "GNU Guix",
        Source::FontLogos("gnu-guix", "#ffbf00"),
        &["guix.gnu.org"],
    ),
    logo(
        "void",
        "Void Linux",
        Source::Quickemu("void"),
        &["voidlinux.org"],
    ),
    logo(
        "solus",
        "Solus",
        Source::Svg,
        &["getsol.us", "solus-project.com"],
    ),
    logo(
        "slackware",
        "Slackware",
        Source::FontLogos("slackware", "#5b6dd0"),
        &["slackware.com"],
    ),
    logo(
        "mageia",
        "Mageia",
        Source::FontLogos("mageia", "#2397d4"),
        &["mageia.org"],
    ),
    logo(
        "mandriva",
        "Mandriva",
        Source::FontLogos("mandriva", "#f5a623"),
        &["mandriva.com"],
    ),
    logo(
        "alt-linux",
        "ALT Linux",
        Source::Papirus("alt-linux"),
        &["altlinux.org"],
    ),
    logo(
        "clear-linux",
        "Clear Linux",
        Source::Other(
            "https://cdn.jsdelivr.net/gh/clearlinux/clear-linux-documentation@22d818e12b6e66a2c0be02953d72641510350562/source/_images/clearlinux.png",
        ),
        &["clearlinux.org"],
    ),
    logo(
        "endless",
        "Endless OS",
        Source::Tinted(
            "https://cdn.jsdelivr.net/gh/homarr-labs/dashboard-icons/svg/endless.svg",
            "#f15a22",
        ),
        &["endlessos.com"],
    ),
    logo(
        "hyperbola",
        "Hyperbola",
        Source::Papirus("hyperbola"),
        &["hyperbola.info"],
    ),
    logo(
        "pureos",
        "PureOS",
        Source::Papirus("pureos"),
        &["pureos.net"],
    ),
    logo(
        "trisquel",
        "Trisquel",
        Source::FontLogos("trisquel", "#4a7fd0"),
        &["trisquel.info"],
    ),
    logo(
        "univention",
        "Univention Corporate Server",
        Source::Other(
            "https://cdn.jsdelivr.net/gh/selfhst/icons/svg/univention-corporate-server.svg",
        ),
        &["univention.de"],
    ),
    logo(
        "scientific-linux",
        "Scientific Linux",
        Source::Other(
            "https://upload.wikimedia.org/wikipedia/commons/thumb/2/2e/Scientific_Linux_logo.svg/500px-Scientific_Linux_logo.svg.png",
        ),
        &["scientificlinux.org"],
    ),
    logo(
        "netware",
        "NetWare",
        Source::Other(
            "https://upload.wikimedia.org/wikipedia/commons/thumb/f/f8/NetWare_logo.svg/500px-NetWare_logo.svg.png",
        ),
        &["novell.com"],
    ),
    logo(
        "gnome",
        "GNOME",
        Source::FontLogos("gnome", "#4a86cf"),
        &["gnome.org"],
    ),
    logo("android", "Android", Source::Svg, &["android-x86.org"]),
    logo(
        "linux",
        "Linux",
        Source::Svg,
        &[
            "libosinfo.org/linux",
            "cirros-cloud.net",
            "euro-linux.com",
            "freenix.net",
            "miraclelinux.com",
            "openanolis.cn",
            "asianux.com",
        ],
    ),
    logo(
        "freebsd",
        "FreeBSD",
        Source::Other("https://www.freebsd.org/favicon.svg"),
        &["freebsd.org"],
    ),
    logo(
        "open-bsd",
        "OpenBSD",
        Source::Papirus("openbsd"),
        &["openbsd.org"],
    ),
    logo(
        "net-bsd",
        "NetBSD",
        Source::Papirus("netbsd"),
        &["netbsd.org"],
    ),
    logo(
        "dragonfly-bsd",
        "DragonFly BSD",
        Source::Quickemu("dragonflybsd"),
        &["dragonflybsd.org"],
    ),
    logo("haiku", "Haiku", Source::Svg, &["haiku-os.org"]),
    logo(
        "solaris",
        "Solaris",
        Source::Other(
            "https://cdn.jsdelivr.net/gh/ngeenx/operating-system-logos@26fa244ed86397ccb62bb5e6e47b364768add2c6/src/128x128/SOS.png",
        ),
        &["oracle.com/solaris", "sun.com"],
    ),
    logo(
        "openindiana",
        "OpenIndiana",
        Source::Other(
            "https://cdn.jsdelivr.net/gh/OpenIndiana/website@6f831d4eb265df220eacca0887e5a01702ec3dc8/public/OI_bird-v2-t2_.svg",
        ),
        &["openindiana.org"],
    ),
    logo(
        "omnios",
        "OmniOS",
        Source::FontLogos("illumos", "#ff5c13"),
        &["omnios.org"],
    ),
    logo(
        "smartos",
        "SmartOS",
        Source::Papirus("smartos"),
        &["smartos.org"],
    ),
    logo("macos", "macOS", Source::Papirus("mac"), &["apple.com"]),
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
        &["microsoft.com/win/7", "microsoft.com/win/2k8r2"],
    ),
    logo(
        "windows-vista",
        "Windows Vista",
        Source::Png,
        &["microsoft.com/win/vista", "microsoft.com/win/2k8"],
    ),
    logo(
        "windows-xp",
        "Windows XP",
        Source::Png,
        &[
            "microsoft.com/win/xp",
            "microsoft.com/win/2k3",
            "microsoft.com/win/2k3r2",
        ],
    ),
    with_light(
        logo(
            "windows-95",
            "Windows 95",
            Source::Svg,
            &[
                "microsoft.com/win/95",
                "microsoft.com/win/98",
                "microsoft.com/win/me",
                "microsoft.com/win/2k",
                "microsoft.com/winnt/4.0",
            ],
        ),
        "windows-95-light",
    ),
    with_light(
        logo(
            "windows-retro",
            "Windows 3.1",
            Source::Svg,
            &[
                "microsoft.com/win/1.0",
                "microsoft.com/win/2.0",
                "microsoft.com/win/2.1",
                "microsoft.com/win/3.1",
                "microsoft.com/winnt/3.1",
                "microsoft.com/winnt/3.5",
                "microsoft.com/winnt/3.51",
            ],
        ),
        "windows-retro-light",
    ),
    logo(
        "ms-dos",
        "MS-DOS",
        Source::Papirus("ms-dos"),
        &["microsoft.com/msdos"],
    ),
    logo(
        "freedos",
        "FreeDOS",
        Source::Quickemu("freedos"),
        &["freedos.org"],
    ),
];

impl Logo {
    /// The one for both styles, or for the light one.
    pub fn file(&self) -> LogoFile {
        let (address, tint) = match self.source {
            Source::Svg => (format!("{COLLECTION}/svg/{}.svg", self.name), None),
            Source::Png => (format!("{COLLECTION}/png/{}.png", self.name), None),
            Source::Papirus(name) => (format!("{PAPIRUS}{name}.svg"), None),
            Source::Quickemu(name) => (format!("{QUICKEMU}/{name}.svg"), None),
            Source::FontLogos(name, color) => (format!("{FONT_LOGOS}/{name}.svg"), Some(color)),
            Source::Tinted(address, color) => (address.into(), Some(color)),
            Source::Other(address) => (address.into(), None),
        };
        let extension = if address.ends_with(".svg") {
            "svg"
        } else {
            "png"
        };
        LogoFile {
            name: format!("{}.{extension}", self.name),
            address,
            tint,
        }
    }

    pub fn file_for(&self, is_dark: bool) -> LogoFile {
        match self.light.filter(|_| is_dark) {
            Some(name) => LogoFile {
                name: format!("{name}.svg"),
                address: format!("{COLLECTION}/svg/{name}.svg"),
                tint: None,
            },
            None => self.file(),
        }
    }

    /// Everything to download for it.
    pub fn files(&self) -> Vec<LogoFile> {
        let mut files = vec![self.file(), self.file_for(true)];
        files.dedup();
        files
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

    use gtk::glib;
    use virtual_commando_libvirt::osinfo;

    use super::*;
    use crate::os;

    #[test]
    fn systems_have_their_logos() {
        for (id, expected) in [
            ("http://microsoft.com/win/11", Some("windows-11")),
            ("http://microsoft.com/win/10", Some("windows-10")),
            ("http://microsoft.com/win/2k22", Some("microsoft-windows")),
            ("http://microsoft.com/win/8.1", Some("windows-10")),
            ("http://microsoft.com/winnt/4.0", Some("windows-95")),
            ("http://microsoft.com/msdos/6.22", Some("ms-dos")),
            ("http://fedoraproject.org/coreos/stable", Some("coreos")),
            ("http://fedoraproject.org/silverblue/44", Some("fedora-alt")),
            ("http://opensuse.org/tumbleweed", Some("tumbleweed")),
            ("http://oracle.com/ol/9.6", Some("oracle")),
            ("http://oracle.com/solaris/11", Some("solaris")),
            ("http://system76.com/popos/22.04", Some("pop-os")),
            ("http://debian.org.example/debian/13", None),
            ("http://libosinfo.org/linux/2024", Some("linux")),
            ("http://libosinfo.org/unknown", None),
            ("nonsense", None),
        ] {
            assert_eq!(of_system(id).map(|logo| logo.name), expected, "{id}");
        }
    }

    /// The database is newer on some hosts, so this is only about its makers.
    #[test]
    fn every_system_of_libosinfo_has_a_logo() {
        let systems = glib::MainContext::new().block_on(osinfo::systems());
        assert!(systems.len() > 500, "{}", systems.len());
        for id in systems
            .iter()
            .map(|os| os.id.as_str())
            .chain(os::KNOWN.iter().copied())
        {
            assert!(of_system(id).is_some(), "{id}");
        }
    }

    #[test]
    fn every_entry_is_secure_and_different() {
        let mut names = HashSet::new();
        let mut systems = HashSet::new();
        for logo in LOGOS {
            for file in logo.files() {
                assert!(file.address.starts_with("https://"), "{}", file.address);
                let extension = file.name.rsplit_once('.').unwrap().1;
                assert!(file.address.ends_with(extension), "{}", file.address);
                assert!(file.tint.is_none() || extension == "svg", "{}", file.name);
                assert!(names.insert(file.name.clone()), "{}", file.name);
            }
            for system in logo.systems {
                assert!(systems.insert(*system), "{system}");
            }
        }
    }

    #[test]
    fn some_logos_have_a_file_for_the_dark_style() {
        let old = by_name("windows-95").unwrap();
        assert_eq!(old.file_for(false).name, "windows-95.svg");
        assert_eq!(old.file_for(true).name, "windows-95-light.svg");
        let fedora = by_name("fedora-alt").unwrap();
        assert_eq!(fedora.file_for(true), fedora.file());
        assert_eq!(fedora.files().len(), 1);
    }
}
