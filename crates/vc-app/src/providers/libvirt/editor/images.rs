// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Picks a disk image or ISO that is already there (doc 03, section 3.7).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use virtual_commando_core::VcError;
use virtual_commando_libvirt::{DomainState, PoolOption};
use virtual_commando_xml::{DiskFormat, DiskSource, VolumeDef, VolumeType};

use super::super::devices;
use super::VcHardwareEditor;
use crate::format;
use crate::library::items;

/// What the user picked.
pub struct Image {
    pub source: DiskSource,
    /// `None` when nobody looked inside.
    pub format: Option<DiskFormat>,
}

/// Which VMs use this file, apart from the one in the editor.
fn users(editor: &VcHardwareEditor, path: &str) -> Vec<String> {
    let Some(connection) = editor.vm().connection() else {
        return Vec::new();
    };
    let own = editor.vm().id();
    let uses = |state: &DomainState| {
        [&state.live, &state.inactive].into_iter().flatten().any(|domain| {
            domain.disks().any(|disk| {
                matches!(disk.source(), Some(DiskSource::File(other) | DiskSource::Block(other)) if other == path)
            })
        })
    };
    items::<crate::library::VcVm>(connection.vms())
        .iter()
        .filter(|vm| vm.id() != own)
        .filter(|vm| vm.with(|vm| vm.data.get::<DomainState>().is_some_and(uses)))
        .map(crate::library::VcVm::display_name)
        .collect()
}

fn is_iso(volume: &VolumeDef) -> bool {
    let name = volume.name().unwrap_or_default().to_lowercase();
    name.ends_with(".iso") || name.ends_with(".img")
}

/// How long to wait before looking for new files again. libvirt has no events
/// for them.
const PAUSE: Duration = Duration::from_secs(3);

/// Reading a slow pool may take up at most one part in this many of the time.
const SHARE: u32 = 10;

type Picked = Box<dyn Fn(&VcHardwareEditor, Image)>;

/// The images in all storage pools, which stays up to date while it is open.
pub struct List {
    editor: glib::WeakRef<VcHardwareEditor>,
    dialog: adw::Dialog,
    page: adw::PreferencesPage,
    no_pools: adw::PreferencesGroup,
    refresh: gtk::Button,
    pools: RefCell<Vec<Rc<Pool>>>,
    /// Shows ISO files instead of disk images.
    media: bool,
    current: Option<DiskSource>,
    picked: Picked,
    is_closed: Cell<bool>,
}

struct Pool {
    option: PoolOption,
    group: adw::PreferencesGroup,
    /// Instead of the images, when there are none to show.
    message: adw::ActionRow,
    rows: RefCell<Vec<Row>>,
    is_loading: Cell<bool>,
    was_loaded: Cell<bool>,
    next: Cell<Option<Instant>>,
}

struct Row {
    widget: adw::ActionRow,
    volume: Rc<RefCell<VolumeDef>>,
}

