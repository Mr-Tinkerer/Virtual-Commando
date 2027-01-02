// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds operating systems by what people call them, such as "win11", "rhel 9"
//! or "arch".

use virtual_commando_libvirt::osinfo::OsInfo;

/// Everything that one system can be found with.
#[derive(Debug, Default)]
pub struct Words {
    words: Vec<String>,
    /// Names without spaces.
    joined: Vec<String>,
}

fn split(text: &str) -> impl Iterator<Item = String> {
    let is_part = |c: char| c.is_alphanumeric() || c == '.';
    text.split(move |c| !is_part(c))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
}

/// Short names that libosinfo does not have. It only knows `win2k22` for
/// Windows Server 2022.
fn short_names(id: &str) -> Vec<String> {
    let mut parts = id.split('/').skip(3);
    let (Some(product), version) = (parts.next(), parts.next().unwrap_or_default()) else {
        return Vec::new();
    };
    let starts: &[&str] = match product {
        "win" => match version.strip_prefix("2k").filter(|year| year.len() > 1) {
            Some(year) => {
                let year = format!("20{year}");
                return ["server", "win", "ws", "windows"]
                    .map(|start| format!("{start}{year}"))
                    .into();
            }
            None => &["w", "windows"],
        },
        "winnt" => &["nt"],
        "almalinux" => &["alma", "el"],
        "centos" => &["el"],
        "centos-stream" => &["cs", "stream", "el"],
        "debian" => &["deb"],
        "eos" => &["endless"],
        "fedora" => &["f", "fc"],
        "macosx" => &["osx", "macos"],
        "msdos" => &["dos"],
        "ol" | "oel" => &["oracle", "el"],
        "popos" => &["pop"],
        "rhel" => &["redhat", "el"],
        "rocky" => &["rockylinux", "el"],
        "sle" | "sled" | "sles" => &["suse"],
        _ => &[],
    };
    starts
        .iter()
        .map(|start| format!("{start}{version}"))
        .collect()
}

impl Words {
    pub fn of(os: &OsInfo) -> Self {
        let words: Vec<_> = split(&os.name)
            .chain(split(&os.keywords))
            .chain(short_names(&os.id))
            .collect();
        // Every start of a name is a start of the text from one of its words on.
        let name: Vec<_> = split(&os.name).collect();
        let mut joined: Vec<_> = (0..name.len()).map(|from| name[from..].concat()).collect();
        // "ubuntu2404"
        joined.extend(joined.clone().iter().map(|name| name.replace('.', "")));
        Self { joined, words }
    }

    /// Whether `search` without its spaces is the start of a name.
    pub fn fit_whole(&self, search: &str) -> bool {
        self.has_start(&split(search).collect::<String>())
    }

    /// Whether each word of `search` is the start of some word. This finds
    /// more than is meant, such as "RHEL 3 Update 9" for "rhel 9", so it is
    /// only for when no system fits as a whole.
    pub fn fit_words(&self, search: &str) -> bool {
        split(search).all(|word| self.has_start(&word))
    }

    fn has_start(&self, wanted: &str) -> bool {
        let mut all = self.words.iter().chain(&self.joined);
        all.any(|word| word.starts_with(wanted))
    }
}

#[cfg(test)]
mod tests {
    use gtk::glib;
    use virtual_commando_libvirt::osinfo;

    use super::*;

    #[test]
    fn short_names_find_systems() {
        let systems = glib::MainContext::new().block_on(osinfo::systems());
        let systems: Vec<_> = systems
            .iter()
            .map(|os| (os.name.as_str(), Words::of(os)))
            .collect();
        let found = |search: &str| -> Vec<&str> {
            let is_whole = systems.iter().any(|(_, words)| words.fit_whole(search));
            let fit = systems.iter().filter(|(_, words)| {
                if is_whole {
                    words.fit_whole(search)
                } else {
                    words.fit_words(search)
                }
            });
            fit.map(|(name, _)| *name).collect()
        };
        for (search, expected) in [
            ("win11", "Windows 11"),
            ("win 11", "Windows 11"),
            ("w11", "Windows 11"),
            ("Windows11", "Windows 11"),
            ("win10", "Windows 10"),
            ("winxp", "Windows XP"),
            ("server 2022", "Windows Server 2022"),
            ("server2022", "Windows Server 2022"),
            ("win2k22", "Windows Server 2022"),
            ("arch", "Arch Linux"),
            ("archlinux", "Arch Linux"),
            ("alma 10", "AlmaLinux 10"),
            ("deb12", "Debian 12"),
            ("bookworm", "Debian 12"),
            ("ubuntu2404", "Ubuntu 24.04 LTS"),
            ("noble", "Ubuntu 24.04 LTS"),
            ("nt4", "Windows NT Server 4.0"),
            ("gentoo", "Gentoo Linux"),
            ("server windows 2022", "Windows Server 2022"),
        ] {
            assert_eq!(found(search).first(), Some(&expected), "{search}");
        }
        for (search, start) in [
            ("rhel", "Red Hat Enterprise Linux"),
            ("rhel9", "Red Hat Enterprise Linux 9"),
            ("rhel 9", "Red Hat Enterprise Linux 9"),
            ("redhat 9", "Red Hat Enterprise Linux 9"),
            ("sles", "SUSE Linux Enterprise Server"),
            ("osx", "MacOS X"),
            ("popos", "Pop!_OS"),
            ("pop os", "Pop!_OS"),
            ("fbsd", ""),
        ] {
            let found = found(search);
            assert_eq!(found.is_empty(), start.is_empty(), "{search}");
            let other = found.iter().find(|name| !name.starts_with(start));
            assert_eq!(other, None, "{search}");
        }
        assert_eq!(found("").len(), systems.len());
        assert!(found("no such system").is_empty());
    }
}
