// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What libosinfo knows about operating systems: their names, what they need,
//! and which one is on an installation medium.
//!
//! Its objects belong to one thread, so one thread has all of them, and
//! everything that leaves it is plain data.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use gettextrs::gettext;
use gio::glib;
use gio::glib::translate::IntoGlib;
use libosinfo::prelude::*;
use libosinfo::{Db, Loader, Media, Os};
use virtual_commando_core::{BoxFuture, ErrorDetail, ErrorKind, VcError};
use virtual_commando_xml::OsSupport;

/// How long reading an installation medium may take.
const PATIENCE: Duration = Duration::from_secs(20);
const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// An operating system that can be in a VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsInfo {
    /// Such as `http://fedoraproject.org/fedora/44`.
    pub id: String,
    /// Such as "Fedora Linux 44".
    pub name: String,
    /// Other words to find it with, such as `win11` and "Microsoft".
    pub keywords: String,
    /// The year, month and day. `None` also for systems without versions.
    pub released: Option<(u16, u8, u8)>,
    /// Whether its makers still have updates for it, as far as they told.
    pub is_supported: bool,
    pub firmware: OsFirmware,
    pub needs: Resources,
    pub recommended: Resources,
    pub support: OsSupport,
}

/// The firmware that an operating system starts with on a 64-bit PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsFirmware {
    /// libosinfo does not say that UEFI works.
    Bios,
    Both,
    OnlyUefi,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resources {
    pub vcpus: u32,
    /// In bytes, like the size of the disk.
    pub memory: u64,
    pub disk: u64,
}

impl Resources {
    /// For a system that nobody knows anything about.
    pub const UNKNOWN: Self = Self {
        vcpus: 2,
        memory: 4 * GIB,
        disk: 25 * GIB,
    };
}

/// What is on an installation medium.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedOs {
    /// The ID of an `OsInfo`. `None` when libosinfo does not know the medium.
    pub id: Option<String>,
    /// Such as `x86_64`.
    pub architecture: Option<String>,
    pub is_bootable: bool,
}

type Request = Box<dyn FnOnce(&Database) + Send>;

struct Database {
    db: Db,
    systems: Arc<Vec<OsInfo>>,
}

/// Every known operating system, the newest first. Empty when the host has no
/// database.
pub fn systems() -> BoxFuture<'static, Arc<Vec<OsInfo>>> {
    let answer = ask(|database| Arc::clone(&database.systems));
    Box::pin(async move { answer.await.unwrap_or_default() })
}

/// Finds out what is on an installation medium of this computer.
pub fn detect(image: &Path) -> BoxFuture<'static, Result<DetectedOs, VcError>> {
    let image = image.to_owned();
    let (sender, answer) = async_channel::bounded(1);
    let started = thread::Builder::new()
        .name("vc-medium".into())
        .spawn(move || sender.send_blocking(read_in_time(image)));
    Box::pin(async move {
        started.map_err(|error| VcError::internal(error.to_string()))?;
        let gone = |_| VcError::internal("the medium was not read");
        let medium = answer.recv().await.map_err(gone)??;
        ask(move |database| database.identify(&medium))
            .await
            .ok_or_else(|| VcError::internal("the database has no thread"))
    })
}

/// What the medium says about itself.
#[derive(Debug)]
struct Medium {
    volume: Option<String>,
    publisher: Option<String>,
    system: Option<String>,
    application: Option<String>,
    size: i64,
    is_bootable: bool,
}

/// libosinfo never comes back from some broken images, and a network drive can
/// do the same. Then the thread that reads it stays, and nobody waits for it.
fn read_in_time(image: PathBuf) -> Result<Medium, VcError> {
    let (sender, answer) = mpsc::channel();
    let read = move || {
        let context = glib::MainContext::new();
        let medium = context.with_thread_default(|| read_medium(&image));
        let _ =
            sender.send(medium.unwrap_or_else(|error| Err(VcError::internal(error.to_string()))));
    };
    thread::Builder::new()
        .name("vc-read-medium".into())
        .spawn(read)
        .map_err(|error| VcError::internal(error.to_string()))?;
    answer.recv_timeout(PATIENCE).unwrap_or_else(|_| {
        tracing::warn!("Reading an installation medium takes too long");
        Err(VcError::new(
            ErrorKind::Failed,
            gettext("Reading this file takes too long, so the app cannot see what is on it."),
        ))
    })
}

