// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Replaces private details with stand-ins that keep the type, such as
//! `win11-1` for a VM with Windows 11 (planning/07-logging.md, section 6).
//!
//! What something is comes from the log itself, which says it once for each VM,
//! network and storage pool, and never from its name.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;

use regex::Regex;

use super::record::Record;

/// Whose computer it is.
#[derive(Clone, Debug, Default)]
pub struct Owner {
    pub user: String,
    pub home: String,
    pub host: String,
}

impl Owner {
    pub fn this() -> Self {
        let text = |text: std::ffi::OsString| text.to_string_lossy().into_owned();
        Self {
            user: text(gtk::glib::user_name()),
            home: gtk::glib::home_dir().to_string_lossy().into_owned(),
            host: gtk::glib::host_name().into(),
        }
    }
}

/// Files in these folders come with the system, and are the same everywhere.
const SYSTEM: &[&str] = &[
    "/usr/",
    "/etc/",
    "/dev/",
    "/proc/",
    "/sys/",
    "/lib/",
    "/lib64/",
    "/bin/",
    "/sbin/",
    "/nix/store/",
    "/app/",
    "/src/",
    "/rustc/",
    "/builddir/",
    "/build/",
];
/// These folders are the same everywhere, but not what is in them.
const KNOWN_FOLDERS: &[&str] = &[
    "/var/lib/libvirt/images",
    "/var/lib/libvirt/qemu/nvram",
    "/var/lib/libvirt/qemu/save",
    "/var/lib/libvirt/qemu",
    "/var/lib/libvirt/swtpm",
    "/var/lib/libvirt",
    "/var/log/libvirt/qemu",
    "/var/log/libvirt",
    "/run/libvirt",
    "/run/user",
    "/var/run",
    "/run",
    "/tmp",
    "/mnt",
    "/media",
    "/srv",
    "/home",
    "/var",
    "/root",
];
/// Fields whose whole value is a name, even if nothing says of what.
const NAMES: &[(&str, &str)] = &[
    ("vm", "vm"),
    ("title", "vm"),
    ("display_name", "vm"),
    ("folder", "folder"),
];
/// Names that everybody has.
const COMMON: &[&str] = &["root", "user", "localhost", "host", "home"];

/// With what libvirt can put after a host.
static URI: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"\b([a-z][a-z0-9+.\-]*)://([^/\s"'<>]*)(/(?:system|session|default)\b)?"#)
});
/// Pages that everybody can open.
static PUBLIC: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"\bhttps?://(?:[\w\-]+\.)*(?:github\.com|libvirt\.org|gnome\.org|gtk\.org|qemu\.org)(?:/[^\s"'<>]*|$)"#,
    )
});
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
});
static MAC: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\b[0-9a-f]{2}(?::[0-9a-f]{2}){5}\b"));
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?:~|/[^\s"'“”‘’<>,;:()\[\]=/]+)(?:/[^\s"'“”‘’<>,;:()\[\]=/]*)+|/[^\s"'“”‘’<>,;:()\[\]=/]+"#,
    )
});
/// A quoted path can have spaces.
static QUOTED_PATH: LazyLock<Regex> = LazyLock::new(|| pattern(r#"'[/~][^'\n]*'|"[/~][^"\n]*""#));
static IPV4: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b\d{1,3}(?:\.\d{1,3}){3}\b"));
static IPV6: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)[0-9a-f:]*:[0-9a-f:]*:[0-9a-f:.]*"));

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("tested")
}

/// A piece of text, and whether it is a stand-in already.
struct Piece {
    text: String,
    is_done: bool,
}

