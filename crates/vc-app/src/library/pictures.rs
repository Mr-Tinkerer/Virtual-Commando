// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The last pictures of suspended VMs, in the files of the user, so that they
//! are still there after the app restarted.
//!
//! A screen can show anything, so only the user can read them, and they go away
//! together with the saved state.

use std::fs::{self, DirBuilder, OpenOptions};
use std::future::Future;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use gtk::{gdk, glib, prelude::*};
use virtual_commando_core::VmId;

/// One thread, so that everything happens in the order it was asked for.
static WORKER: LazyLock<Option<glib::ThreadPool>> = LazyLock::new(|| {
    glib::ThreadPool::shared(Some(1))
        .inspect_err(|error| tracing::warn!("no pictures of suspended VMs: {error}"))
        .ok()
});

fn run(work: impl FnOnce() + Send + 'static) {
    if let Some(worker) = &*WORKER
        && let Err(error) = worker.push(work)
    {
        tracing::warn!("could not use the pictures of suspended VMs: {error}");
    }
}

#[cfg(not(test))]
fn state_dir() -> PathBuf {
    glib::user_state_dir()
}

#[cfg(test)]
fn state_dir() -> PathBuf {
    std::env::temp_dir().join(format!("virtual-commando-test-{}", std::process::id()))
}

/// Neither addresses nor IDs are safe as the name of a file.
fn name_of(text: &str) -> String {
    glib::compute_checksum_for_string(glib::ChecksumType::Sha256, text)
        .expect("GLib knows SHA-256")
        .into()
}

fn folder(uri: &str) -> PathBuf {
    let screens = state_dir().join("virtual-commando/screens");
    screens.join(name_of(uri))
}

fn file_name(vm: &VmId) -> String {
    format!("{}.png", name_of(vm.as_str()))
}

pub(super) fn save(uri: &str, vm: &VmId, picture: &gdk::Texture) {
    let (folder, name) = (folder(uri), file_name(vm));
    // The picture can be on the graphics card. If the other thread was the last
    // one to have it, GTK's OpenGL context would move there and stay.
    let format = gdk::MemoryFormat::R8g8b8a8;
    let (width, height) = (picture.width(), picture.height());
    let mut downloader = gdk::TextureDownloader::new(picture);
    downloader.set_format(format);
    let (pixels, stride) = downloader.download_bytes();
    run(move || {
        let picture = gdk::MemoryTexture::new(width, height, format, &pixels, stride);
        match write(&folder, &name, &picture.save_to_png_bytes()) {
            Ok(()) => tracing::info!("saved the last picture of a suspended VM"),
            Err(error) => {
                tracing::warn!("could not save the last picture of a suspended VM: {error}");
            }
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
pub(super) fn load(uri: &str, vm: &VmId) -> impl Future<Output = Option<gdk::Texture>> + use<> {
    let path = folder(uri).join(file_name(vm));
    let work = move || {
        if !path.exists() {
            return None;
        }
        gdk::Texture::from_filename(path)
            .inspect_err(|error| {
                tracing::warn!("could not read the picture of a suspended VM: {error}");
            })
            .ok()
    };
    let loading = WORKER
        .as_ref()
        .and_then(|worker| worker.push_future(work).ok());
    async move { loading?.await.ok().flatten() }
}

pub(super) fn forget(uri: &str, vm: &VmId) {
    let path = folder(uri).join(file_name(vm));
    run(move || remove(&path));
}

/// Removes what is left of VMs that changed while the app was closed.
pub(super) fn forget_others(uri: &str, suspended: &[VmId]) {
    let folder = folder(uri);
    let keep: Vec<String> = suspended.iter().map(file_name).collect();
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

    #[test]
    fn pictures_are_private_and_go_away() {
        let uri = "test:///pictures";
        let ids = ["../a", "b", "c"].map(VmId::new);
        let has = |id: &VmId| {
            let picture = glib::MainContext::new().block_on(load(uri, id));
            picture.map(|picture| (picture.width(), picture.height()))
        };
        assert_eq!(has(&ids[0]), None);
        for id in &ids {
            let picture = picture();
            save(uri, id, &picture);
            let left = picture.downgrade();
            drop(picture);
            assert!(left.upgrade().is_none(), "another thread may free it");
            assert_eq!(has(id), Some((4, 3)));
        }
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let folder = folder(uri);
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&folder.join(file_name(&ids[0]))), 0o600);

        forget(uri, &ids[0]);
        assert_eq!(
            ids.each_ref().map(|id| has(id).is_some()),
            [false, true, true]
        );
        forget_others(uri, &ids[2..]);
        assert_eq!(
            ids.each_ref().map(|id| has(id).is_some()),
            [false, false, true]
        );
        forget_others(uri, &[]);
        assert_eq!(has(&ids[2]), None);
        fs::remove_dir(folder).unwrap();
    }
}
