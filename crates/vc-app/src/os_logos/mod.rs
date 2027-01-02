// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The logos of operating systems. None come with the app, and it only fetches
//! them when the user clicks a button (doc 03, section 2.1).

mod download;
mod list;
#[cfg(test)]
pub mod test_server;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::{fs, io, thread};

use gtk::{gdk, gio, glib, prelude::*, subclass::prelude::*};
use tracing::Span;

use crate::logging::steps;
use download::{Downloader, Problem};
pub use list::{LOGOS, Logo, LogoFile, by_name, of_system};

/// Why the last download did not get everything, if all had the same reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// No server answered at all.
    Offline,
    /// The files cannot be saved.
    Disk,
    /// Some or all of them are not there.
    Missing,
}

/// A logo, whether it is for the dark style, its size and its scale.
type Look = (&'static str, bool, i32, i32);

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcLogos {
        /// How many files were looked at, and how many there are, while a
        /// download runs.
        pub progress: Cell<Option<(usize, usize)>>,
        /// What the last download could not get.
        pub failed: RefCell<Vec<&'static Logo>>,
        pub trouble: Cell<Option<Trouble>>,
        /// The last download looked for newer logos, and got an answer for all.
        pub is_fresh: Cell<bool>,
        pub paintables: RefCell<HashMap<Look, gtk::IconPaintable>>,
        #[cfg(test)]
        pub test_server: RefCell<Option<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcLogos {
        const NAME: &'static str = "VcLogos";
        type Type = super::VcLogos;
    }

    impl ObjectImpl for VcLogos {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                ["changed", "files-changed"]
                    .map(|name| glib::subclass::Signal::builder(name).build())
                    .into()
            })
        }
    }
}

glib::wrapper! {
    /// The downloaded logos. Emits `files-changed` when VMs may look different,
    /// and `changed` for that and for the progress of a download.
    pub struct VcLogos(ObjectSubclass<imp::VcLogos>);
}

thread_local! {
    static LOGOS_HERE: VcLogos = glib::Object::new();
}

/// Every call returns the same object.
pub fn logos() -> VcLogos {
    LOGOS_HERE.with(Clone::clone)
}

/// Not a cache, because the app never fetches them by itself.
#[cfg(not(test))]
fn folder() -> PathBuf {
    glib::user_data_dir().join("virtual-commando/os-logos")
}

#[cfg(test)]
fn folder() -> PathBuf {
    crate::ui_tests::schema_dir().join("os-logos")
}