fn ask<T: Send + 'static>(
    question: impl FnOnce(&Database) -> T + Send + 'static,
) -> impl Future<Output = Option<T>> + Send + 'static {
    let (sender, answer) = async_channel::bounded(1);
    let request: Request = Box::new(move |database| {
        let _ = sender.send_blocking(question(database));
    });
    // Without a thread, the sender is dropped and the answer is `None`.
    if let Some(thread) = thread() {
        let _ = thread.send(request);
    }
    async move { answer.recv().await.ok() }
}

/// Starts with the first question, and stays until the app ends.
fn thread() -> Option<&'static mpsc::Sender<Request>> {
    static THREAD: OnceLock<Option<mpsc::Sender<Request>>> = OnceLock::new();
    let thread = THREAD.get_or_init(|| {
        let (sender, requests) = mpsc::channel::<Request>();
        let run = move || {
            // libosinfo waits for files in a loop of its own, and would take
            // the one of the main thread.
            let context = glib::MainContext::new();
            let done = context.with_thread_default(|| {
                let database = Database::load();
                for request in requests {
                    request(&database);
                }
            });
            if let Err(error) = done {
                tracing::error!("libosinfo has no main context: {error}");
            }
        };
        let started = thread::Builder::new().name("vc-osinfo".into()).spawn(run);
        if let Err(error) = &started {
            tracing::error!("Could not start the thread of libosinfo: {error}");
        }
        started.ok().map(|_| sender)
    });
    thread.as_ref()
}

impl Database {
    fn load() -> Self {
        let start = Instant::now();
        let loader = Loader::new();
        // What it read until then still works.
        if let Err(error) = loader.process_default_path() {
            tracing::warn!("Could not read all of the OS database: {error}");
        }
        let db = loader.db().unwrap_or_default();
        let mut systems: Vec<_> = db
            .os_list()
            .map(|list| list.elements())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entity| entity.downcast::<Os>().ok())
            .filter_map(|os| read(&os))
            .collect();
        systems.sort_by_key(|os| (std::cmp::Reverse(os.released), os.name.clone()));
        tracing::info!(
            systems = systems.len(),
            took = ?start.elapsed(),
            "read the database of operating systems"
        );
        if systems.is_empty() {
            tracing::warn!("There is no database of operating systems. Is osinfo-db installed?");
        }
        Self {
            db,
            systems: Arc::new(systems),
        }
    }

    fn identify(&self, medium: &Medium) -> DetectedOs {
        // `Media::new` needs an architecture, and would only find that one.
        let media: Media = glib::Object::builder().property("id", "medium").build();
        let set = |set: fn(&Media, Option<&str>), value: &Option<String>| {
            if value.is_some() {
                set(&media, value.as_deref());
            }
        };
        set(Media::set_volume_id, &medium.volume);
        set(Media::set_publisher_id, &medium.publisher);
        set(Media::set_system_id, &medium.system);
        set(Media::set_application_id, &medium.application);
        media.set_volume_size(medium.size);
        let is_known = self.db.identify_media(&media);
        let found = DetectedOs {
            id: media.os().and_then(|os| os.id()).map(Into::into),
            architecture: media
                .architecture()
                .map(String::from)
                .filter(|arch| is_known && arch != "all"),
            is_bootable: medium.is_bootable,
        };
        tracing::info!(
            system = found.id.as_deref().unwrap_or("unknown"),
            architecture = found.architecture.as_deref(),
            bootable = found.is_bootable,
            "looked at an installation medium"
        );
        found
    }
}