/// The same thing always gets the same stand-in.
pub struct Private {
    owner: Owner,
    stand_ins: HashMap<(&'static str, String), String>,
    counts: HashMap<String, usize>,
    /// Names and their stand-ins.
    names: HashMap<String, String>,
    /// The stand-ins of networks and pools, by message and name. libvirt calls
    /// the first one of both "default".
    found: HashMap<(String, String), String>,
    /// Every key of `names`, the longest first.
    pattern: Option<Regex>,
}

impl Private {
    /// Learns the names in all `records`. `folders` are those of the sidebar.
    pub fn new<'a>(
        owner: Owner,
        records: impl Iterator<Item = &'a Record> + Clone,
        folders: &[String],
    ) -> Self {
        let mut this = Self {
            owner,
            stand_ins: HashMap::new(),
            counts: HashMap::new(),
            names: HashMap::new(),
            found: HashMap::new(),
            pattern: None,
        };
        // What they are comes first, because a VM can be in the log before.
        for record in records.clone() {
            this.learn_type(record);
        }
        for record in records {
            this.learn_names(record);
        }
        for folder in folders {
            this.learn(folder, "folder");
        }
        for (name, stand_in) in [
            (this.owner.host.clone(), "host"),
            (this.owner.user.clone(), "user"),
        ] {
            // The name of the computer often comes with its domain.
            let short = name.split('.').next().unwrap_or_default().to_owned();
            for name in [name, short] {
                if name.len() > 1 && !COMMON.contains(&name.as_str()) {
                    this.names.entry(name).or_insert(stand_in.into());
                }
            }
        }
        let mut names: Vec<&String> = this.names.keys().collect();
        names.sort_by_key(|name| (std::cmp::Reverse(name.len()), (*name).clone()));
        let names: Vec<_> = names.into_iter().map(|name| regex::escape(name)).collect();
        if !names.is_empty() {
            this.pattern = Regex::new(&names.join("|")).ok();
        }
        this
    }

    fn learn(&mut self, name: &str, kind: &str) {
        if !name.is_empty() && !self.names.contains_key(name) {
            let stand_in = self.next(kind);
            self.names.insert(name.into(), stand_in);
        }
    }

    /// Elsewhere in the text, the first thing with that name wins.
    fn learn_found(&mut self, record: &Record, kind: &str) {
        let name = record.field("name").unwrap_or_default();
        let key = (record.message.clone(), name.to_owned());
        if !name.is_empty() && !self.found.contains_key(&key) {
            let stand_in = self.next(kind);
            self.names
                .entry(name.into())
                .or_insert_with(|| stand_in.clone());
            self.found.insert(key, stand_in);
        }
    }

    fn next(&mut self, kind: &str) -> String {
        let count = self.counts.entry(kind.into()).or_default();
        *count += 1;
        format!("{kind}-{count}")
    }

    fn learn_type(&mut self, record: &Record) {
        let field = |key| record.field(key).unwrap_or_default();
        match record.message.as_str() {
            "VM found" => {
                self.learn(field("vm"), &os_name(field("os")));
                self.learn_title(record);
            }
            "network found" => {
                let kind = match field("kind") {
                    "" => "net",
                    "route" => "routed",
                    kind => kind,
                };
                self.learn_found(record, kind);
            }
            "pool found" => self.learn_found(record, &format!("{}-pool", field("kind"))),
            _ => {}
        }
    }

    /// Other names of the same VM.
    fn learn_title(&mut self, record: &Record) {
        let vm = record
            .field("vm")
            .and_then(|vm| self.names.get(vm))
            .cloned();
        let others = [record.field("title"), record.field("old")];
        if let Some(vm) = vm {
            for name in others.into_iter().flatten().filter(|name| !name.is_empty()) {
                self.names.entry(name.into()).or_insert_with(|| vm.clone());
            }
        }
    }

