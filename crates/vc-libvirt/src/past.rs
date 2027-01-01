// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! How each VM was when the app last saw it, in the files of the user. With
//! that, `outside.rs` can tell who changed something while the app was closed.
//!
//! The definitions have no passwords, but names and paths, so only the user
//! can read them. They go away together with the VM.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use virtual_commando_core::{LastRun, Time, VmId};
use virtual_commando_xml::{Change, DeviceRef, Document, DomainDef, Element, Item, ValueChange};

use crate::domain::DomainState;

/// When a VM was on, as far as the app can tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Run {
    /// Whether it was still on.
    pub is_on: bool,
    pub started: Option<Time>,
    pub stopped: Option<Time>,
}

impl Run {
    pub fn on_since(started: Option<Time>) -> Self {
        Self {
            is_on: true,
            started,
            stopped: None,
        }
    }

    pub fn stopped(self, stopped: Option<Time>) -> Self {
        Self {
            is_on: false,
            stopped,
            ..self
        }
    }

    pub fn last_run(&self) -> Option<LastRun> {
        let (started, stopped) = (self.started, self.stopped);
        (started.is_some() || stopped.is_some()).then_some(LastRun { started, stopped })
    }

    fn write(&self) -> Option<Element> {
        let mut element = Element::new("run");
        element.set("@on", self.is_on.then_some("yes"));
        for (name, time) in [("@started", self.started), ("@stopped", self.stopped)] {
            element.set(name, time.map(|time| time.to_string()).as_deref());
        }
        (*self != Self::default()).then_some(element)
    }

    fn read(element: &Element) -> Self {
        let time = |name| element.attribute(name).and_then(Time::parse);
        Self {
            is_on: element.attribute("on") == Some("yes"),
            started: time("started"),
            stopped: time("stopped"),
        }
    }
}

/// What the app knows about a VM from before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Past {
    /// What it ran with, or would have started with.
    pub running: DomainDef,
    pub inactive: DomainDef,
    /// As in `DomainState`.
    pub known: DomainDef,
    /// What waited for the shutdown. Read from a file, it has no values.
    pub pending: Vec<Change>,
    /// The last one that the app knows about.
    pub run: Run,
}

impl Past {
    /// `None` for a VM that is not stored.
    pub fn of(state: &DomainState, known: DomainDef, run: Run) -> Option<Self> {
        let inactive = state.inactive.clone()?;
        Some(Self {
            running: state.running.clone().unwrap_or_else(|| inactive.clone()),
            inactive,
            known,
            pending: state.pending.clone(),
            run,
        })
    }

    fn write(&self) -> String {
        let mut root = Element::new("vm");
        for (name, definition) in [
            ("running", &self.running),
            ("saved", &self.inactive),
            ("known", &self.known),
        ] {
            root.push(Element::new(name).with_child(definition.element().clone()));
        }
        if let Some(run) = self.run.write() {
            root.push(run);
        }
        for change in &self.pending {
            let mut element = Element::new("waits");
            match &change.item {
                Item::Setting(name) => element.set("@setting", Some(name)),
                Item::Device { old, new } => {
                    for (place, name) in [(old, "running"), (new, "saved")] {
                        if let Some(place) = place {
                            element.set("@device", Some(&place.tag));
                            element.set(&format!("@{name}"), Some(&place.index.to_string()));
                        }
                    }
                }
                // These never wait.
                Item::Metadata(_) => continue,
            }
            for value in &change.values {
                element.push(Element::new("value").with("@path", &value.path));
            }
            root.push(element);
        }
        root.to_string()
    }

    fn read(text: &str) -> Option<Self> {
        let document = Document::parse(text).ok()?;
        let root = document.root();
        let definition = |name| {
            let domain = root.find(name)?.elements().next()?;
            DomainDef::parse(domain.to_string()).ok()
        };
        let change = |element: &Element| {
            let place = |name| {
                let index = element.attribute(name)?.parse().ok()?;
                Some(DeviceRef::new(element.attribute("device")?, index))
            };
            let item = match element.attribute("setting") {
                Some(name) => Item::Setting(name.into()),
                None => Item::Device {
                    old: place("running"),
                    new: place("saved"),
                },
            };
            let value = |value: &Element| {
                Some(ValueChange {
                    path: value.attribute("path")?.into(),
                    old: None,
                    new: None,
                })
            };
            let values = element.all("value").filter_map(value).collect();
            Change { item, values }
        };
        Some(Self {
            running: definition("running")?,
            inactive: definition("saved")?,
            known: definition("known").or_else(|| definition("saved"))?,
            pending: root.all("waits").map(change).collect(),
            run: root.find("run").map(Run::read).unwrap_or_default(),
        })
    }
}

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Where to keep these files. Without this, the app only knows what it has
/// seen itself. Call it before the first connection.
pub fn keep_past_in(folder: PathBuf) {
    let _ = FOLDER.set(folder);
}

/// The VMs of one connection.
#[derive(Default)]
pub struct PastVms {
    folder: Option<PathBuf>,
    vms: HashMap<VmId, Past>,
}

