// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Pictures of the screens of VMs, in the files of the user, so that they are
//! still there after the app restarted.
//!
//! A screen can show anything, so only the user can read them, and they go away
//! together with what they show.

use std::fs::{self, DirBuilder, OpenOptions};
use std::future::Future;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use gtk::{gdk, glib, prelude::*};
use virtual_commando_core::{Screenshot, Snapshot, VmId};

/// What small pictures fit into, which is enough for a card on a display with
/// twice the pixels.
const SMALL: (usize, usize) = (640, 400);

/// What a picture is for.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// The whole screen of a suspended VM, for its console. It goes away with
    /// the saved state.
    Suspended,
    /// The last small picture of a VM that is not on, for its card.
    Last,
}

/// One thread, so that everything happens in the order it was asked for.
static WORKER: LazyLock<Option<glib::ThreadPool>> = LazyLock::new(|| {
    glib::ThreadPool::shared(Some(1))
        .inspect_err(|error| tracing::warn!("no pictures of VMs: {error}"))
        .ok()
});

fn run(work: impl FnOnce() + Send + 'static) {
    if let Some(worker) = &*WORKER
        && let Err(error) = worker.push(work)
    {
        tracing::warn!("could not use the pictures of VMs: {error}");
    }
}

impl Kind {
    /// What can be deleted safely is in the cache.
    fn folder(self, uri: &str) -> PathBuf {
        let (base, name) = match self {
            Self::Suspended => (state_dir(), "screens"),
            Self::Last => (cache_dir(), "last-screens"),
        };
        base.join("virtual-commando").join(name).join(name_of(uri))
    }
}

#[cfg(not(test))]
fn state_dir() -> PathBuf {
    glib::user_state_dir()
}

#[cfg(not(test))]
fn cache_dir() -> PathBuf {
    glib::user_cache_dir()
}

#[cfg(test)]
fn state_dir() -> PathBuf {
    std::env::temp_dir().join(format!("virtual-commando-test-{}", std::process::id()))
}

#[cfg(test)]
fn cache_dir() -> PathBuf {
    state_dir().join("cache")
}

/// Neither addresses nor IDs are safe as the name of a file.
fn name_of(text: &str) -> String {
    glib::compute_checksum_for_string(glib::ChecksumType::Sha256, text)
        .expect("GLib knows SHA-256")
        .into()
}

fn file_name(vm: &VmId) -> String {
    format!("{}.png", name_of(vm.as_str()))
}

/// The folder with the pictures of the snapshots of `vm`.
fn snapshot_folder(uri: &str, vm: &VmId) -> PathBuf {
    let all = cache_dir().join("virtual-commando/snapshots");
    all.join(name_of(uri)).join(name_of(vm.as_str()))
}

/// Another one can get the name of a snapshot after that is gone.
fn snapshot_file(snapshot: &Snapshot) -> String {
    let created = snapshot.created.map_or(0, |time| time.0);
    format!("{}.png", name_of(&format!("{created} {}", snapshot.name)))
}

/// The pixels of a picture. It can be on the graphics card, and if another
/// thread was the last one to have it, GTK's OpenGL context would move there
/// and stay. So this has to run on the GTK thread, and the rest need not.
struct Pixels {
    width: usize,
    height: usize,
    stride: usize,
    data: glib::Bytes,
}

impl Pixels {
    /// Without transparency, which a screen doesn't have.
    const FORMAT: gdk::MemoryFormat = gdk::MemoryFormat::R8g8b8;

    fn of(picture: &gdk::Texture) -> Self {
        let mut downloader = gdk::TextureDownloader::new(picture);
        downloader.set_format(Self::FORMAT);
        let (data, stride) = downloader.download_bytes();
        Self {
            width: picture.width() as usize,
            height: picture.height() as usize,
            stride,
            data,
        }
    }

    /// Runs on the worker, because it takes a while.
    fn read(screenshot: Screenshot) -> Option<Self> {
        match screenshot {
            Screenshot::Png(data) => gdk::Texture::from_bytes(&glib::Bytes::from_owned(data))
                .inspect_err(|error| tracing::warn!("could not read a screenshot: {error}"))
                .ok()
                .map(|texture| Self::of(&texture)),
            Screenshot::Rgb {
                width,
                height,
                pixels,
            } => {
                let (width, height) = (width as usize, height as usize);
                let is_whole = width > 0 && pixels.len() == width * height * 3 && height > 0;
                is_whole.then(|| Self {
                    width,
                    height,
                    stride: width * 3,
                    data: glib::Bytes::from_owned(pixels),
                })
            }
        }
    }

    fn texture(&self) -> gdk::Texture {
        let (width, height) = (self.width as i32, self.height as i32);
        gdk::MemoryTexture::new(width, height, Self::FORMAT, &self.data, self.stride).upcast()
    }