fn read_medium(image: &Path) -> Result<Medium, VcError> {
    const NO_FLAGS: u32 = 0;
    // Opening a pipe would wait for its other end.
    let is_file = std::fs::metadata(image).map(|file| !file.is_dir() && !is_pipe(&file));
    let location = match is_file {
        Ok(true) => image.to_str(),
        Ok(false) => None,
        Err(error) => return Err(cannot_read(&error.to_string(), error.kind())),
    };
    let not_a_medium = |message: &str| {
        VcError::new(
            ErrorKind::Failed,
            gettext("This file is not the image of a CD or DVD."),
        )
        .with_detail(detail(message))
    };
    let Some(location) = location else {
        return Err(not_a_medium("it is no regular file"));
    };
    let media = Media::create_from_location_with_flags(location, gio::Cancellable::NONE, NO_FLAGS);
    let media = media.map_err(|error| match error.kind::<gio::IOErrorEnum>() {
        Some(gio::IOErrorEnum::PermissionDenied) => {
            cannot_read(error.message(), io::ErrorKind::PermissionDenied)
        }
        _ => not_a_medium(error.message()),
    })?;
    Ok(Medium {
        volume: media.volume_id().map(Into::into),
        publisher: media.publisher_id().map(Into::into),
        system: media.system_id().map(Into::into),
        application: media.application_id().map(Into::into),
        size: media.volume_size(),
        is_bootable: media.is_bootable(),
    })
}

fn is_pipe(file: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    file.file_type().is_fifo() || file.file_type().is_socket()
}

fn cannot_read(message: &str, kind: io::ErrorKind) -> VcError {
    let (kind, summary) = match kind {
        io::ErrorKind::NotFound => (ErrorKind::NotFound, gettext("This file does not exist.")),
        io::ErrorKind::PermissionDenied => (
            ErrorKind::AccessDenied,
            gettext("You may not read this file, so the app cannot see what is on it."),
        ),
        _ => (ErrorKind::Failed, gettext("This file cannot be read.")),
    };
    VcError::new(kind, summary).with_detail(detail(message))
}

fn detail(message: &str) -> ErrorDetail {
    ErrorDetail {
        message: message.to_owned(),
        source: "libosinfo".into(),
        code: "media".into(),
    }
}

fn read(os: &Os) -> Option<OsInfo> {
    const ARCH: &str = "x86_64";
    const PCI: &str = "http://pcisig.com/pci/";
    const Q35: &str = "http://qemu.org/chipset/x86/q35";
    let id = String::from(os.id()?);
    // The app has its own entry for that.
    if id == "http://libosinfo.org/unknown" {
        return None;
    }
    let family = os.family().unwrap_or_default();
    let text = |value: Option<glib::GString>| value.map(String::from).unwrap_or_default();
    let name = text(os.name());
    let released = os.release_date().and_then(|date| day(&date));
    let gone = os.eol_date().is_some_and(|date| is_past(&date));

    let devices: Vec<String> = os
        .all_devices(libosinfo::Filter::NONE)
        .map(|list| list.elements())
        .unwrap_or_default()
        .iter()
        .filter_map(|device| device.id().map(Into::into))
        .collect();
    let has = |ids: &[&str]| {
        let mut devices = devices.iter();
        devices.any(|device| {
            let id = device.strip_prefix(PCI).unwrap_or(device);
            ids.contains(&id)
        })
    };
    let is_old = released.is_some_and(|(year, ..)| year < 2010);
    let support = OsSupport {
        is_windows: matches!(&*family, "winnt" | "win9x" | "win16"),
        q35: has(&[Q35]) || !is_old && !matches!(&*family, "win9x" | "win16" | "dos"),
        // Each has an old and a new number.
        virtio_disk: has(&["1af4/1001", "1af4/1042"]),
        virtio_network: has(&["1af4/1000", "1af4/1041"]),
        virtio_graphics: has(&["1af4/1050"]),
        virtio_rng: has(&["1af4/1005", "1af4/1044"]),
        qxl: has(&["1b36/0100"]),
        id: Some(id.clone()),
    };

    let mut firmware = OsFirmware::Bios;
    let all = os.complete_firmware_list(libosinfo::Filter::NONE);
    let all = all.map(|list| list.elements()).unwrap_or_default();
    let all = all
        .iter()
        .filter_map(|entity| entity.downcast_ref::<libosinfo::Firmware>())
        .filter(|firmware| firmware.architecture().as_deref() == Some(ARCH));
    for one in all {
        match (one.firmware_type().as_deref(), one.is_supported()) {
            (Some("efi"), true) if firmware == OsFirmware::Bios => firmware = OsFirmware::Both,
            (Some("bios"), false) => firmware = OsFirmware::OnlyUefi,
            _ => {}
        }
    }

    // It works since Windows 8, but the database only knows about Windows 11.
    let is_recent = released.is_some_and(|(year, ..)| year >= 2016);
    if support.is_windows && is_recent && firmware == OsFirmware::Bios {
        firmware = OsFirmware::Both;
    }

    let needs = resources(os.minimum_resources(), ARCH);
    let recommended = resources(os.recommended_resources(), ARCH);
    let recommended = recommend(needs, recommended, support.is_windows, is_old);
    Some(OsInfo {
        keywords: [os.short_id(), os.vendor(), os.codename()]
            .map(text)
            .join(" "),
        // Everyone knows who makes it, and it only makes the list wider.
        name: name
            .strip_prefix("Microsoft ")
            .map_or(name.clone(), str::to_owned),
        id,
        released,
        is_supported: !gone,
        firmware,
        needs,
        recommended,
        support,
    })
}