impl PastVms {
    pub fn load(uri: &str) -> Self {
        FOLDER
            .get()
            .map_or_else(Self::default, |folder| Self::load_from(folder, uri))
    }

    fn load_from(folder: &Path, uri: &str) -> Self {
        let folder = folder.join(file_name(uri));
        let mut vms = HashMap::new();
        // Without the folder, there are none.
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let Some(id) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            match fs::read_to_string(&path)
                .ok()
                .and_then(|it| Past::read(&it))
            {
                Some(past) => {
                    vms.insert(VmId::new(id), past);
                }
                None => tracing::warn!("a file about a VM from before cannot be read"),
            }
        }
        Self {
            folder: Some(folder),
            vms,
        }
    }

    pub fn get(&self, vm: &VmId) -> Option<&Past> {
        self.vms.get(vm)
    }

    pub fn set(&mut self, vm: &VmId, past: Option<Past>) {
        if self.vms.get(vm) == past.as_ref() {
            return;
        }
        let Some(past) = past else {
            self.forget(vm);
            return;
        };
        if let Some(folder) = &self.folder
            && let Err(error) = write(folder, &format!("{}.xml", file_name(vm.as_str())), &past)
        {
            tracing::warn!("could not remember how a VM is: {error}");
        }
        self.vms.insert(vm.clone(), past);
    }

    pub fn forget(&mut self, vm: &VmId) {
        if self.vms.remove(vm).is_none() {
            return;
        }
        if let Some(folder) = &self.folder
            && let Err(error) =
                fs::remove_file(folder.join(format!("{}.xml", file_name(vm.as_str()))))
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!("could not remove a file about a VM: {error}");
        }
    }

    /// Those that are gone since the app was last open.
    pub fn keep_only(&mut self, is_there: impl Fn(&VmId) -> bool) {
        let gone: Vec<_> = self
            .vms
            .keys()
            .filter(|id| !is_there(id))
            .cloned()
            .collect();
        for id in gone {
            self.forget(&id);
        }
    }
}

/// An address has characters that cannot be in the name of a file.
fn file_name(text: &str) -> String {
    let mut name = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' {
            name.push(byte.into());
        } else {
            let _ = write!(name, "_{byte:02x}");
        }
    }
    name
}

fn write(folder: &Path, name: &str, past: &Past) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    // Never half a file, even if the app ends now.
    let new = folder.join("new");
    let _ = fs::remove_file(&new);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(past.write().as_bytes())?;
    fs::rename(new, folder.join(name))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use virtual_commando_xml::diff;

    use super::*;

    const XML: &str = "<domain type='kvm' id='3'><name>a &amp; b</name><metadata>\
        <x:y xmlns:x='http://example.org/1'/></metadata><devices>\
        <interface type='user'><model type='virtio'/></interface></devices></domain>";

    #[test]
    fn it_is_the_same_after_the_app_was_closed() {
        let folder = std::env::temp_dir().join(format!("vc-past-{}", std::process::id()));
        let uri = "qemu+ssh://me@example.org/system?a=b";
        let device = |index| Some(DeviceRef::new("interface", index));
        let change = |item, path: &str| Change {
            item,
            values: vec![ValueChange {
                path: path.into(),
                old: None,
                new: None,
            }],
        };
        let past = Past {
            running: DomainDef::parse(XML).unwrap(),
            inactive: DomainDef::parse(XML.replace("virtio", "e1000e")).unwrap(),
            known: DomainDef::parse(XML.replace("virtio", "e1000")).unwrap(),
            pending: vec![
                change(Item::Setting("vcpu".into()), "@current"),
                change(
                    Item::Device {
                        old: device(0),
                        new: device(1),
                    },
                    "model@type",
                ),
                change(
                    Item::Device {
                        old: None,
                        new: device(2),
                    },
                    "@type",
                ),
            ],
            run: Run {
                is_on: true,
                started: Some(Time(1_700_000_000_123)),
                stopped: None,
            },
        };
        let (vm, gone) = (VmId::new("6695eb01-f6a4"), VmId::new("6695eb01-f6a5"));
        let mut vms = PastVms::load_from(&folder, uri);
        assert_eq!(vms.get(&vm), None);
        vms.set(&vm, Some(past.clone()));
        vms.set(&gone, Some(past.clone()));

        let file = folder.join(file_name(uri)).join("6695eb01-f6a4.xml");
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let mut vms = PastVms::load_from(&folder, uri);
        let read = vms.get(&vm).unwrap();
        assert_eq!(read.pending, past.pending);
        assert_eq!(read.run, past.run);
        assert_eq!(diff(&read.running, &past.running), []);
        assert_eq!(diff(&read.inactive, &past.inactive), []);
        assert_eq!(diff(&read.known, &past.known), []);
        assert_ne!(diff(&read.running, &read.inactive), []);
        vms.keep_only(|id| *id == vm);
        let vms = PastVms::load_from(&folder, uri);
        assert_eq!((vms.get(&vm).is_some(), vms.get(&gone)), (true, None));
        fs::remove_dir_all(folder).unwrap();
    }
}