    /// Makes it fit into `SMALL`. Each new pixel is the average of those that it
    /// replaces, so that text stays gray instead of flickering.
    fn small(&self) -> Self {
        let scale = (self.width as f64 / SMALL.0 as f64).max(self.height as f64 / SMALL.1 as f64);
        if scale <= 1.0 {
            return Self {
                data: self.data.clone(),
                ..*self
            };
        }
        let length = |old: usize| ((old as f64 / scale).round() as usize).max(1);
        let (width, height) = (length(self.width), length(self.height));
        let mut pixels = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            let rows = part(y, height, self.height);
            for x in 0..width {
                let columns = part(x, width, self.width);
                let mut sums = [0_u32; 3];
                for row in rows.clone() {
                    let start = row * self.stride;
                    let line = &self.data[start + columns.start * 3..start + columns.end * 3];
                    for pixel in line.chunks_exact(3) {
                        for (sum, value) in sums.iter_mut().zip(pixel) {
                            *sum += u32::from(*value);
                        }
                    }
                }
                let count = (rows.len() * columns.len()) as u32;
                pixels.extend(sums.map(|sum| (sum / count) as u8));
            }
        }
        Self {
            width,
            height,
            stride: width * 3,
            data: glib::Bytes::from_owned(pixels),
        }
    }
}

/// The old pixels that the new one at `index` stands for. At least one.
fn part(index: usize, new: usize, old: usize) -> std::ops::Range<usize> {
    let start = index * old / new;
    start..((index + 1) * old / new).max(start + 1)
}

/// Runs `work` on the worker.
fn on_worker<T: Send + 'static>(
    work: impl FnOnce() -> Option<T> + Send + 'static,
) -> impl Future<Output = Option<T>> {
    let working = WORKER
        .as_ref()
        .and_then(|worker| worker.push_future(work).ok());
    async move { working?.await.ok().flatten() }
}

/// Of the whole screen, and a small one.
pub type Both = (gdk::Texture, gdk::Texture);

/// `None` if it cannot be read.
pub fn read(screenshot: Screenshot) -> impl Future<Output = Option<Both>> + use<> {
    on_worker(move || {
        let pixels = Pixels::read(screenshot)?;
        Some((pixels.texture(), pixels.small().texture()))
    })
}

/// A small one of `picture`.
pub fn shrink(picture: &gdk::Texture) -> impl Future<Output = Option<gdk::Texture>> + use<> {
    let pixels = Pixels::of(picture);
    on_worker(move || Some(pixels.small().texture()))
}

pub fn save(kind: Kind, uri: &str, vm: &VmId, picture: &gdk::Texture) {
    save_as(kind.folder(uri), file_name(vm), picture);
}

pub fn save_snapshot(uri: &str, vm: &VmId, snapshot: &Snapshot, picture: &gdk::Texture) {
    save_as(snapshot_folder(uri, vm), snapshot_file(snapshot), picture);
}

fn save_as(folder: PathBuf, name: String, picture: &gdk::Texture) {
    let pixels = Pixels::of(picture);
    run(move || {
        let data = pixels.texture().save_to_png_bytes();
        match write(&folder, &name, &data) {
            Ok(()) => tracing::debug!("saved a picture of a VM"),
            Err(error) => tracing::warn!("could not save a picture of a VM: {error}"),
        }
    });
}

fn write(folder: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    // Never half a picture, even if the app ends now.
    let new = folder.join("new");
    remove(&new);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(data)?;
    fs::rename(new, folder.join(name))
}

/// `None` if there is none.
pub fn load(
    kind: Kind,
    uri: &str,
    vm: &VmId,
) -> impl Future<Output = Option<gdk::Texture>> + use<> {
    load_from(kind.folder(uri).join(file_name(vm)))
}

pub fn load_snapshot(
    uri: &str,
    vm: &VmId,
    snapshot: &Snapshot,
) -> impl Future<Output = Option<gdk::Texture>> + use<> {
    load_from(snapshot_folder(uri, vm).join(snapshot_file(snapshot)))
}

fn load_from(path: PathBuf) -> impl Future<Output = Option<gdk::Texture>> + use<> {
    on_worker(move || {
        if !path.exists() {
            return None;
        }
        gdk::Texture::from_filename(path)
            .inspect_err(|error| tracing::warn!("could not read a picture of a VM: {error}"))
            .ok()
    })
}

pub fn forget(kind: Kind, uri: &str, vm: &VmId) {
    let path = kind.folder(uri).join(file_name(vm));
    run(move || remove(&path));
}

/// Everything about a VM that is gone.
pub fn forget_vm(uri: &str, vm: &VmId) {
    forget(Kind::Suspended, uri, vm);
    forget(Kind::Last, uri, vm);
    let snapshots = snapshot_folder(uri, vm);
    run(move || {
        if let Err(error) = fs::remove_dir_all(snapshots)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!("could not remove the pictures of old snapshots: {error}");
        }
    });
}

/// Removes what is left of VMs that changed while the app was closed.
pub fn forget_others(kind: Kind, uri: &str, keep: &[VmId]) {
    keep_only(kind.folder(uri), keep.iter().map(file_name).collect());
}