/// Zero for what libosinfo does not know.
fn resources(list: Option<libosinfo::ResourcesList>, arch: &str) -> Resources {
    let all = list.map(|list| list.elements()).unwrap_or_default();
    let all: Vec<_> = all
        .iter()
        .filter_map(|entity| entity.downcast_ref::<libosinfo::Resources>())
        .collect();
    let of = |arch| {
        all.iter()
            .find(|resources| resources.architecture().as_deref() == Some(arch))
    };
    let Some(found) = of(arch).or_else(|| of("all")).or_else(|| of("i686")) else {
        return Resources::default();
    };
    let bytes = |number: i64| u64::try_from(number).unwrap_or_default();
    Resources {
        vcpus: u32::try_from(found.n_cpus()).unwrap_or_default(),
        memory: bytes(found.ram()),
        disk: bytes(found.storage()),
    }
}

/// Never less than what it needs. The database does not know everything, and
/// some of it is from a time when computers were small.
fn recommend(
    needs: Resources,
    recommended: Resources,
    is_windows: bool,
    is_old: bool,
) -> Resources {
    let floor = match (is_old, is_windows) {
        (true, _) => Resources {
            vcpus: 1,
            memory: 512 * MIB,
            disk: 10 * GIB,
        },
        (false, true) => Resources {
            vcpus: 2,
            memory: 4 * GIB,
            disk: 40 * GIB,
        },
        (false, false) => Resources {
            vcpus: 2,
            memory: 2 * GIB,
            disk: 20 * GIB,
        },
    };
    Resources {
        vcpus: recommended.vcpus.max(needs.vcpus).max(floor.vcpus),
        memory: recommended.memory.max(needs.memory).max(floor.memory),
        disk: recommended.disk.max(needs.disk).max(floor.disk),
    }
}

fn day(date: &glib::Date) -> Option<(u16, u8, u8)> {
    let month = match date.month() {
        glib::DateMonth::BadMonth => return None,
        month => month.into_glib(),
    };
    Some((date.year(), u8::try_from(month).ok()?, date.day()))
}