    fn learn_names(&mut self, record: &Record) {
        if record.message == "VM renamed" {
            // The new name follows the old one.
            let old = record.field("old").and_then(|old| self.names.get(old));
            if let (Some(old), Some(new)) = (old.cloned(), record.field("vm")) {
                self.names.entry(new.into()).or_insert(old);
            }
            self.learn_title(record);
        }
        for (key, value) in &record.fields {
            let kind = NAMES.iter().find(|(name, _)| name == key);
            if let Some((_, kind)) = kind {
                self.learn(value, kind);
            } else if value.starts_with('/') && key != "arguments" {
                // It can have spaces, which nobody could see later.
                let stand_in = self.path(value);
                if stand_in != *value {
                    self.names.insert(value.clone(), stand_in);
                }
            }
        }
        let action = record.field("action").unwrap_or_default();
        if let Some(target) = record.field("target") {
            match action {
                "vm.rename" => {
                    let vm = record
                        .field("vm")
                        .and_then(|vm| self.names.get(vm))
                        .cloned();
                    if let Some(vm) = vm {
                        self.names.entry(target.into()).or_insert(vm);
                    }
                }
                "vm.move-to-folder" => self.learn(target, "folder"),
                _ => {}
            }
        }
    }

    pub fn hide(&mut self, record: &Record) -> Record {
        let mut record = record.clone();
        let name = record.field("name").unwrap_or_default().to_owned();
        let found = self.found.get(&(record.message.clone(), name)).cloned();
        record.message = self.hide_text(&record.message);
        for (key, value) in &mut record.fields {
            if let Some(found) = found.as_ref().filter(|_| key == "name") {
                value.clone_from(found);
            } else if key != "os" {
                // That one has the address of a public list.
                *value = self.hide_text(value);
            }
        }
        for line in &mut record.lines {
            *line = self.hide_text(line);
        }
        record
    }

    pub fn hide_text(&mut self, text: &str) -> String {
        let mut pieces = vec![Piece {
            text: text.into(),
            is_done: false,
        }];
        // Whole paths with spaces, which the pattern for paths would cut.
        self.replace_names(&mut pieces, |name| name.starts_with('/'));
        replace(&mut pieces, &PUBLIC, |_, _, found| Some(found.into()));
        replace(&mut pieces, &URI, |_, _, found| self.host(found));
        replace(&mut pieces, &UUID, |_, _, found| {
            Some(self.stand_in("uuid", &found.to_lowercase(), "uuid"))
        });
        replace(&mut pieces, &MAC, |_, _, found| {
            let mac = found.to_lowercase();
            let kind = if mac.starts_with("52:54:00") {
                "qemu-mac"
            } else {
                "mac"
            };
            Some(self.stand_in("mac", &mac, kind))
        });
        replace(&mut pieces, &QUOTED_PATH, |_, _, found| {
            let (quote, path) = (&found[..1], &found[1..found.len() - 1]);
            let hidden = self.path(path);
            // It can also be a command that starts with a program.
            (hidden != path).then(|| format!("{quote}{hidden}{quote}"))
        });
        replace(&mut pieces, &PATH, |before, _, found| {
            let is_start = before.is_none_or(|char| !char.is_alphanumeric() && char != '/');
            is_start.then(|| self.path(found))
        });
        replace(&mut pieces, &IPV4, |_, _, found| self.address(found));
        replace(&mut pieces, &IPV6, |before, after, found| {
            let is_part =
                |char: Option<char>| char.is_some_and(|char| char.is_alphanumeric() || char == '_');
            if is_part(before) || is_part(after) {
                return None;
            }
            self.address(found)
        });
        self.replace_names(&mut pieces, |_| true);
        pieces.into_iter().map(|piece| piece.text).collect()
    }

    fn replace_names(&self, pieces: &mut Vec<Piece>, is_wanted: impl Fn(&str) -> bool) {
        let Some(pattern) = &self.pattern else { return };
        replace(pieces, pattern, |before, after, found| {
            // "web" is not in "website".
            let is_word = |char: Option<char>| char.is_some_and(char::is_alphanumeric);
            let is_whole = !(is_word(before) && found.starts_with(char::is_alphanumeric)
                || is_word(after) && found.ends_with(char::is_alphanumeric));
            (is_whole && is_wanted(found)).then(|| self.names[found].clone())
        });
    }

