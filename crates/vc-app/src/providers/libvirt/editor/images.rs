// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Picks a disk image or ISO that is already there (doc 03, section 3.7).

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use virtual_commando_core::{BoxFuture, ErrorKind, VcError};
use virtual_commando_libvirt::{DomainState, LibvirtConnection, PoolOption};
use virtual_commando_xml::{DiskFormat, DiskSource, VolumeDef, VolumeType};

use super::super::{call, devices};
use super::VcHardwareEditor;
use crate::library::{VcConnection, VcVm, items};
use crate::logging::steps::{self, N_, Step};
use crate::{errors, format};

/// What the user picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub source: DiskSource,
    /// Never missing, because libvirt would read the image as raw then.
    pub format: DiskFormat,
}

/// Who needs an image, and where its questions appear.
#[derive(Clone)]
pub struct Place {
    parent: glib::WeakRef<gtk::Widget>,
    connection: glib::WeakRef<VcConnection>,
    /// The VM that gets the image, if it is there already.
    vm: Option<VcVm>,
    /// It keeps what was read.
    editor: glib::WeakRef<VcHardwareEditor>,
}

impl Place {
    pub fn new(parent: &impl IsA<gtk::Widget>, connection: &VcConnection) -> Self {
        Self {
            parent: parent.upcast_ref().downgrade(),
            connection: connection.downgrade(),
            vm: None,
            editor: glib::WeakRef::new(),
        }
    }

    fn of_editor(editor: &VcHardwareEditor) -> Self {
        let vm = editor.vm().clone();
        Self {
            parent: editor.upcast_ref::<gtk::Widget>().downgrade(),
            connection: vm
                .connection()
                .map_or_else(glib::WeakRef::new, |connection| connection.downgrade()),
            vm: Some(vm),
            editor: editor.downgrade(),
        }
    }

    fn libvirt<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&LibvirtConnection) -> BoxFuture<'static, Result<T, VcError>>,
    ) -> BoxFuture<'static, Result<T, VcError>> {
        match self.connection.upgrade() {
            Some(connection) => call(&connection, ask),
            None => Box::pin(std::future::ready(Err(VcError::connection_lost()))),
        }
    }

    fn is_local(&self) -> bool {
        let connection = self.connection.upgrade();
        connection.is_some_and(|connection| connection.uri().contains(":///"))
    }

    async fn pools(&self) -> Result<Vec<PoolOption>, VcError> {
        match self.editor.upgrade() {
            Some(editor) => editor.read_pools().await,
            None => self.libvirt(LibvirtConnection::pools).await,
        }
    }

    async fn volumes(&self, pool: &str) -> Result<Vec<VolumeDef>, VcError> {
        match self.editor.upgrade() {
            Some(editor) => editor.volumes(pool).await,
            None => self.libvirt(|libvirt| libvirt.volumes(pool)).await,
        }
    }
}

