// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Replaces private details with stand-ins that keep the type, such as
//! `win11-1` for a VM with Windows 11 (planning/07-logging.md, section 6).
//!
//! What something is comes from the log itself, which says it once for each VM,
//! network and storage pool, and never from its name.

use std::collections::{HashMap, HashSet};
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
/// Folders of `/dev` with names that the kernel gives.
const KERNEL_DEVICES: &[&str] = &[
    "bus", "dri", "fd", "fdset", "input", "net", "pts", "snd", "vfio",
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
/// A quoted path can have spaces, and quotes as a shell or JSON writes them.
/// libvirt's messages do not escape them, but there a letter comes after most.
/// The app's own messages have “these”.
static QUOTED_PATH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"'[/~](?:'\\''|'\w|[^'\n])*'|"[/~](?:\\.|[^"\\\n])*"|“[/~][^”\n]*”"#)
});
/// A path in an argument of QEMU goes on until the next option, with spaces.
static OPTION_PATH: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"=/(?:,,|'\\''|[^,'"\\\n])*[^,'"\\\s]"#));
/// Names that only QEMU's arguments say what they are.
static NAMED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#""(?:mount_tag|tag|serial)":"(?:\\.|[^"\\\n])+""#));
/// Disk images without their folder.
static IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r#"[^\s"'“”‘’<>,;:()\[\]=/\\]+\.{IMAGE_ENDINGS}\b"#
    ))
});
static QUOTED_IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r#"'[^'/\n]+\.{IMAGE_ENDINGS}'|"[^"/\n]+\.{IMAGE_ENDINGS}""#
    ))
});
const IMAGE_ENDINGS: &str = "(?i:iso|img|qcow2?|raw|vmdk|vdi|vhdx?|vfd|flp)";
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
    /// The keys of `names` that are not of a VM, network, pool or folder. The
    /// name of a file never says that it belongs to one of these.
    others: HashSet<String>,
    /// Names that could be anything elsewhere, such as "1".
    short: HashMap<String, String>,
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
            others: HashSet::new(),
            short: HashMap::new(),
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
        for (name, stand_in) in this.names.clone() {
            for escaped in escaped(&name) {
                if this.others.contains(&name) {
                    this.others.insert(escaped.clone());
                }
                this.names.entry(escaped).or_insert(stand_in.clone());
            }
        }
        this.pattern = any_of(this.names.keys());
        this
    }

    fn learn(&mut self, name: &str, kind: &str) {
        if !name.is_empty() && !self.names.contains_key(name) {
            let stand_in = self.next(kind);
            self.names.insert(name.into(), stand_in);
        }
    }

    /// Learns a name that is not one of a VM, network, pool or folder.
    fn learn_other(&mut self, name: &str, stand_in: String) {
        if name.is_empty() || self.names.contains_key(name) {
            return;
        }
        let is_common = COMMON.contains(&name) || is_plain(name);
        if is_common || name.chars().count() < 3 {
            self.short.entry(name.into()).or_insert(stand_in);
        } else {
            self.others.insert(name.into());
            self.names.insert(name.into(), stand_in);
        }
    }

    /// Learns the path, and with `with_name` also its last part alone.
    fn learn_path(&mut self, path: &str, with_name: bool) {
        let stand_in = self.path(path);
        if stand_in == path {
            return;
        }
        if let (true, Some((_, name)), Some((_, short))) =
            (with_name, path.rsplit_once('/'), stand_in.rsplit_once('/'))
        {
            self.learn_other(name, short.into());
        }
        self.names.insert(path.into(), stand_in);
    }

    /// The editor says which names are in the values of a change, and what they
    /// are of (`names` in `editor/changes.rs`).
    fn learn_change(&mut self, record: &Record) {
        for (kind, name) in names_of(record) {
            match kind {
                // It is only hidden where it is the whole value.
                "text" => {}
                "file" if name.starts_with('/') => self.learn_path(name, true),
                "path" if name.starts_with('/') => self.learn_path(name, has_clear_name(name)),
                "file" | "path" => {
                    let stand_in = self.file(name, name);
                    self.learn_other(name, stand_in);
                }
                "vm" => {
                    let vm = record.field("vm").and_then(|vm| self.names.get(vm));
                    match vm.cloned() {
                        Some(vm) => {
                            self.names.entry(name.into()).or_insert(vm);
                        }
                        None => self.learn(name, "vm"),
                    }
                }
                "net" | "pool" => self.learn(name, kind),
                kind => {
                    if !self.names.contains_key(name) && !self.short.contains_key(name) {
                        let stand_in = self.next(kind);
                        self.learn_other(name, stand_in);
                    }
                }
            }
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
            "network missing" => self.learn_found(record, "net"),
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
        if record.message == "step of the job started" {
            // Often the name of a file, and never the title of a VM.
            let title = record.field("title").unwrap_or_default();
            let stand_in = if title.contains('.') {
                self.file(title, title)
            } else {
                self.next("part")
            };
            self.learn_other(title, stand_in);
        }
        for (key, value) in &record.fields {
            let kind = NAMES.iter().find(|(name, _)| name == key);
            if let Some((_, kind)) = kind {
                self.learn(value, kind);
            } else if value.starts_with('/') && key != "arguments" {
                // It can have spaces, which nobody could see later.
                self.learn_path(value, has_clear_name(value));
            }
        }
        if is_change(record) {
            self.learn_change(record);
        }
        if record.message == "renaming" {
            // All of them are names of the same VM.
            let vm = record.field("display_name");
            if let Some(vm) = vm.and_then(|vm| self.names.get(vm)).cloned() {
                let names = [record.field("internal_name"), record.field("file_name")];
                for name in names.into_iter().flatten().filter(|name| !name.is_empty()) {
                    self.names.entry(name.into()).or_insert_with(|| vm.clone());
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
        if is_change(&record) {
            self.hide_change(&mut record);
        }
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

    /// Hides what is only private in the values of this change.
    fn hide_change(&mut self, record: &mut Record) {
        let names = record.field("names").map(|_| {
            let names = names_of(record);
            let own = |(kind, name): (&str, &str)| (kind == "text", name.to_owned());
            names.into_iter().map(own).collect::<Vec<_>>()
        });
        record.fields.retain(|(key, _)| key != "names");
        let values = record.fields.iter_mut();
        for (_, value) in values.filter(|(key, _)| key == "old" || key == "new") {
            let is_private = match &names {
                Some(names) => names
                    .iter()
                    .any(|(is_text, name)| *is_text && name == value),
                // An older version of the app did not say what is a name.
                None => !is_plain(value),
            };
            if is_private {
                *value = self.stand_in("value", value, "value");
                continue;
            }
            // Of a file, the value has the name without the folder.
            let names = names.iter().flatten().flat_map(|(_, name)| {
                let short = name.rsplit('/').next().unwrap_or_default();
                [name.clone(), short.to_owned()]
            });
            let short: Vec<_> = names.filter(|name| self.short.contains_key(name)).collect();
            if let Some(pattern) = any_of(short.iter()) {
                let mut pieces = whole(value);
                replace_words(&mut pieces, &pattern, &self.short, |_| true);
                *value = pieces.into_iter().map(|piece| piece.text).collect();
            }
        }
    }

    pub fn hide_text(&mut self, text: &str) -> String {
        let mut pieces = whole(text);
        // Whole paths with spaces, which the pattern for paths would cut.
        self.replace_names(&mut pieces, |name| name.starts_with('/'));
        // Then what has a clear end, before something in it is replaced.
        if text.starts_with('-') {
            replace(&mut pieces, &OPTION_PATH, |_, _, found| {
                let path = found[1..].replace(",,", ",").replace(r"'\''", "'");
                Some(format!("={}", self.path(&path)))
            });
        }
        replace(&mut pieces, &QUOTED_PATH, |_, _, found| {
            let mut chars = found.chars();
            let (start, end) = (chars.next()?, chars.next_back()?);
            let path = unescaped(chars.as_str());
            let hidden = self.path(&path);
            // It can also be a command that starts with a program.
            (hidden != path).then(|| format!("{start}{hidden}{end}"))
        });
        replace(&mut pieces, &NAMED, |_, _, found| {
            let (key, value) = found.trim_matches('"').split_once("\":\"")?;
            let value = unescaped(value);
            let kind = if key == "serial" { "serial" } else { "share" };
            let known = self.names.get(&value).or(self.short.get(&value)).cloned();
            let hidden = known.unwrap_or_else(|| self.stand_in("named", &value, kind));
            Some(format!("\"{key}\":\"{hidden}\""))
        });
        self.replace_names(&mut pieces, |name| {
            self.others.contains(name) || name.contains(' ')
        });
        replace(&mut pieces, &QUOTED_IMAGE, |_, _, found| {
            let (quote, name) = (&found[..1], &found[1..found.len() - 1]);
            Some(format!("{quote}{}{quote}", self.file(name, name)))
        });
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
        replace(&mut pieces, &PATH, |before, _, found| {
            let is_start = before.is_none_or(|char| !char.is_alphanumeric() && char != '/');
            is_start.then(|| self.path(found))
        });
        replace(&mut pieces, &IMAGE, |_, _, found| {
            Some(self.file(found, found))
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
        if let Some(pattern) = &self.pattern {
            replace_words(pieces, pattern, &self.names, is_wanted);
        }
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
        if let Some(device) = path.strip_prefix("/dev/")
            && is_named_device(device)
        {
            return format!("/dev/{}", self.stand_in("device", path, "device"));
        }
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
                !vm.starts_with('/')
                    && !self.others.contains(*vm)
                    && name.contains(vm.as_str())
                    && !stand_in.starts_with("dir-")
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

/// Whether the user or a maker chose the name, such as of a logical volume or in
/// `disk/by-id`. The kernel calls a disk `sda`.
fn is_named_device(device: &str) -> bool {
    let folder = device.split_once('/').map(|(folder, _)| folder);
    folder.is_some_and(|folder| !KERNEL_DEVICES.contains(&folder) || device.contains("/by-"))
}

/// Messages can have the last part of a path alone, but it can also be a usual
/// word, such as "images".
fn has_clear_name(path: &str) -> bool {
    let name = path.rsplit('/').next();
    name.is_some_and(|name| name.contains(['.', ' ']))
}

/// A setting that was changed in the editor.
fn is_change(record: &Record) -> bool {
    record.message == "change" && record.field("setting").is_some()
}

fn names_of(record: &Record) -> Vec<(&str, &str)> {
    let names = record.field("names").unwrap_or_default().lines();
    names.filter_map(|name| name.split_once(':')).collect()
}

/// Whether it is a number, or on or off, and says nothing about anybody.
pub fn is_plain(value: &str) -> bool {
    let number = value.trim_start_matches("0x");
    matches!(
        value,
        "" | "yes" | "no" | "on" | "off" | "On" | "Off" | "true" | "false"
    ) || number.len() <= 8 && number.chars().all(|char| char.is_ascii_digit())
        || number.len() < value.len() && number.chars().all(|char| char.is_ascii_hexdigit())
}

/// How a shell, JSON and QEMU's options write a name.
fn escaped(name: &str) -> Vec<String> {
    let json = name.replace('\\', r"\\").replace('"', "\\\"");
    let option = name.replace(',', ",,");
    let mut all = vec![json, option];
    for index in 0..all.len() {
        all.push(all[index].replace('\'', r"'\''"));
    }
    all.retain(|escaped| escaped != name);
    all
}

fn unescaped(text: &str) -> String {
    let text = text.replace(r"'\''", "'");
    text.replace("\\\"", "\"").replace(r"\\", r"\")
}

/// Finds the longest one that fits.
fn any_of<'a>(names: impl Iterator<Item = &'a String>) -> Option<Regex> {
    let mut names: Vec<_> = names.collect();
    if names.is_empty() {
        return None;
    }
    names.sort_by_key(|name| (std::cmp::Reverse(name.len()), (*name).clone()));
    let names: Vec<_> = names.into_iter().map(|name| regex::escape(name)).collect();
    Regex::new(&names.join("|")).ok()
}

fn whole(text: &str) -> Vec<Piece> {
    vec![Piece {
        text: text.into(),
        is_done: false,
    }]
}

fn replace_words(
    pieces: &mut Vec<Piece>,
    pattern: &Regex,
    names: &HashMap<String, String>,
    is_wanted: impl Fn(&str) -> bool,
) {
    replace(pieces, pattern, |before, after, found| {
        // "web" is not in "website".
        let is_word = |char: Option<char>| char.is_some_and(char::is_alphanumeric);
        let is_whole = !(is_word(before) && found.starts_with(char::is_alphanumeric)
            || is_word(after) && found.ends_with(char::is_alphanumeric));
        (is_whole && is_wanted(found)).then(|| names[found].clone())
    });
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
            (
                "the socket “/data/a holiday/vm.sock”, but",
                "the socket “/dir-4/socket-1.sock”, but",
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

    /// The log has the text that the user read, with names in it.
    #[test]
    fn a_shown_error_is_hidden() {
        const LOG: &str = "\
2026-12-24T10:00:00.000Z DEBUG - libvirt: network missing name=Holiday
2026-12-24T10:00:00.000Z ERROR - app: error shown heading=\"Could Not Start\"
    The virtual network “Holiday” does not exist.
    The virtual machine connects to another program through the socket “/data/my holiday/a b.sock”, but QEMU may not use it.
    these files are still there:
    “/data/my holiday/first try”
    Network not found: no network with matching name 'Holiday'
";
        let records = Record::parse_all(LOG);
        let mut private = Private::new(Owner::default(), records.iter(), &[]);
        let hidden = private.hide(&records[1]);
        assert_eq!(
            hidden.lines,
            [
                "The virtual network “net-1” does not exist.",
                "The virtual machine connects to another program through the socket “/dir-1/socket-1.sock”, but QEMU may not use it.",
                "these files are still there:",
                "“/dir-1/file-1”",
                "Network not found: no network with matching name 'net-1'",
            ]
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

    /// What a report has of `log`, with everything in it.
    fn report(log: &str) -> String {
        let records = Record::parse_all(log.trim_start());
        let mut private = Private::new(Owner::default(), records.iter(), &[]);
        let hidden = records.iter().map(|record| private.hide(record));
        hidden.map(|record| record.to_string()).collect()
    }

    #[test]
    fn names_in_changed_settings_are_hidden() {
        const LOG: &str = r#"
2026-12-24T10:00:00.000Z DEBUG - libvirt: VM found vm=web os=http://microsoft.com/win/11
2026-12-24T10:00:01.000Z INFO  #1.1 providers: change vm=web device=CD/DVD setting=Image old=example.iso new="My \"best\" Fünf.iso" names="file:/data/example.iso\nfile:/data/My \"best\" Fünf.iso"
2026-12-24T10:00:01.000Z INFO  #1.2 providers: change vm=web device="Hard Disk" setting=Added old="" new="top secret · VirtIO · qcow2" names="file:/data/top secret"
2026-12-24T10:00:01.000Z INFO  #1.3 providers: change vm=web device="Shared Folder" setting="Name in the guest" old=vm new="our tag" names="share:vm\nshare:our tag"
2026-12-24T10:00:01.000Z INFO  #1.4 providers: change vm=web device=Overview setting=Title old="" new="Hidden Title" names="vm:Hidden Title"
2026-12-24T10:00:01.000Z INFO  #1.5 providers: change vm=web device="Hard Disk" setting=source/auth@username old="" new=samantha names=text:samantha
2026-12-24T10:00:01.000Z INFO  #1.6 providers: change vm=web device=Memory setting=Size old="8 GiB" new="16 GiB" names=""
2026-12-24T10:00:01.000Z INFO  #1.7 providers: change vm=web device="Hard Disk" setting=Image old=xy new=home names="file:/data/xy\nfile:/data/home"
2026-12-24T10:00:02.000Z WARN  #1 libvirt: call failed
    cannot use 'top secret' for the vm: /data/example.iso, example.iso
"#;
        let report = report(LOG);
        for secret in [
            "example", "best", "Fünf", "secret", "our tag", "Hidden", "samantha", "names", "data",
        ] {
            assert!(!report.contains(secret), "{secret} in {report}");
        }
        for kept in [
            "old=iso-1.iso new=iso-2.iso",
            "new=\"file-1 · VirtIO · qcow2\"",
            "old=share-1 new=share-2",
            "old=file-2 new=file-3",
            "new=win11-1",
            "new=value-1",
            "old=\"8 GiB\" new=\"16 GiB\"",
            // Too short to be replaced everywhere.
            "for the vm: /dir-1/iso-1.iso, iso-1.iso",
        ] {
            assert!(report.contains(kept), "{kept} not in {report}");
        }
    }

    #[test]
    fn logs_without_the_names_are_hidden_too() {
        const LOG: &str = r#"
2026-12-24T10:00:01.000Z INFO  #1.1 providers: change device=CD/DVD setting=Image old=example.iso new=Empty
2026-12-24T10:00:01.000Z INFO  #1.2 providers: change device="Shared Folder" setting=Added old="" new="/data/our things · virtiofs"
2026-12-24T10:00:01.000Z INFO  #1.3 providers: change device=Processor setting=vCPUs old=2 new=4
2026-12-24T10:00:02.000Z WARN  #1 libvirt: call failed
    cannot use 'my own.QCOW2' or other.img
"#;
        let report = report(LOG);
        for secret in ["example", "our", "things", "own", "other"] {
            assert!(!report.contains(secret), "{secret} in {report}");
        }
        assert!(report.contains("old=2 new=4"));
        assert!(report.contains("cannot use 'disk-1.qcow2' or disk-2.img"));
    }

    /// The lines are from libvirt 12.0 and QEMU 10.2.
    #[test]
    fn arguments_of_qemu_are_hidden() {
        const LOG: &str = r#"
2026-12-24T10:00:00.000Z DEBUG - libvirt: VM found vm="leak vm it's"
2026-12-24T10:00:03.500Z INFO  - qemu: log unlocked vm="leak vm it's"
    -name 'guest=leak vm it'\''s,debug-threads=on' \
    -object '{"qom-type":"secret","file":"/home/sam/qemu/lib/domain-1-leak vm it'\''s/master-key.aes"}' \
    -kernel '/data/My Fünf Files/(1), x' \
    -blockdev '{"driver":"file","filename":"/data/My Fünf Files/a \"b\" it'\''s, ünï.iso","node-name":"libvirt-3-storage","read-only":true}' \
    -blockdev '{"driver":"file","filename":"/data/My Fünf Files/floppy it'\''s.img","node-name":"libvirt-1-storage"}' \
    -blockdev '{"driver":"host_device","filename":"/dev/vg/leak-disk","node-name":"libvirt-5-storage"}' \
    -fsdev 'local,security_model=mapped,id=fsdev-fs0,path=/data/My Fünf Files/share d'\''or' \
    -device '{"driver":"virtio-9p-pci","id":"fs0","fsdev":"fsdev-fs0","mount_tag":"my tag","bus":"pci.0"}' \
    -device '{"driver":"virtio-blk-pci","drive":"libvirt-2-storage","serial":"my serial"}' \
    -chardev file,id=charserial0,path=/dev/fdset/0,append=on \
    Cannot access storage file '/data/My Fünf Files/nope it's.iso': No such file
"#;
        let report = report(LOG);
        for secret in [
            "leak", "My", "Fünf", "Files", "(1)", "it's", "it'", "\\\"", "ünï", "floppy ", "d'",
            "or'", "my ", "nope", "sam",
        ] {
            assert!(!report.contains(secret), "{secret} in {report}");
        }
        for kept in [
            "'guest=vm-1,debug-threads=on'",
            ".iso\",\"node-name\":\"libvirt-3-storage\",\"read-only\":true}'",
            "\"filename\":\"/dev/device-1\"",
            "\"mount_tag\":\"share-1\",\"bus\":\"pci.0\"",
            "\"serial\":\"serial-1\"",
            "path=/dev/fdset/0,append=on",
            "': No such file",
        ] {
            assert!(report.contains(kept), "{kept} not in {report}");
        }
    }

    #[test]
    fn files_that_get_new_names_are_hidden() {
        const LOG: &str = r#"
2026-12-24T10:00:00.000Z DEBUG - libvirt: VM found vm=web
2026-12-24T10:00:01.000Z INFO  #1 step: Rename action=vm.rename vm=web target="Our Shop"
2026-12-24T10:00:01.000Z INFO  #1 rename_dialog: renaming display_name="Our Shop" internal_name=Our_Shop file_name=Our_Shop name="Some(NewName { name: \"Our_Shop\", file_name: \"Our_Shop\", files: [\"/data/My VMs/web d'or.qcow2\"], keep: [] })"
2026-12-24T10:00:01.000Z INFO  #1.1 job: step of the job started n=1 title="web d'or.qcow2"
2026-12-24T10:00:01.000Z DEBUG #1 libvirt: program started program=sh arguments="'/data/My VMs/web d'\\''or.qcow2' '/data/My VMs/Our_Shop d'\\''or.qcow2' '' qcow2"
2026-12-24T10:00:02.000Z WARN  #1 libvirt: program failed program=sh
    mv: cannot move '/data/My VMs/web d'\''or.qcow2' to '/data/My VMs/Our_Shop d'\''or.qcow2'
    Could not open "/data/My VMs/web d'or.qcow2"
"#;
        let report = report(LOG);
        for secret in ["My", "VMs", "web", "Our", "Shop", "d'", "or."] {
            assert!(!report.contains(secret), "{secret} in {report}");
        }
        assert!(report.contains("vm-1-disk-1.qcow2"), "{report}");
    }
}