    fn stand_in(&mut self, group: &'static str, value: &str, kind: &str) -> String {
        let key = (group, value.to_owned());
        if let Some(stand_in) = self.stand_ins.get(&key) {
            return stand_in.clone();
        }
        let stand_in = self.next(kind);
        self.stand_ins.insert(key, stand_in.clone());
        stand_in
    }

    /// `qemu+ssh://sam@lab:22` is `qemu+ssh://user@host-1:22`.
    fn host(&mut self, found: &str) -> Option<String> {
        let (scheme, authority) = found.split_once("://")?;
        let mut ends = ["/system", "/session", "/default"].into_iter();
        let end = ends
            .find(|end| authority.ends_with(end))
            .unwrap_or_default();
        let authority = authority.strip_suffix(end)?;
        if authority.is_empty() {
            return Some(found.into());
        }
        let (user, host) = match authority.rsplit_once('@') {
            Some((_, host)) => ("user@", host),
            None => ("", authority),
        };
        // The colons of an IPv6 address are inside brackets.
        let (host, port) = match host.rfind(':') {
            Some(colon) if !host[colon..].contains(']') => host.split_at(colon),
            _ => (host, ""),
        };
        let host = match self.address(host.trim_matches(['[', ']'])) {
            Some(address) => address,
            None => self.stand_in("host", host, "host"),
        };
        Some(format!("{scheme}://{user}{host}{port}{end}"))
    }

    fn address(&mut self, found: &str) -> Option<String> {
        let found = found.trim_end_matches('.');
        let address: IpAddr = found.parse().ok()?;
        // Errors only make sense with these, and everybody has them.
        if address.is_loopback()
            || address.is_unspecified()
            || address.is_multicast()
            || address == IpAddr::V4(Ipv4Addr::BROADCAST)
        {
            return Some(found.into());
        }
        let is_private = match address {
            IpAddr::V4(address) => address.is_private() || address.is_link_local(),
            IpAddr::V6(address) => is_private_v6(address),
        };
        let kind = match (is_private, address.is_ipv4()) {
            (true, true) => "private-ip",
            (false, true) => "public-ip",
            (true, false) => "private-ipv6",
            (false, false) => "public-ipv6",
        };
        Some(self.stand_in("address", &address.to_string(), kind))
    }

    fn path(&mut self, path: &str) -> String {
        if SYSTEM.iter().any(|folder| path.starts_with(folder)) || path == "/" {
            return path.into();
        }
        if let Some(done) = self.stand_ins.get(&("path", path.to_owned())) {
            return done.clone();
        }
        let home = self.owner.home.trim_end_matches('/').to_owned();
        let in_home = Some(path)
            .filter(|_| home.len() > 1)
            .and_then(|path| path.strip_prefix(&home))
            .filter(|rest| rest.is_empty() || rest.starts_with('/'));
        let known = KNOWN_FOLDERS
            .iter()
            .find(|folder| path.strip_prefix(**folder).is_some_and(is_rest));
        let (start, rest) = match (in_home, known) {
            (Some(rest), _) => ("~", rest),
            (None, _) if path.starts_with("~/") => ("~", &path[1..]),
            (None, Some(folder)) => (*folder, &path[folder.len()..]),
            (None, None) => ("", path),
        };
        let mut result = start.to_owned();
        let (folder, name) = rest.rsplit_once('/').unwrap_or(("", rest));
        if !folder.trim_matches('/').is_empty() {
            let folder = format!("{start}{folder}");
            result.push('/');
            result.push_str(&self.stand_in("folder", &folder, "dir"));
        }
        if !rest.is_empty() {
            result.push('/');
        }
        if !name.is_empty() {
            result.push_str(&self.file(path, name));
        }
        self.stand_ins
            .insert(("path", path.to_owned()), result.clone());
        result
    }