/// Calls `picked` once the user chose something other than `current`. With
/// `media`, it shows ISO files instead of disk images.
pub fn choose(
    editor: &VcHardwareEditor,
    media: bool,
    current: Option<DiskSource>,
    picked: impl Fn(&VcHardwareEditor, Image) + 'static,
) -> Rc<List> {
    let title = if media {
        gettext("Insert Media")
    } else {
        gettext("Choose an Image")
    };
    let page = adw::PreferencesPage::new();
    let view = adw::ToolbarView::builder().content(&page).build();
    let header = adw::HeaderBar::new();
    view.add_top_bar(&header);
    let dialog = adw::Dialog::builder()
        .title(&title)
        .content_width(560)
        .content_height(600)
        .child(&view)
        .build();
    if let Some(current) = &current {
        // It does not have to be in a storage pool.
        let name = devices::source_name(current);
        let name = gettext("In use: {image}").replace("{image}", &name);
        header.set_title_widget(Some(&adw::WindowTitle::new(&title, &name)));
    }
    let no_pools = adw::PreferencesGroup::builder()
        .description(gettext("This host has no storage pool that is running."))
        .visible(false)
        .build();
    page.add(&no_pools);
    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(gettext("Refresh"))
        .build();
    refresh.update_property(&[gtk::accessible::Property::Label(&gettext("Refresh"))]);
    header.pack_end(&refresh);

    let list = Rc::new(List {
        editor: editor.downgrade(),
        dialog,
        page,
        no_pools,
        refresh,
        pools: RefCell::default(),
        media,
        current,
        picked: Box::new(picked),
        is_closed: Cell::default(),
    });
    // Files of another computer are not in the file chooser.
    let is_local = editor
        .vm()
        .connection()
        .is_some_and(|connection| connection.uri().contains(":///"));
    if is_local {
        header.pack_start(&list.browse_button());
    }
    let weak = Rc::downgrade(&list);
    list.refresh.connect_clicked(move |button| {
        let Some(list) = weak.upgrade() else { return };
        button.set_sensitive(false);
        glib::spawn_future_local(async move {
            for load in list.update(true).await {
                // It only fails when it is cancelled.
                let _ = load.await;
            }
            list.refresh.set_sensitive(true);
        });
    });
    let weak = Rc::downgrade(&list);
    list.dialog.connect_closed(move |_| {
        if let Some(list) = weak.upgrade() {
            list.is_closed.set(true);
        }
    });
    glib::spawn_future_local({
        let list = Rc::clone(&list);
        async move {
            list.show_pools(
                &list
                    .editor
                    .upgrade()
                    .map_or_else(Vec::new, |editor| editor.options().pools.clone()),
            );
            while !list.is_closed.get() {
                list.update(false).await;
                glib::timeout_future(PAUSE).await;
            }
        }
    });
    list.dialog.present(Some(editor));
    list
}

impl List {
    fn browse_button(self: &Rc<Self>) -> gtk::Button {
        let browse = gtk::Button::builder()
            .label(gettext("_Browse…"))
            .use_underline(true)
            .build();
        let weak = Rc::downgrade(self);
        browse.connect_clicked(move |_| {
            let Some(list) = weak.upgrade() else { return };
            glib::spawn_future_local(async move {
                let Some(editor) = list.editor.upgrade() else {
                    return;
                };
                if let Some(image) = browse_files(&editor, list.media).await {
                    list.pick(image);
                }
            });
        });
        browse
    }

    fn pick(&self, image: Image) {
        self.dialog.close();
        if let Some(editor) = self.editor.upgrade()
            && self.current.as_ref() != Some(&image.source)
        {
            (self.picked)(&editor, image);
        }
    }

    /// Starts to read every pool again. Without `now`, slow ones get a break.
    async fn update(self: &Rc<Self>, now: bool) -> Vec<glib::JoinHandle<()>> {
        let Some(editor) = self.editor.upgrade() else {
            return Vec::new();
        };
        // Otherwise, what is there stays.
        if let Ok(pools) = editor.read_pools().await {
            self.show_pools(&pools);
        }
        let pools = self.pools.borrow().clone();
        let pools = pools.into_iter().filter(|pool| {
            let is_due = pool.next.get().is_none_or(|next| next <= Instant::now());
            !pool.is_loading.get() && (now || is_due)
        });
        pools
            .map(|pool| {
                pool.is_loading.set(true);
                let (list, editor) = (Rc::clone(self), editor.clone());
                glib::spawn_future_local(async move {
                    let start = Instant::now();
                    let volumes = editor.volumes(&pool.option.name).await;
                    pool.next
                        .set(Some(Instant::now() + start.elapsed() * SHARE));
                    pool.is_loading.set(false);
                    list.show_volumes(&editor, &pool, volumes);
                })
            })
            .collect()
    }