fn is_past(date: &glib::Date) -> bool {
    let now = glib::DateTime::now_utc().ok();
    let now = now.map(|now| (now.year(), now.month(), now.day_of_month()));
    let date = day(date).map(|(year, month, day)| (year.into(), month.into(), day.into()));
    date.is_some_and(|date| now.is_some_and(|now| date < now))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use futures::executor::block_on;

    use super::*;

    const SECTOR: usize = 2048;

    /// The start of an image with these names, which is all that libosinfo
    /// reads.
    fn image(volume: &str, publisher: &str, is_bootable: bool) -> Vec<u8> {
        let mut image = vec![0; 20 * SECTOR];
        let mut put = |place: usize, length: usize, text: &str| {
            let field = &mut image[place..place + length];
            field.fill(b' ');
            field[..text.len()].copy_from_slice(text.as_bytes());
        };
        let start = 16 * SECTOR;
        put(start + 1, 5, "CD001");
        put(start + 8, 32, "");
        put(start + 40, 32, volume);
        put(start + 318, 128, publisher);
        put(start + 574, 128, "");
        put(start + SECTOR + 1, 5, "CD001");
        if is_bootable {
            put(start + SECTOR + 7, 23, "EL TORITO SPECIFICATION");
        }
        image[start] = 1;
        // The folder with everything in it. libosinfo never comes back from an
        // image that has none.
        image[start + 156 + 2..start + 156 + 6].copy_from_slice(&19_u32.to_le_bytes());
        image[start + 156 + 10..start + 156 + 14].copy_from_slice(&(SECTOR as u32).to_le_bytes());
        // The size in sectors, and the size of a sector.
        image[start + 80..start + 84].copy_from_slice(&20_u32.to_le_bytes());
        image[start + 128..start + 130].copy_from_slice(&(SECTOR as u16).to_le_bytes());
        image
    }

    #[test]
    fn media_are_recognized() {
        let folder = std::env::temp_dir().join(format!("vc-osinfo-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("setup.iso");
        let look = |content: &[u8]| {
            fs::write(&path, content).unwrap();
            block_on(detect(&path))
        };
        let windows = look(&image(
            "CCCOMA_X64FRE_EN-US_DV9",
            "MICROSOFT CORPORATION",
            true,
        ));
        let windows = windows.unwrap();
        assert_eq!(windows.id.as_deref(), Some("http://microsoft.com/win/11"));
        assert_eq!(windows.architecture.as_deref(), Some("x86_64"));
        assert!(windows.is_bootable);

        let stranger = look(&image("HOLIDAYS", "ME", false)).unwrap();
        assert_eq!(stranger.id, None);
        assert!(!stranger.is_bootable);

        let wrong = look(b"no image").unwrap_err();
        assert!(wrong.summary().contains("not the image of a CD"), "{wrong}");
        assert!(block_on(detect(&folder)).is_err());
        fs::remove_dir_all(&folder).unwrap();
        let missing = block_on(detect(&path)).unwrap_err();
        assert_eq!(missing.kind(), ErrorKind::NotFound);
    }

    #[test]
    fn systems_say_what_they_need() {
        let systems = block_on(systems());
        let find = |id: &str| {
            let mut systems = systems.iter();
            systems
                .find(|os| os.id == id)
                .unwrap_or_else(|| panic!("{id}"))
        };
        let windows = find("http://microsoft.com/win/11");
        assert_eq!(windows.name, "Windows 11");
        assert!(windows.keywords.contains("win11"), "{}", windows.keywords);
        assert_eq!(windows.firmware, OsFirmware::OnlyUefi);
        assert!(windows.support.is_windows && windows.support.q35);
        // It has no drivers for them.
        assert!(!windows.support.virtio_disk && !windows.support.virtio_network);
        assert!(windows.recommended.memory >= 4 * GIB);
        assert!(windows.recommended.disk >= 64 * GIB);

        let fedora = find("http://fedoraproject.org/fedora/41");
        assert_eq!(fedora.firmware, OsFirmware::Both);
        assert!(fedora.support.virtio_disk && fedora.support.virtio_graphics);
        assert!(fedora.released > windows.released);

        let old = find("http://microsoft.com/win/xp");
        assert!(!old.support.q35 && !old.is_supported);
        assert_eq!(old.firmware, OsFirmware::Bios);
        assert!(old.recommended.memory < GIB);
    }
}