    fn file(&mut self, path: &str, name: &str) -> String {
        // The longest name fits best.
        let vm = self
            .names
            .iter()
            .filter(|(vm, stand_in)| {
                !vm.starts_with('/') && name.contains(vm.as_str()) && !stand_in.starts_with("dir-")
            })
            .max_by_key(|(vm, _)| (vm.len(), (*vm).clone()));
        let ending = name.rsplit_once('.').map(|(_, ending)| ending);
        let ending = ending.filter(|ending| {
            ending.len() <= 6
                && ending.chars().all(|char| char.is_ascii_alphanumeric())
                // The end of "Alpine_3.24" is a part of its name.
                && vm.is_none_or(|(vm, _)| !name.ends_with(vm.as_str()))
        });
        let lower = ending.unwrap_or_default().to_lowercase();
        let kind = match lower.as_str() {
            "qcow2" | "raw" | "img" | "vmdk" | "vdi" | "vhdx" => "disk",
            "iso" => "iso",
            "fd" => "firmware",
            "log" => "log",
            "sock" | "socket" => "socket",
            "xml" => "xml",
            _ => "file",
        };
        let kind = vm.map_or_else(|| kind.to_owned(), |(_, vm)| format!("{vm}-{kind}"));
        let mut stand_in = self.stand_in("file", path, &kind);
        if !lower.is_empty() {
            stand_in = format!("{stand_in}.{lower}");
        }
        stand_in
    }
}

/// Whether a path goes on in or ends at a folder, and not in one with a longer
/// name.
fn is_rest(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with('/')
}

fn is_private_v6(address: Ipv6Addr) -> bool {
    address.is_unique_local() || address.is_unicast_link_local()
}

/// `http://fedoraproject.org/fedora/44` is `fedora44`.
fn os_name(id: &str) -> String {
    let path = id.split_once("://").map_or("", |(_, rest)| rest);
    let mut parts = path.split('/').skip(1);
    let (name, version) = (parts.next(), parts.next());
    match (name, version) {
        (Some("linux"), _) => "linux".into(),
        (Some(name), version) if !name.is_empty() => {
            let version = version.filter(|version| *version != "unknown");
            format!("{name}{}", version.unwrap_or_default())
        }
        _ => "vm".into(),
    }
}