    fn show_pools(&self, options: &[PoolOption]) {
        let mut pools = self.pools.borrow_mut();
        let same = |a: &PoolOption, b: &PoolOption| a.name == b.name && a.path == b.path;
        pools.retain(|pool| {
            let stays = options.iter().any(|option| same(option, &pool.option));
            if !stays {
                self.page.remove(&pool.group);
            }
            stays
        });
        for option in options {
            if pools.iter().any(|pool| same(option, &pool.option)) {
                continue;
            }
            let group = adw::PreferencesGroup::builder()
                .title(glib::markup_escape_text(&option.name))
                .description(glib::markup_escape_text(&option.path))
                .build();
            let message = adw::ActionRow::builder()
                .use_markup(false)
                .title(gettext("Loading…"))
                .build();
            group.add(&message);
            self.page.add(&group);
            pools.push(Rc::new(Pool {
                option: option.clone(),
                group,
                message,
                rows: RefCell::default(),
                is_loading: Cell::default(),
                was_loaded: Cell::default(),
                next: Cell::default(),
            }));
        }
        self.no_pools.set_visible(pools.is_empty());
    }

    fn show_volumes(
        self: &Rc<Self>,
        editor: &VcHardwareEditor,
        pool: &Pool,
        volumes: Result<Vec<VolumeDef>, VcError>,
    ) {
        let (title, subtitle) = match &volumes {
            Ok(_) => (gettext("Nothing here"), String::new()),
            Err(error) => (
                gettext("Could not read this storage pool"),
                error.summary().to_owned(),
            ),
        };
        pool.message.set_title(&title);
        pool.message.set_subtitle(&subtitle);
        let mut volumes = volumes.unwrap_or_default();
        volumes.retain(|volume| self.fits(&pool.option, volume));
        volumes.sort_by_cached_key(|volume| volume.name().unwrap_or_default().to_lowercase());

        let mut rows = pool.rows.borrow_mut();
        let is_same = rows.len() == volumes.len()
            && rows
                .iter()
                .zip(&volumes)
                .all(|(row, volume)| row.volume.borrow().path() == volume.path());
        if is_same {
            // For example, a file that is still being copied.
            for (row, volume) in rows.iter().zip(volumes) {
                row.widget
                    .set_subtitle(&self.describe(editor, &pool.option, &volume));
                row.volume.replace(volume);
            }
        } else {
            let focused = rows.iter().find(|row| row.widget.has_focus());
            let focused = focused.and_then(|row| row.volume.borrow().path().map(str::to_owned));
            for row in rows.drain(..) {
                pool.group.remove(&row.widget);
            }
            for volume in volumes {
                let row = self.row(editor, &pool.option, volume);
                pool.group.add(&row.widget);
                if focused.is_some() && row.volume.borrow().path() == focused.as_deref() {
                    row.widget.grab_focus();
                }
                rows.push(row);
            }
        }
        pool.message.set_visible(rows.is_empty());
        if !pool.was_loaded.replace(true) {
            let current = rows
                .iter()
                .find(|row| self.is_current(&pool.option, &row.volume.borrow()));
            if let Some(row) = current {
                // This also scrolls to it.
                row.widget.grab_focus();
            }
        }
    }

    fn is_current(&self, pool: &PoolOption, volume: &VolumeDef) -> bool {
        match &self.current {
            Some(DiskSource::File(path) | DiskSource::Block(path)) => {
                volume.path() == Some(path.as_str())
            }
            Some(DiskSource::Volume {
                pool: name,
                volume: file,
            }) => pool.name == *name && volume.name() == Some(file.as_str()),
            _ => false,
        }
    }

    fn fits(&self, pool: &PoolOption, volume: &VolumeDef) -> bool {
        volume.path().is_some()
            && !matches!(
                volume.kind(),
                Some(VolumeType::Directory | VolumeType::Network)
            )
            && (is_iso(volume) == self.media
                || (self.media && !pool.has_files())
                || self.is_current(pool, volume))
    }

    fn describe(&self, editor: &VcHardwareEditor, pool: &PoolOption, volume: &VolumeDef) -> String {
        let users = users(editor, volume.path().unwrap_or_default());
        let used = (!users.is_empty())
            .then(|| gettext("Used by {vms}").replace("{vms}", &users.join(", ")));
        devices::join(vec![
            self.is_current(pool, volume)
                .then(|| gettext("In use here")),
            volume.capacity().map(format::bytes),
            volume.format().map(|format| format.to_string()),
            used,
        ])
    }