impl VcLogos {
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.imp().progress.get()
    }

    /// What the last download could not get.
    pub fn failed(&self) -> Vec<&'static Logo> {
        self.imp().failed.borrow().clone()
    }

    pub fn trouble(&self) -> Option<Trouble> {
        self.imp().trouble.get()
    }

    pub fn is_fresh(&self) -> bool {
        self.imp().is_fresh.get()
    }

    pub fn is_there(&self, logo: &Logo) -> bool {
        let folder = folder();
        let mut files = logo.files().into_iter();
        files.all(|file| folder.join(file.name).is_file())
    }

    /// The logos that are downloaded, and those that are not.
    pub fn sorted(&self) -> (Vec<&'static Logo>, Vec<&'static Logo>) {
        LOGOS.iter().partition(|logo| self.is_there(logo))
    }

    /// For an icon of `size` pixels on a screen with this scale, in the current
    /// style. `None` if the logo is not downloaded.
    pub fn paintable(&self, logo: &'static Logo, size: i32, scale: i32) -> Option<gdk::Paintable> {
        let mut paintables = self.imp().paintables.borrow_mut();
        let is_dark = adw::StyleManager::default().is_dark();
        let key = (logo.name, is_dark, size, scale);
        if let Some(paintable) = paintables.get(&key) {
            return Some(paintable.clone().upcast());
        }
        if !self.is_there(logo) {
            return None;
        }
        let file = gio::File::for_path(folder().join(logo.file_for(is_dark).name));
        let paintable = gtk::IconPaintable::for_file(&file, size, scale);
        paintables.insert(key, paintable.clone());
        Some(paintable.upcast())
    }

    /// Fetches `logos` on a thread of its own. Only call this for a click.
    pub async fn download(&self, logos: Vec<&'static Logo>, is_update: bool) {
        let imp = self.imp();
        if imp.progress.get().is_some() {
            return;
        }
        let files: Vec<_> = logos
            .iter()
            .flat_map(|logo| logo.files().into_iter().map(|file| (*logo, file)))
            .collect();
        let count = files.len();
        imp.progress.set(Some((0, count)));
        imp.is_fresh.set(false);
        self.emit_by_name::<()>("changed", &[]);

        let (logos, orders): (Vec<_>, Vec<_>) = files.into_iter().unzip();
        #[allow(unused_mut)]
        let mut downloader = Downloader::new();
        #[cfg(test)]
        let orders = {
            downloader.test_server = imp.test_server.borrow().clone();
            redirect_to_test(orders, downloader.test_server.as_deref())
        };
        let (send, results) = async_channel::unbounded();
        let (folder, span) = (folder(), Span::current());
        let work = move || {
            let _step = span.enter();
            for order in &orders {
                let part = steps::part("logo");
                let _part = part.enter();
                let result = downloader.fetch(order, &folder);
                let address = &order.address;
                match &result {
                    Ok(true) => tracing::info!(address, "logo downloaded"),
                    Ok(false) => tracing::info!(address, "logo is up to date"),
                    Err(problem) => tracing::warn!(address, "logo not downloaded: {problem}"),
                }
                if send.send_blocking(result).is_err() {
                    return;
                }
            }
        };
        if let Err(error) = thread::Builder::new().name("vc-logos".into()).spawn(work) {
            tracing::error!("could not start a thread for the logos: {error}");
        }

        let (mut answers, mut is_different) = (0, false);
        let mut trouble = None;
        let mut failed = Vec::new();
        while let Ok(result) = results.recv().await {
            let logo = logos[answers];
            answers += 1;
            let reason = match result {
                Ok(is_new) => {
                    is_different |= is_new;
                    Trouble::Missing
                }
                Err(problem) => {
                    failed.push(logo);
                    match problem {
                        Problem::Unreachable(_) => Trouble::Offline,
                        Problem::Disk(_) => Trouble::Disk,
                        _ => Trouble::Missing,
                    }
                }
            };
            let is_same = trouble.is_none_or(|other| other == reason);
            trouble = Some(if is_same { reason } else { Trouble::Missing });
            imp.progress.set(Some((answers, count)));
            self.emit_by_name::<()>("changed", &[]);
        }
        // Also if the thread ended too early.
        failed.extend(&logos[answers..]);
        // One can have two files.
        failed.dedup();
        tracing::info!(count, failed = failed.len(), "logos done");
        imp.trouble.set(trouble.filter(|_| !failed.is_empty()));
        imp.is_fresh.set(is_update && failed.is_empty());
        imp.failed.replace(failed);
        imp.progress.set(None);
        if is_different {
            self.files_changed();
        }
        self.emit_by_name::<()>("changed", &[]);
    }

    /// Deletes them. VMs get their letter tiles back.
    pub fn remove(&self) {
        let imp = self.imp();
        match fs::remove_dir_all(folder()) {
            Ok(()) => tracing::info!("logos removed"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!("could not remove the logos: {error}"),
        }
        imp.failed.take();
        imp.trouble.set(None);
        imp.is_fresh.set(false);
        self.files_changed();
        self.emit_by_name::<()>("changed", &[]);
    }

    fn files_changed(&self) {
        self.imp().paintables.borrow_mut().clear();
        self.emit_by_name::<()>("files-changed", &[]);
    }

    /// Downloads come from `server` instead of the internet.
    #[cfg(test)]
    pub fn use_test_server(&self, server: Option<String>) {
        self.imp().test_server.replace(server);
    }
}

/// Without a server, tests get nothing. They never reach the internet.
#[cfg(test)]
fn redirect_to_test(orders: Vec<LogoFile>, server: Option<&str>) -> Vec<LogoFile> {
    let server = server.expect("a test server");
    let new = |order: LogoFile| LogoFile {
        address: format!("{server}/{}", order.name),
        ..order
    };
    orders.into_iter().map(new).collect()
}