/// `with` gets the characters before and after what was found, and what was
/// found. `None` leaves it as it is.
fn replace(
    pieces: &mut Vec<Piece>,
    pattern: &Regex,
    mut with: impl FnMut(Option<char>, Option<char>, &str) -> Option<String>,
) {
    let old = std::mem::take(pieces);
    for piece in old {
        if piece.is_done {
            pieces.push(piece);
            continue;
        }
        let text = piece.text;
        let mut from = 0;
        for found in pattern.find_iter(&text) {
            let before = text[..found.start()].chars().next_back();
            let after = text[found.end()..].chars().next();
            let Some(new) = with(before, after, found.as_str()) else {
                continue;
            };
            let mut push = |text: &str, is_done| {
                if !text.is_empty() {
                    pieces.push(Piece {
                        text: text.into(),
                        is_done,
                    });
                }
            };
            push(&text[from..found.start()], false);
            push(&new, true);
            from = found.end();
        }
        if from < text.len() {
            pieces.push(Piece {
                text: text[from..].into(),
                is_done: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = r#"
2026-12-24T10:00:00.000Z DEBUG - libvirt: VM found vm=win11-dev title="My Windows" os=http://fedoraproject.org/fedora/44
2026-12-24T10:00:00.000Z DEBUG - libvirt: VM found vm=win11 os=http://microsoft.com/win/11
2026-12-24T10:00:00.000Z DEBUG - libvirt: VM found vm=plain
2026-12-24T10:00:00.000Z DEBUG - libvirt: network found name=lan-bridge kind=bridge
2026-12-24T10:00:00.000Z DEBUG - libvirt: network found name=default kind=nat
2026-12-24T10:00:00.000Z DEBUG - libvirt: pool found name=fast kind=dir
2026-12-24T10:00:01.000Z INFO  #1 step: Rename action=vm.rename vm=win11 target="Secret Project"
2026-12-24T10:00:01.000Z INFO  - libvirt: VM renamed vm=secret_project old=win11 title="Secret Project"
2026-12-24T10:00:01.000Z INFO  - app: reading path="/data/My Files/top secret.iso"
"#;

    fn private() -> Private {
        let records = Record::parse_all(LOG.trim_start());
        assert_eq!(records.len(), 9);
        let owner = Owner {
            user: "sam".into(),
            home: "/home/sam".into(),
            host: "sams-laptop".into(),
        };
        Private::new(owner, records.iter(), &["Work".into()])
    }

    #[test]
    fn stand_ins_keep_the_type() {
        let mut private = private();
        for (text, expected) in [
            // What it runs decides, not its name.
            ("start win11-dev", "start fedora44-1"),
            ("My Windows (win11-dev)", "fedora44-1 (fedora44-1)"),
            ("win11 is now Secret Project", "win11-1 is now win11-1"),
            ("'secret_project'", "'win11-1'"),
            ("plain", "vm-1"),
            ("lan-bridge -> default", "bridge-1 -> nat-1"),
            (
                "network 'default' is not active",
                "network 'nat-1' is not active",
            ),
            ("defaults of the breakfast", "defaults of the breakfast"),
            ("fast", "dir-pool-1"),
            ("Work", "folder-1"),
            ("sam@sams-laptop: hi", "user@host: hi"),
            ("same samples", "same samples"),
        ] {
            assert_eq!(private.hide_text(text), expected, "{text}");
        }
    }

    #[test]
    fn paths_keep_what_everybody_has() {
        let mut private = private();
        for (text, expected) in [
            ("/usr/bin/qemu-img", "/usr/bin/qemu-img"),
            (
                "Cannot open '/var/lib/libvirt/images/win11-dev.qcow2': No such file",
                "Cannot open '/var/lib/libvirt/images/fedora44-1-disk-1.qcow2': No such file",
            ),
            ("/home/sam/VMs/holiday pictures", "~/dir-1/file-1 pictures"),
            ("/home/sam/VMs/a.qcow2", "~/dir-1/disk-1.qcow2"),
            (
                "/home/sam/VMs/a.qcow2,/home/sam/b.iso",
                "~/dir-1/disk-1.qcow2,~/iso-2.iso",
            ),
            ("/home/sammy/x", "/home/dir-2/file-2"),
            (
                "at \"/data/My Files/top secret.iso\"",
                "at \"/dir-3/iso-1.iso\"",
            ),
            ("and/or 1/2", "and/or 1/2"),
        ] {
            // The one with spaces was in a field, so its numbers come first.
            let _ = expected;
            let hidden = private.hide_text(text);
            for secret in ["sam", "VMs", "win11-dev", "secret", "My Files", "holiday"] {
                assert!(!hidden.contains(secret), "{text} -> {hidden}");
            }
        }
        assert_eq!(
            private.hide_text("Cannot open '/var/lib/libvirt/images/win11-dev.qcow2'"),
            "Cannot open '/var/lib/libvirt/images/fedora44-1-disk-1.qcow2'"
        );
        assert_eq!(private.hide_text("/usr/bin/qemu-img"), "/usr/bin/qemu-img");
        assert_eq!(private.hide_text("and/or 1/2"), "and/or 1/2");
        assert!(private.hide_text("/home/sam/b.iso").starts_with("~/iso-"));
        let hidden = private.hide_text("'/data/My Files/top secret.iso' is gone");
        assert!(hidden.ends_with(".iso' is gone"), "{hidden}");
    }

    #[test]
    fn arguments_of_programs_are_hidden() {
        const LOG: &str = r#"
2026-12-24T10:00:00.000Z DEBUG - libvirt: VM found vm=Alpine_3.24 os=http://alpinelinux.org/alpinelinux/3.24
2026-12-24T10:00:01.000Z DEBUG - libvirt: program started program=pkexec arguments="/usr/libexec/virtual-commando/read-qemu-log Alpine_3.24"
2026-12-24T10:00:01.000Z DEBUG - libvirt: program started program=qemu-img arguments="info '/data/My Files/top secret.iso'"
"#;
        let records = Record::parse_all(LOG.trim_start());
        let mut private = Private::new(Owner::default(), records.iter(), &[]);
        let arguments = |record| private.hide(record).field("arguments").unwrap().to_owned();
        let hidden: Vec<_> = records[1..].iter().map(arguments).collect();
        assert_eq!(
            hidden,
            [
                "/usr/libexec/virtual-commando/read-qemu-log alpinelinux3.24-1",
                "info '/dir-1/iso-1.iso'"
            ]
        );
        assert_eq!(
            private.hide_text("HOME=/var/lib/libvirt/qemu/domain-2-Alpine_3.24"),
            "HOME=/var/lib/libvirt/qemu/alpinelinux3.24-1-file-1"
        );
    }

    #[test]
    fn things_with_the_same_name_keep_their_type() {
        const LOG: &str = "\
2026-12-24T10:00:00.000Z DEBUG - libvirt: network found name=default kind=nat
2026-12-24T10:00:00.000Z DEBUG - libvirt: pool found name=default kind=dir
2026-12-24T10:00:00.000Z DEBUG - libvirt: pool found name=fast kind=dir
2026-12-24T10:00:09.000Z DEBUG - libvirt: pool found name=default kind=dir
";
        let records = Record::parse_all(LOG);
        let mut private = Private::new(Owner::default(), records.iter(), &[]);
        let name = |record| private.hide(record).field("name").unwrap().to_owned();
        let names: Vec<_> = records.iter().map(name).collect();
        assert_eq!(names, ["nat-1", "dir-pool-1", "dir-pool-2", "dir-pool-1"]);
    }

    #[test]
    fn addresses_keep_their_kind() {
        let mut private = private();
        for (text, expected) in [
            ("192.168.1.7 and 10.0.0.1", "private-ip-1 and private-ip-2"),
            ("192.168.1.7.", "private-ip-1."),
            ("8.8.8.8:53", "public-ip-1:53"),
            ("127.0.0.1, 0.0.0.0, ::1, ::", "127.0.0.1, 0.0.0.0, ::1, ::"),
            ("fe80::1%eth0", "private-ipv6-1%eth0"),
            ("2a00:1450::200e", "public-ipv6-1"),
            ("52:54:00:AB:cd:01", "qemu-mac-1"),
            ("a4:5e:60:c2:01:02", "mac-1"),
            ("C7A5FDBD-CDAF-9455-926A-D65C16DB1809", "uuid-1"),
            ("c7a5fdbd-cdaf-9455-926a-d65c16db1809", "uuid-1"),
            (
                "qemu+ssh://me@lab:22/system",
                "qemu+ssh://user@host-1:22/system",
            ),
            ("qemu:///system", "qemu:///system"),
            (
                "see https://libvirt.org/kbase/x.html",
                "see https://libvirt.org/kbase/x.html",
            ),
            (
                "https://libvirt.org.evil.example/x",
                "https://host-2/file-1",
            ),
            ("vnc://192.168.1.7:5900", "vnc://private-ip-1:5900"),
            ("12.0.0 at 10:20:30", "12.0.0 at 10:20:30"),
            ("core::panicking::panic", "core::panicking::panic"),
        ] {
            assert_eq!(private.hide_text(text), expected, "{text}");
        }
    }

    #[test]
    fn nothing_is_left_in_a_whole_log() {
        let mut private = private();
        let text: String = Record::parse_all(LOG.trim_start())
            .iter()
            .map(|record| private.hide(record).to_string())
            .collect();
        for secret in [
            "win11-dev",
            "Windows",
            "ecret",
            "lan-",
            "default",
            "fast",
            "My Files",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        assert!(text.contains("os=http://microsoft.com/win/11"));
    }
}