/// The same for snapshots.
pub fn forget_other_snapshots(uri: &str, vm: &VmId, keep: &[Snapshot]) {
    let folder = snapshot_folder(uri, vm);
    keep_only(folder, keep.iter().map(snapshot_file).collect());
}

fn keep_only(folder: PathBuf, keep: Vec<String>) {
    run(move || {
        // Without the folder, there are none.
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            if !keep.iter().any(|name| entry.file_name() == name.as_str()) {
                remove(&entry.path());
            }
        }
    });
}

fn remove(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!("could not remove an old picture of a VM: {error}");
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn picture() -> gdk::Texture {
        let bytes = glib::Bytes::from_owned(vec![200_u8; 4 * 3 * 4]);
        gdk::MemoryTexture::new(4, 3, gdk::MemoryFormat::R8g8b8a8, &bytes, 16).upcast()
    }

    fn done<T>(future: impl Future<Output = T>) -> T {
        glib::MainContext::new().block_on(future)
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn pictures_are_private_and_go_away() {
        let uri = "test:///pictures";
        for kind in [Kind::Suspended, Kind::Last] {
            let ids = ["../a", "b", "c"].map(VmId::new);
            let has = |id: &VmId| {
                let picture = done(load(kind, uri, id));
                picture.map(|picture| (picture.width(), picture.height()))
            };
            assert_eq!(has(&ids[0]), None);
            for id in &ids {
                let picture = picture();
                save(kind, uri, id, &picture);
                let left = picture.downgrade();
                drop(picture);
                assert!(left.upgrade().is_none(), "another thread may free it");
                assert_eq!(has(id), Some((4, 3)));
            }
            let folder = kind.folder(uri);
            assert_eq!(mode(&folder), 0o700);
            assert_eq!(mode(&folder.join(file_name(&ids[0]))), 0o600);

            forget(kind, uri, &ids[0]);
            assert_eq!(
                ids.each_ref().map(|id| has(id).is_some()),
                [false, true, true]
            );
            forget_others(kind, uri, &ids[2..]);
            assert_eq!(
                ids.each_ref().map(|id| has(id).is_some()),
                [false, false, true]
            );
            forget_others(kind, uri, &[]);
            assert_eq!(has(&ids[2]), None);
            fs::remove_dir(folder).unwrap();
        }
    }

    #[test]
    fn pictures_of_snapshots_follow_them() {
        let (uri, vm) = ("test:///snapshots", VmId::new("a"));
        let snapshot = |name: &str, created| Snapshot {
            name: name.into(),
            title: name.into(),
            description: None,
            parent: None,
            created: Some(virtual_commando_core::Time(created)),
            state: None,
            has_memory: false,
            is_external: false,
            is_current: false,
            memory_size: None,
        };
        let (old, new, other) = (snapshot("a", 1), snapshot("a", 2), snapshot("../b", 1));
        let has = |snapshot: &Snapshot| done(load_snapshot(uri, &vm, snapshot)).is_some();
        for snapshot in [&old, &other] {
            save_snapshot(uri, &vm, snapshot, &picture());
            assert!(has(snapshot));
        }
        assert!(!has(&new), "another one with the same name");
        let file = snapshot_folder(uri, &vm).join(snapshot_file(&old));
        assert_eq!(mode(&file), 0o600);
        forget_other_snapshots(uri, &vm, &[new, other.clone()]);
        assert!(!has(&old) && has(&other));
        forget_vm(uri, &vm);
        assert!(!has(&other));
        assert!(!snapshot_folder(uri, &vm).exists());
    }

    #[test]
    fn large_pictures_get_small() {
        // Left half black, right half white, in stripes of a pixel.
        let (width, height) = (2560_u32, 1000_u32);
        let pixels = (0..width * height).flat_map(|index| match index % width < width / 2 {
            true => [0, 0, 0],
            false => [255, 0, 255 * (index % 2) as u8],
        });
        let pixels = pixels.collect();
        let screenshot = Screenshot::Rgb {
            width,
            height,
            pixels,
        };
        let (full, small) = done(read(screenshot)).unwrap();
        assert_eq!((full.width(), full.height()), (2560, 1000));
        assert_eq!((small.width(), small.height()), (640, 250));
        let small = Pixels::of(&small);
        assert_eq!(small.data[..3], [0, 0, 0]);
        assert_eq!(small.data[small.data.len() - 3..], [255, 0, 127]);

        // Never larger than it is.
        let png = Screenshot::Png(picture().save_to_png_bytes().to_vec());
        let (_, small) = done(read(png)).unwrap();
        assert_eq!((small.width(), small.height()), (4, 3));
        assert!(done(read(Screenshot::Png(b"nothing".to_vec()))).is_none());
        let broken = Screenshot::Rgb {
            width: 2,
            height: 2,
            pixels: vec![0; 3],
        };
        assert!(done(read(broken)).is_none());
    }
}