    fn row(
        self: &Rc<Self>,
        editor: &VcHardwareEditor,
        pool: &PoolOption,
        volume: VolumeDef,
    ) -> Row {
        let is_current = self.is_current(pool, &volume);
        let title = volume.name().or(volume.path()).unwrap_or_default();
        let widget = adw::ActionRow::builder()
            .use_markup(false)
            .title(title)
            .subtitle(self.describe(editor, pool, &volume))
            .activatable(true)
            .build();
        widget.add_suffix(&gtk::Image::from_icon_name(if is_current {
            "object-select-symbolic"
        } else {
            "go-next-symbolic"
        }));
        if is_current {
            widget.add_css_class("current-image");
        }
        let volume = Rc::new(RefCell::new(volume));
        let weak = Rc::downgrade(self);
        widget.connect_activated({
            let volume = Rc::clone(&volume);
            move |_| {
                if let Some(list) = weak.upgrade() {
                    let image = image(&volume.borrow());
                    if is_current {
                        list.dialog.close();
                    } else {
                        list.pick(image);
                    }
                }
            }
        });
        Row { widget, volume }
    }
}

fn image(volume: &VolumeDef) -> Image {
    let path = volume.path().unwrap_or_default().to_owned();
    let source = if volume.kind() == Some(VolumeType::Block) {
        DiskSource::Block(path)
    } else {
        DiskSource::File(path)
    };
    // libvirt calls the format of an ISO file "iso", but reads it as raw.
    let format = volume
        .format()
        .filter(|format| !matches!(format, DiskFormat::Other(_)));
    Image { source, format }
}

async fn browse_files(editor: &VcHardwareEditor, media: bool) -> Option<Image> {
    let dialog = gtk::FileDialog::builder()
        .title(if media {
            gettext("Insert Media")
        } else {
            gettext("Choose an Image")
        })
        .build();
    let filter = gtk::FileFilter::new();
    let endings: &[&str] = if media {
        filter.set_name(Some(&gettext("Disc images")));
        &["iso", "img"]
    } else {
        filter.set_name(Some(&gettext("Disk images")));
        &["qcow2", "raw", "img", "vmdk", "vdi", "vhdx"]
    };
    for ending in endings {
        filter.add_suffix(ending);
    }
    let all = gtk::FileFilter::new();
    all.set_name(Some(&gettext("All files")));
    all.add_pattern("*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    filters.append(&all);
    dialog.set_filters(Some(&filters));
    let window = editor.root().and_downcast::<gtk::Window>();
    let file = dialog.open_future(window.as_ref()).await.ok()?;
    let path = file.path()?;
    let source = path.to_str()?.to_owned();
    let format = path
        .extension()
        .and_then(|ending| ending.to_str())
        .map(|ending| match ending.to_lowercase().as_str() {
            "iso" | "img" | "raw" => DiskFormat::Raw,
            other => DiskFormat::from(other),
        })
        .filter(|format| !matches!(format, DiskFormat::Other(_)));
    Some(Image {
        source: DiskSource::File(source),
        format,
    })
}

#[cfg(test)]
impl List {
    pub fn is_loaded(&self) -> bool {
        let pools = self.pools.borrow();
        !pools.is_empty() && pools.iter().all(|pool| pool.was_loaded.get())
    }

    /// As if these were all files in the first pool.
    pub fn show_files(self: &Rc<Self>, names: &[&str]) {
        let volumes = names.iter().map(|name| {
            let mut volume = VolumeDef::new(name, 1 << 30, &DiskFormat::Qcow2);
            volume.set_path(Some(&format!("/images/{name}")));
            volume
        });
        let pool = Rc::clone(&self.pools.borrow()[0]);
        let editor = self.editor.upgrade().unwrap();
        self.show_volumes(&editor, &pool, Ok(volumes.collect()));
    }

    /// The current one has a star.
    pub fn names(&self) -> Vec<String> {
        let pools = self.pools.borrow();
        let rows = pools[0].rows.borrow();
        let name = |row: &Row| {
            let is_current = row.widget.has_css_class("current-image");
            format!(
                "{}{}",
                row.widget.title(),
                if is_current { " *" } else { "" }
            )
        };
        rows.iter().map(name).collect()
    }
}