/// Which VMs use this file, apart from the one that the image is for.
pub fn users(place: &Place, path: &str) -> Vec<String> {
    let Some(connection) = place.connection.upgrade() else {
        return Vec::new();
    };
    let own = place.vm.as_ref().map(VcVm::id);
    let uses = |state: &DomainState| {
        [&state.live, &state.inactive].into_iter().flatten().any(|domain| {
            domain.disks().any(|disk| {
                matches!(disk.source(), Some(DiskSource::File(other) | DiskSource::Block(other)) if other == path)
            })
        })
    };
    items::<VcVm>(connection.vms())
        .iter()
        .filter(|vm| Some(vm.id()) != own)
        .filter(|vm| vm.with(|vm| vm.data.get::<DomainState>().is_some_and(uses)))
        .map(VcVm::display_name)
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

/// The format that the name of an image promises. `None` for an ending that
/// says nothing certain, such as `.img`.
fn format_of_name(source: &DiskSource) -> Option<DiskFormat> {
    let (DiskSource::File(path) | DiskSource::Block(path)) = source else {
        return None;
    };
    let ending = Path::new(path).extension()?.to_str()?.to_lowercase();
    match ending.as_str() {
        "iso" | "raw" => Some(DiskFormat::Raw),
        // QEMU and libvirt call it by the name of the program it is from.
        "vhd" | "vpc" => Some(DiskFormat::Vpc),
        "qcow2" | "qcow" | "qed" | "vmdk" | "vdi" | "vhdx" => Some(DiskFormat::from(&*ending)),
        _ => None,
    }
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Certain(DiskFormat),
    /// The user has to choose between what the name and the content say.
    /// `is_read` is `false` if nobody could look into the image.
    Ask {
        named: DiskFormat,
        other: DiskFormat,
        is_read: bool,
    },
    /// libvirt does not know it, so no VM can run from it.
    Unsupported,
}

/// `found` is what the content looks like, if it could be read. It never wins
/// by itself over a name that says something else: a guest can write the header
/// of another format into a raw image, and one that names a file of the host as
/// its base would then show that file to the guest.
fn judge(named: Option<DiskFormat>, found: Option<DiskFormat>, media: bool) -> Verdict {
    let is_vhdx = |format: &DiskFormat| format.as_str() == "vhdx";
    if found.as_ref().is_some_and(is_vhdx)
        || (named.as_ref().is_some_and(is_vhdx) && matches!(found, None | Some(DiskFormat::Raw)))
    {
        return Verdict::Unsupported;
    }
    match (named, found) {
        (Some(named), Some(found)) if named != found => Verdict::Ask {
            named,
            other: found,
            is_read: true,
        },
        (Some(named), _) => Verdict::Certain(named),
        (None, Some(DiskFormat::Raw)) => Verdict::Certain(DiskFormat::Raw),
        (None, Some(found)) => Verdict::Ask {
            named: DiskFormat::Raw,
            other: found,
            is_read: true,
        },
        // CDs and floppies are raw, as good as always.
        (None, None) if media => Verdict::Certain(DiskFormat::Raw),
        (None, None) => Verdict::Ask {
            named: DiskFormat::Raw,
            other: DiskFormat::Qcow2,
            is_read: false,
        },
    }
}

pub enum Choice {
    /// An image that does not exist yet.
    New,
    Existing(Image),
}

type Picked = Box<dyn Fn(Choice)>;

/// The images in all storage pools, which stays up to date while it is open.
pub struct List {
    place: Place,
    dialog: adw::Dialog,
    page: adw::PreferencesPage,
    /// Offers a new image. Drives do not have it.
    create: adw::ActionRow,
    no_pools: adw::PreferencesGroup,
    refresh: gtk::Button,
    pools: RefCell<Vec<Rc<Pool>>>,
    /// Shows ISO files instead of disk images.
    media: bool,
    current: Option<DiskSource>,
    picked: Picked,
    is_closed: Cell<bool>,
    /// While it finds out the format of an image.
    is_checking: Cell<bool>,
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
/// `media`, it shows ISO files instead of disk images, and offers no new one.
pub fn choose(
    editor: &VcHardwareEditor,
    media: bool,
    current: Option<DiskSource>,
    picked: impl Fn(&VcHardwareEditor, Choice) + 'static,
) -> Rc<List> {
    let weak = editor.downgrade();
    let picked = move |choice| {
        if let Some(editor) = weak.upgrade() {
            picked(&editor, choice);
        }
    };
    let pools = editor.options().pools.clone();
    choose_at(
        Place::of_editor(editor),
        pools,
        media,
        !media,
        current,
        picked,
    )
}

/// The same for anyone else. `pools` is what is known already.
pub fn choose_at(
    place: Place,
    pools: Vec<PoolOption>,
    media: bool,
    offers_new: bool,
    current: Option<DiskSource>,
    picked: impl Fn(Choice) + 'static,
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
    let create = adw::ActionRow::builder()
        .title(gettext("Create New Disk"))
        .use_markup(false)
        .activatable(true)
        .build();
    create.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
    create.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    if offers_new {
        let group = adw::PreferencesGroup::new();
        group.add(&create);
        page.add(&group);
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
        place,
        dialog,
        page,
        create,
        no_pools,
        refresh,
        pools: RefCell::default(),
        media,
        current,
        picked: Box::new(picked),
        is_closed: Cell::default(),
        is_checking: Cell::default(),
    });
    // Files of another computer are not in the file chooser.
    if list.place.is_local() {
        header.pack_start(&list.browse_button());
    }
    let weak = Rc::downgrade(&list);
    list.create.connect_activated(move |_| {
        let Some(list) = weak.upgrade() else { return };
        list.dialog.close();
        (list.picked)(Choice::New);
    });
    let weak = Rc::downgrade(&list);
    list.refresh.connect_clicked(move |button| {
        let Some(list) = weak.upgrade() else { return };
        button.set_sensitive(false);
        steps::spawn(async move {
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
    steps::spawn({
        let list = Rc::clone(&list);
        async move {
            list.show_pools(&pools);
            while !list.is_closed.get() {
                list.update(false).await;
                glib::timeout_future(PAUSE).await;
            }
        }
    });
    list.dialog.present(list.place.parent.upgrade().as_ref());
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
            steps::spawn(async move {
                if let Some(source) = browse_files(&list.place, list.media).await {
                    list.check_and_pick(source, None).await;
                }
            });
        });
        browse
    }

    fn pick(&self, image: Image) {
        self.dialog.close();
        if self.current.as_ref() != Some(&image.source) {
            (self.picked)(Choice::Existing(image));
        }
    }

    /// Picks an image once its format is clear. `reported` is what libvirt says
    /// that it is, if it knows the image.
    pub async fn check_and_pick(&self, source: DiskSource, reported: Option<DiskFormat>) {
        if self.is_checking.replace(true) {
            return;
        }
        if let Some(format) = find_format(&self.place, &source, reported, self.media).await
            // Another image can be picked while this one is slow.
            && !self.is_closed.get()
        {
            self.pick(Image { source, format });
        }
        self.is_checking.set(false);
    }

    /// Starts to read every pool again. Without `now`, slow ones get a break.
    async fn update(self: &Rc<Self>, now: bool) -> Vec<glib::JoinHandle<()>> {
        // Otherwise, what is there stays.
        if let Ok(pools) = self.place.pools().await {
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
                let list = Rc::clone(self);
                steps::spawn(async move {
                    let start = Instant::now();
                    let volumes = list.place.volumes(&pool.option.name).await;
                    pool.next
                        .set(Some(Instant::now() + start.elapsed() * SHARE));
                    pool.is_loading.set(false);
                    list.show_volumes(&pool, volumes);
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
        let can_create = options.iter().any(PoolOption::has_files);
        self.create.set_sensitive(can_create);
        self.create.set_subtitle(&if can_create {
            gettext("An empty image in a storage pool")
        } else {
            gettext("Needs a running storage pool that is a folder")
        });
    }

    fn show_volumes(self: &Rc<Self>, pool: &Pool, volumes: Result<Vec<VolumeDef>, VcError>) {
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
                    .set_subtitle(&self.describe(&pool.option, &volume));
                row.volume.replace(volume);
            }
        } else {
            let focused = rows.iter().find(|row| row.widget.has_focus());
            let focused = focused.and_then(|row| row.volume.borrow().path().map(str::to_owned));
            for row in rows.drain(..) {
                pool.group.remove(&row.widget);
            }
            for volume in volumes {
                let row = self.row(&pool.option, volume);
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

    fn describe(&self, pool: &PoolOption, volume: &VolumeDef) -> String {
        let users = users(&self.place, volume.path().unwrap_or_default());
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

    fn row(self: &Rc<Self>, pool: &PoolOption, volume: VolumeDef) -> Row {
        let is_current = self.is_current(pool, &volume);
        let title = volume.name().or(volume.path()).unwrap_or_default();
        let widget = adw::ActionRow::builder()
            .use_markup(false)
            .title(title)
            .subtitle(self.describe(pool, &volume))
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
                    if is_current {
                        list.dialog.close();
                        return;
                    }
                    match image(&volume.borrow()) {
                        (source, Some(format)) => list.pick(Image { source, format }),
                        (source, None) => {
                            let reported = volume.borrow().format();
                            steps::spawn(async move {
                                list.check_and_pick(source, reported.and(Some(DiskFormat::Raw)))
                                    .await;
                            });
                        }
                    }
                }
            }
        });
        Row { widget, volume }
    }
}

/// What to read an image as. `None` if it can't be used, or the user does not
/// want it. `reported` is what libvirt says that it is, if it knows the image.
pub async fn find_format(
    place: &Place,
    source: &DiskSource,
    reported: Option<DiskFormat>,
    media: bool,
) -> Option<DiskFormat> {
    let found = place.libvirt(|libvirt| libvirt.image_format(source)).await;
    let found = found.ok().flatten().or(reported);
    let verdict = judge(format_of_name(source), found.clone(), media);
    tracing::info!(
        found = found.as_ref().map(DiskFormat::as_str),
        ?verdict,
        "checked the format of the image"
    );
    match verdict {
        Verdict::Certain(format) => Some(format),
        Verdict::Ask {
            named,
            other,
            is_read,
            // The dialog can be closed by now.
        } if place
            .parent
            .upgrade()
            .is_some_and(|parent| parent.is_mapped()) =>
        {
            ask_format(place, named, other, is_read).await
        }
        Verdict::Ask { .. } => None,
        Verdict::Unsupported => {
            let error = VcError::new(
                ErrorKind::Unsupported,
                gettext(
                    "Virtual machines cannot run from a VHDX image. Convert it to another format first, such as qcow2.",
                ),
            );
            if let Some(parent) = place.parent.upgrade() {
                errors::show_with_heading(&parent, &gettext("This Image Cannot Be Used"), &error);
            }
            None
        }
    }
}

/// Without a format when the one that libvirt found is not certain. The list
/// shows the others, so the user knows them.
fn image(volume: &VolumeDef) -> (DiskSource, Option<DiskFormat>) {
    let path = volume.path().unwrap_or_default().to_owned();
    if volume.kind() == Some(VolumeType::Block) {
        // Here, it can be the type of a partition.
        let format = volume
            .format()
            .filter(|format| !matches!(format, DiskFormat::Other(_)));
        let format = format.unwrap_or(DiskFormat::Raw);
        return (DiskSource::Block(path), Some(format));
    }
    // libvirt says "raw" for everything that it does not recognise, such as a
    // VHD with a fixed size, and "iso" for an ISO file.
    let format = volume.format().filter(|format| match format {
        DiskFormat::Raw => false,
        DiskFormat::Other(other) => other == "qcow",
        _ => true,
    });
    (DiskSource::File(path), format)
}

/// Asks how to read an image when its name and its content do not agree, or
/// when neither says it.
async fn ask_format(
    place: &Place,
    named: DiskFormat,
    other: DiskFormat,
    is_read: bool,
) -> Option<DiskFormat> {
    let warning = gettext(
        "With the wrong format, the virtual machine cannot start from the image, and writing to it can destroy its data.",
    );
    let body = if !is_read {
        let text = gettext(
            "Its name does not say it, and Virtual Commando has no permission to look into the image. If it is neither {named} nor {other}, choose the right “Image format” under Advanced afterwards.",
        );
        format!("{text}\n\n{warning}")
    } else if other == DiskFormat::Raw {
        // For example, libvirt does not recognise a VHD with a fixed size.
        gettext(
            "The name of this image says {named}, but its content was not recognised as that. If you are not sure, read it as {named}. If that is wrong, the virtual machine does not start, but the image is not damaged. Reading it as {other} by mistake can destroy its data.",
        )
    } else {
        let text = gettext(
            "The content of this image looks like {other}, but its name does not say so. If a virtual machine used it as {named} until now, stay with {named}, because the guest can have written what looks like {other}.",
        );
        format!("{text}\n\n{warning}")
    };
    let fill = |text: String| {
        text.replace("{named}", named.as_str())
            .replace("{other}", other.as_str())
    };
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Which Format Does the Image Have?"))
        .body(fill(body))
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("named", &fill(gettext("Read as {named}")));
    dialog.add_response("other", &fill(gettext("Read as {other}")));
    let answer = dialog.choose_future(place.parent.upgrade().as_ref()).await;
    let chosen = match answer.as_str() {
        "named" => Some(named),
        "other" => Some(other),
        _ => None,
    };
    let step = Step::new("vm.choose-format", N_("Question: which image format?"));
    let shown = chosen.as_ref().map_or("cancel", DiskFormat::as_str);
    let step = match &place.vm {
        Some(vm) => step.vm(vm),
        None => step,
    };
    step.answer(shown).start();
    chosen
}

pub async fn browse_files(place: &Place, media: bool) -> Option<DiskSource> {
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
        &["qcow2", "raw", "img", "vmdk", "vdi", "vhd"]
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
    let window = place.parent.upgrade().and_then(|parent| parent.root());
    let window = window.and_downcast::<gtk::Window>();
    let file = dialog.open_future(window.as_ref()).await.ok()?;
    let path = file.path()?;
    Some(DiskSource::File(path.to_str()?.to_owned()))
}

#[cfg(test)]
impl List {
    pub fn create_row(&self) -> &adw::ActionRow {
        &self.create
    }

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
        self.show_volumes(&pool, Ok(volumes.collect()));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_format_is_never_taken_silently() {
        let check = |name: &str, found: Option<&str>| {
            let source = DiskSource::File(format!("/images/{name}"));
            match judge(format_of_name(&source), found.map(DiskFormat::from), false) {
                Verdict::Certain(format) => format.to_string(),
                Verdict::Ask { named, other, .. } => format!("{named} or {other}?"),
                Verdict::Unsupported => "no".into(),
            }
        };
        assert_eq!(check("a.vhd", Some("vpc")), "vpc");
        assert_eq!(check("A.VHD", None), "vpc");
        // libvirt says this about a VHD with a fixed size.
        assert_eq!(check("a.vhd", Some("raw")), "vpc or raw?");
        assert_eq!(check("a.img", Some("raw")), "raw");
        assert_eq!(check("a", Some("raw")), "raw");
        // A guest can write such a header.
        assert_eq!(check("a.img", Some("qcow2")), "raw or qcow2?");
        assert_eq!(check("a.raw", Some("qcow2")), "raw or qcow2?");
        assert_eq!(check("a.img", None), "raw or qcow2?");
        assert_eq!(check("a.qcow2", None), "qcow2");
        assert_eq!(check("a.vhdx", Some("vhdx")), "no");
        assert_eq!(check("a.vhdx", None), "no");
        assert_eq!(check("a.img", Some("vhdx")), "no");
        // No questions for a floppy.
        assert_eq!(judge(None, None, true), Verdict::Certain(DiskFormat::Raw));
    }

    #[test]
    fn formats_of_a_pool_that_are_not_certain_are_checked() {
        let format = |kind: VolumeType, format: &str| {
            let mut volume = VolumeDef::new("a", 1, &DiskFormat::from(format));
            volume.set_kind(Some(kind));
            image(&volume).1.map(|format| format.to_string())
        };
        assert_eq!(format(VolumeType::File, "vpc").as_deref(), Some("vpc"));
        assert_eq!(format(VolumeType::File, "qcow").as_deref(), Some("qcow"));
        assert_eq!(format(VolumeType::File, "raw"), None);
        assert_eq!(format(VolumeType::File, "iso"), None);
        assert_eq!(format(VolumeType::Block, "linux").as_deref(), Some("raw"));
    }
}
