// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Adds storage pools and volumes, and changes volumes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use virtual_commando_core::{KeepReason, VcError};
use virtual_commando_libvirt::{PoolState, VolumeRole, VolumeState};
use virtual_commando_xml::{DiskFormat, VolumeDef};

use super::storage::{VcStoragePage, can_make_volumes};
use super::{
    CheckedRow, FormDialog, call, confirm, find_vms, free_name, is_local, name_problem,
    read_only_row, refuse, toast,
};
use crate::delete_dialog::reason;
use crate::logging::steps::{self, N_, Step};
use crate::{errors, format};

const GIB: u64 = 1 << 30;
/// So that not every key makes the app look for a file.
const LOOK_PAUSE: Duration = Duration::from_millis(400);

fn gib_row(title: &str, value: f64) -> adw::SpinRow {
    adw::SpinRow::builder()
        .title(title)
        .adjustment(&gtk::Adjustment::new(value, 1.0, 65536.0, 1.0, 10.0, 0.0))
        .numeric(true)
        .build()
}

fn path_problem(path: &str, pools: &[PoolState]) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    let is_same = |pool: &&PoolState| {
        let other = pool.definition.path().unwrap_or_default();
        other.trim_end_matches('/') == trimmed
    };
    if !path.starts_with('/') {
        Some(gettext("The path has to start with /"))
    } else if trimmed.is_empty() {
        Some(gettext("The whole computer can't be a storage pool"))
    } else {
        let pool = pools.iter().find(is_same)?;
        let text = gettext("The storage pool “{name}” already has this folder");
        Some(text.replace("{name}", &pool.name))
    }
}

pub fn add_pool(page: &VcStoragePage) {
    let form = FormDialog::new(&gettext("Add Storage Pool"), &gettext("_Add"));
    let pools = page.pools();
    let taken: Vec<String> = pools.iter().map(|pool| pool.name.clone()).collect();
    let name = CheckedRow::new(&gettext("Name"));
    let folder = CheckedRow::new(&gettext("Folder on the host"));
    // Files of another computer are not in the file chooser.
    if is_local(page.connection()) {
        let browse = gtk::Button::builder()
            .label(gettext("_Browse…"))
            .use_underline(true)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let row = folder.row.clone();
        let handler = browse.connect_clicked(move |_| {
            let row = row.clone();
            steps::spawn(async move {
                let window = row.root().and_downcast::<gtk::Window>();
                let dialog = gtk::FileDialog::builder()
                    .title(gettext("Choose a Folder"))
                    .build();
                let picked = dialog.select_folder_future(window.as_ref()).await;
                let path = picked.ok().and_then(|folder| folder.path());
                if let Some(path) = path.as_ref().and_then(|path| path.to_str()) {
                    row.set_text(path);
                }
            });
        });
        form.keep(&browse, handler);
        folder.row.add_suffix(&browse);
    }
    let group = form.add_group("", &[name.row.upcast_ref(), folder.row.upcast_ref()]);
    group.set_description(Some(&gettext(
        "The disk images in this folder become its volumes. A folder that does not exist gets made.",
    )));
    let autostart = adw::SwitchRow::builder()
        .title(gettext("Start with the host"))
        .active(true)
        .build();
    form.add_group("", &[autostart.upcast_ref()]);
    let suggestion = free_name("images", |name| taken.iter().any(|other| other == name));
    name.row.set_text(&suggestion);
    form.check(&[&name, &folder], {
        let (name, folder) = (name.clone(), folder.clone());
        move || {
            let is_named = name.show_problem(name_problem(&name.text(), &taken).as_deref());
            let path = folder.text();
            let problem = path_problem(&path, &pools);
            // Nobody has done anything wrong yet.
            let shown = problem.as_deref().filter(|_| !path.is_empty());
            folder.show_problem(shown);
            is_named && problem.is_none()
        }
    });
    let step = {
        let name = name.clone();
        move || Step::new("pool.create", N_("Add a storage pool")).target(name.text())
    };
    let work = {
        let (page, name) = (page.clone(), name.clone());
        move || {
            let (page, name, path) = (page.clone(), name.text(), folder.text());
            let autostart = autostart.is_active();
            tracing::info!(path, autostart, "new storage pool");
            let work = call(page.connection(), |libvirt| {
                libvirt.create_folder_pool(&name, &path, autostart)
            });
            async move {
                page.show_next(work.await?);
                let text = gettext("The storage pool “{name}” is running");
                toast(&page, &text.replace("{name}", &name));
                Ok(())
            }
        }
    };
    form.connect_accept(&gettext("Could Not Add the Storage Pool"), step, work);
    form.present(page, &name.row);
}

/// The file name for what the user typed. Without the right ending, other
/// programs would not know what it is.
fn file_name(typed: &str, format: &DiskFormat) -> String {
    let ending = if *format == DiskFormat::Raw {
        "img"
    } else {
        format.as_str()
    };
    let has_ending = |ending: &str| {
        let name = typed.to_lowercase();
        name.len() > ending.len() + 1 && name.ends_with(&format!(".{ending}"))
    };
    if typed.is_empty() || has_ending(ending) || (ending == "img" && has_ending("raw")) {
        typed.to_owned()
    } else {
        format!("{typed}.{ending}")
    }
}

/// `name` with something before its ending, such as "web-copy.qcow2".
fn copy_name(name: &str, taken: &[String]) -> String {
    let (stem, ending) = match name.rsplit_once('.') {
        Some((stem, ending)) if !stem.is_empty() => (stem, format!(".{ending}")),
        _ => (name, String::new()),
    };
    let is_taken = |stem: &str| taken.contains(&format!("{stem}{ending}"));
    let stem = free_name(&format!("{stem}-copy"), is_taken);
    format!("{stem}{ending}")
}

/// The names that are in use in the pool that the page shows.
fn names(page: &VcStoragePage) -> Vec<String> {
    let volumes = page.volumes();
    volumes.iter().map(|it| it.name().to_owned()).collect()
}

/// The path of the image that a new volume is based on, if any.
#[derive(Clone)]
struct BackingRow {
    row: CheckedRow,
    /// What is at the path, once libvirt has found it.
    found: Rc<RefCell<Option<VolumeDef>>>,
}

impl BackingRow {
    fn new(page: &VcStoragePage, pool: &PoolState, form: &FormDialog) -> Self {
        let row = CheckedRow::new(&gettext("Backing file"));
        let menu = gio::Menu::new();
        let known = gio::Menu::new();
        for volume in page.volumes() {
            let can_be = matches!(
                volume.definition.format(),
                Some(DiskFormat::Qcow2 | DiskFormat::Raw)
            ) && matches!(volume.role, VolumeRole::Disk | VolumeRole::BaseImage);
            if let Some(path) = volume.definition.path().filter(|_| can_be) {
                let item = gio::MenuItem::new(None, None);
                // Not a mnemonic.
                let label = volume.name().replace('_', "__");
                item.set_label(Some(&label));
                item.set_action_and_target_value(Some("backing.pick"), Some(&path.to_variant()));
                known.append_item(&item);
            }
        }
        menu.append_section(Some(&pool.name), &known);
        // Files of another computer are not in the file chooser.
        if is_local(page.connection()) {
            let files = gio::Menu::new();
            files.append(Some(&gettext("_Browse…")), Some("backing.browse"));
            menu.append_section(None, &files);
        }
        let choose = gtk::MenuButton::builder()
            .icon_name("folder-open-symbolic")
            .tooltip_text(gettext("Choose an image"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .menu_model(&menu)
            .build();
        choose.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Choose an image",
        ))]);
        row.row.add_suffix(&choose);
        let actions = gio::SimpleActionGroup::new();
        let pick = gio::SimpleAction::new("pick", Some(glib::VariantTy::STRING));
        let entry = row.row.clone();
        let handler = pick.connect_activate(move |_, path| {
            entry.set_text(path.and_then(glib::Variant::str).unwrap_or_default());
        });
        form.keep(&pick, handler);
        actions.add_action(&pick);
        let browse = gio::SimpleAction::new("browse", None);
        let entry = row.row.clone();
        let folder = pool.definition.path().map(gio::File::for_path);
        let handler = browse.connect_activate(move |_, _| {
            let (row, folder) = (entry.clone(), folder.clone());
            steps::spawn(async move {
                let window = row.root().and_downcast::<gtk::Window>();
                let dialog = gtk::FileDialog::builder()
                    .title(gettext("Choose the Backing File"))
                    .build();
                dialog.set_initial_folder(folder.as_ref());
                let picked = dialog.open_future(window.as_ref()).await;
                let path = picked.ok().and_then(|file| file.path());
                if let Some(path) = path.as_ref().and_then(|path| path.to_str()) {
                    row.set_text(path);
                }
            });
        });
        form.keep(&browse, handler);
        actions.add_action(&browse);
        row.row.insert_action_group("backing", Some(&actions));
        Self {
            row,
            found: Rc::default(),
        }
    }

    fn is_empty(&self) -> bool {
        self.row.text().is_empty()
    }

    /// Whether the new volume can be made with what is there.
    fn is_ready(&self) -> bool {
        self.is_empty() || self.found.borrow().is_some()
    }

    /// Looks for the file after each change, and then calls `react`.
    fn connect_found(&self, page: &VcStoragePage, form: &FormDialog, react: impl Fn() + 'static) {
        let react = Rc::new(react);
        let (this, connection) = (self.clone(), page.connection().clone());
        let count = Rc::new(Cell::new(0));
        let handler = self.row.row.connect_changed(move |_| {
            let path = this.row.text();
            count.set(count.get() + 1);
            this.found.take();
            let problem = (!path.is_empty() && !path.starts_with('/'))
                .then(|| gettext("The path has to start with /"));
            let is_right = this.row.show_problem(problem.as_deref());
            react();
            if path.is_empty() || !is_right {
                return;
            }
            let (this, connection) = (this.clone(), connection.clone());
            let (count, now, react) = (Rc::clone(&count), count.get(), Rc::clone(&react));
            glib::spawn_future_local(async move {
                glib::timeout_future(LOOK_PAUSE).await;
                if count.get() != now {
                    return;
                }
                let found = call(&connection, |it| it.volume_at(&path)).await;
                if count.get() != now {
                    return;
                }
                let problem = match &found {
                    Ok(Some(_)) => None,
                    Ok(None) => Some(gettext("There is no disk image at this path")),
                    Err(error) => Some(error.summary().to_owned()),
                };
                this.row.show_problem(problem.as_deref());
                this.found.replace(found.ok().flatten());
                react();
            });
        });
        form.keep(&self.row.row, handler);
    }
}

pub fn new_volume(page: &VcStoragePage, pool: &PoolState) {
    let form = FormDialog::new(&gettext("New Volume"), &gettext("_Create"));
    let taken = names(page);
    let name = CheckedRow::new(&gettext("Name"));
    let formats = [DiskFormat::Qcow2, DiskFormat::Raw];
    let kind = adw::ComboRow::builder()
        .title(gettext("Format"))
        .model(&gtk::StringList::new(&["qcow2", "raw"]))
        .build();
    let size = gib_row(&gettext("Size (GiB)"), 20.0);
    let group = form.add_group(
        "",
        &[name.row.upcast_ref(), kind.upcast_ref(), size.upcast_ref()],
    );
    let free = pool.definition.available();
    if let Some(free) = free {
        let text = gettext("{size} are free in “{pool}”.");
        let text = text.replace("{size}", &format::bytes(free));
        let text = text.replace("{pool}", &pool.name);
        group.set_description(Some(&glib::markup_escape_text(&text)));
    }
    let advanced = adw::ExpanderRow::builder()
        .title(gettext("Advanced"))
        .build();
    let backing = BackingRow::new(page, pool, &form);
    let full = adw::SwitchRow::builder()
        .title(gettext("Allocate the entire volume now"))
        .build();
    advanced.add_row(&backing.row.row);
    advanced.add_row(&full);
    form.add_group("", &[advanced.upcast_ref()]);
    // A dialog keeps the height that it opens with.
    let rows = [backing.row.row.clone().upcast(), full.clone().upcast()];
    let handler = advanced.connect_expanded_notify(glib::clone!(
        #[weak(rename_to = dialog)]
        form.dialog,
        move |advanced| {
            let height = |widget: &gtk::Widget| {
                let width = dialog.content_width();
                widget.measure(gtk::Orientation::Vertical, width).1
            };
            let closed = dialog.child().map_or(-1, |content| height(&content));
            let open = closed + rows.iter().map(height).sum::<i32>();
            dialog.set_content_height(if advanced.is_expanded() { open } else { -1 });
        }
    ));
    form.keep(&advanced, handler);

    let start = free_name("disk", |name| {
        let names = formats.each_ref().map(|format| file_name(name, format));
        names.iter().any(|name| taken.contains(name))
    });
    name.row.set_text(&start);
    let selected = {
        let (name, kind) = (name.clone(), kind.clone());
        move || {
            let format = formats[kind.selected().min(1) as usize].clone();
            (file_name(&name.text(), &format), format)
        }
    };
    // Shows what fits together, and says whether it can be made.
    let update = {
        let (name, kind, size) = (name.clone(), kind.clone(), size.clone());
        let (backing, full, selected) = (backing.clone(), full.clone(), selected.clone());
        let form = form.clone();
        Rc::new(move || {
            let is_raw = kind.selected() == 1;
            kind.set_subtitle(&if is_raw {
                gettext("A little faster, but without snapshots inside the image")
            } else {
                gettext("Can have snapshots")
            });
            let row = &backing.row.row;
            row.set_sensitive(!is_raw);
            row.set_tooltip_text(
                is_raw
                    .then(|| gettext("Only qcow2 images can have a backing file"))
                    .as_deref(),
            );
            let is_based = !is_raw && !backing.is_empty();
            full.set_sensitive(!is_based);
            full.set_subtitle(&if is_based {
                gettext("Not possible with a backing file")
            } else {
                gettext("Reserves all of the space, so it can't run out later")
            });
            if is_based {
                full.set_active(false);
            }
            let capacity = size.value() as u64 * GIB;
            let base = backing
                .found
                .borrow()
                .as_ref()
                .and_then(VolumeDef::capacity);
            let base = base.filter(|_| is_based).unwrap_or(0);
            let problem = if capacity < base {
                let text = gettext("Its backing file has {size}, so it can't be smaller");
                Some(text.replace("{size}", &format::bytes(base)))
            } else if full.is_active() && free.is_some_and(|free| capacity > free) {
                Some(gettext(
                    "There is not enough free space to allocate all of it",
                ))
            } else {
                None
            };
            let text = if is_based {
                gettext("Only stores what is different from the backing file")
            } else if full.is_active() {
                gettext("Takes up all of this space on the host right away")
            } else {
                gettext("Only takes up space on the host when the guest uses it")
            };
            size.set_subtitle(problem.as_ref().unwrap_or(&text));
            if problem.is_some() {
                size.add_css_class("error");
            } else {
                size.remove_css_class("error");
            }
            let is_named = name.show_problem(name_problem(&selected().0, &taken).as_deref());
            let has_base = is_raw || backing.is_ready();
            form.set_valid(is_named && has_base && problem.is_none());
        })
    };
    let handler = kind.connect_selected_notify({
        let (update, full) = (Rc::clone(&update), full.clone());
        move |kind| {
            full.set_active(kind.selected() == 1);
            update();
        }
    });
    form.keep(&kind, handler);
    let react = Rc::clone(&update);
    form.keep(&full, full.connect_active_notify(move |_| react()));
    let react = Rc::clone(&update);
    form.keep(&size, size.connect_value_notify(move |_| react()));
    let react = Rc::clone(&update);
    form.keep(&name.row, name.row.connect_changed(move |_| react()));
    update();
    backing.connect_found(page, &form, {
        let (backing, size) = (backing.clone(), size.clone());
        move || {
            let base = backing
                .found
                .borrow()
                .as_ref()
                .and_then(VolumeDef::capacity);
            let base = base.unwrap_or(0).div_ceil(GIB) as f64;
            if size.value() < base {
                size.set_value(base);
            }
            update();
        }
    });

    let folder = pool.definition.path().unwrap_or_default().to_owned();
    let step = {
        let selected = selected.clone();
        move || {
            let step = Step::new("volume.create", N_("Make a volume"));
            step.target(format!("{folder}/{}", selected().0))
        }
    };
    let work = {
        let (page, uuid) = (page.clone(), pool.uuid.clone());
        move || {
            let (name, format) = selected();
            let capacity = size.value() as u64 * GIB;
            let is_full = full.is_active();
            let base = backing.found.borrow().clone();
            let base = base.filter(|_| format == DiskFormat::Qcow2);
            let has_base = base.is_some();
            tracing::info!(
                format = format.as_str(),
                capacity,
                is_full,
                has_base,
                "new volume"
            );
            let mut volume = VolumeDef::new(&name, capacity, &format);
            if let Some(base) = base {
                volume.set_backing_path(base.path());
                volume.set_backing_format(Some(match base.format() {
                    // What is in it does not matter to QEMU.
                    Some(format) if format.as_str() != "iso" => format,
                    _ => DiskFormat::Raw,
                }));
            }
            let page = page.clone();
            // That can take long, so the sidebar shows how it goes on.
            let result = if is_full {
                let connection = page.connection();
                let job = libvirt_job(connection, |it| it.create_full_volume(&uuid, volume));
                Err(job.map(|job| page.add_job(job)))
            } else {
                Ok(call(page.connection(), |it| {
                    it.create_volume(&uuid, volume)
                }))
            };
            async move {
                match result {
                    Ok(work) => work.await?,
                    Err(started) => started?,
                }
                page.read_volumes();
                Ok(())
            }
        }
    };
    form.connect_accept(&gettext("Could Not Make the Volume"), step, work);
    form.present(page, &name.row);
}

pub fn move_to(page: &VcStoragePage, pool: &PoolState, volume: &VolumeState) {
    let others = page.pools().into_iter();
    let others: Vec<PoolState> = others
        .filter(|other| other.active && other.uuid != pool.uuid && can_make_volumes(other))
        .collect();
    if others.is_empty() {
        refuse(
            page,
            &gettext("There Is No Other Pool"),
            &gettext("Add or start another storage pool with a folder first."),
        );
        return;
    }
    let form = FormDialog::new(&gettext("Move Volume"), &gettext("_Move"));
    let names: Vec<_> = others.iter().map(|other| other.name.as_str()).collect();
    let target = adw::ComboRow::builder()
        .title(gettext("New storage pool"))
        .model(&gtk::StringList::new(&names))
        .build();
    let explain = {
        let others = others.clone();
        move |target: &adw::ComboRow| {
            let Some(other) = others.get(target.selected() as usize) else {
                return;
            };
            let path = other.definition.path().unwrap_or_default();
            let text = match other.definition.available() {
                Some(free) => gettext("{path} · {size} free")
                    .replace("{size}", &format::bytes(free))
                    .replace("{path}", path),
                None => path.to_owned(),
            };
            target.set_subtitle(&glib::markup_escape_text(&text));
        }
    };
    explain(&target);
    form.keep(&target, target.connect_selected_notify(explain));
    let file = read_only_row(&gettext("Volume"), volume.name());
    let now = read_only_row(&gettext("Storage pool now"), &pool.name);
    let group = form.add_group(
        "",
        &[file.upcast_ref(), now.upcast_ref(), target.upcast_ref()],
    );
    let vms = find_vms(page.connection(), &volume.vms);
    let mut text = match vms.len() {
        0 => gettext("No virtual machine uses it."),
        count => gettextrs::ngettext(
            "{vms} uses it, and gets the new path. It must be shut down.",
            "{vms} use it, and get the new path. They must be shut down.",
            u32::try_from(count).unwrap_or(u32::MAX),
        )
        .replace("{vms}", &super::names(&vms)),
    };
    if !volume.overlays.is_empty() {
        let more = gettext("The images that are based on it get the new path too.");
        text = format!("{text} {more}");
    }
    group.set_description(Some(&glib::markup_escape_text(&text)));

    let path = volume.definition.path().unwrap_or_default().to_owned();
    let step = move || Step::new("volume.move", N_("Move a volume")).target(&path);
    let work = {
        let (page, uuid) = (page.clone(), pool.uuid.clone());
        let (name, target) = (volume.name().to_owned(), target.clone());
        move || {
            let new = others.get(target.selected() as usize);
            let new = new.map(|other| other.uuid.clone()).unwrap_or_default();
            let (page, uuid, name) = (page.clone(), uuid.clone(), name.clone());
            // What is wrong is best shown here. The sidebar shows how the rest
            // goes on.
            let check = call(page.connection(), |it| it.check_move(&uuid, &name, &new));
            async move {
                check.await?;
                let job = libvirt_job(page.connection(), |it| it.move_volume(&uuid, &name, &new));
                page.add_job(job?);
                Ok(())
            }
        }
    };
    form.connect_accept(&gettext("Could Not Move the Volume"), step, work);
    form.present(page, &target);
}

pub fn resize(page: &VcStoragePage, pool: &PoolState, volume: &VolumeState) {
    let form = FormDialog::new(&gettext("Resize Volume"), &gettext("_Resize"));
    let old = volume.definition.capacity().unwrap_or(0);
    let now = read_only_row(&gettext("Size now"), &format::bytes(old));
    let grow = gib_row(&gettext("Grow by (GiB)"), 10.0);
    let new = read_only_row(&gettext("New size"), "");
    let show = {
        let new = new.clone();
        move |grow: &adw::SpinRow| {
            let more = grow.value() as u64 * GIB;
            new.set_subtitle(&format::bytes(old.saturating_add(more)));
        }
    };
    show(&grow);
    let handler = grow.connect_value_notify(show);
    form.keep(&grow, handler);
    let rows = [now.upcast_ref(), grow.upcast_ref(), new.upcast_ref()];
    let group = form.add_group("", &rows);
    group.set_description(Some(&gettext(
        "It cannot shrink again. Also grow the partition in the guest afterwards.",
    )));
    let path = volume.definition.path().unwrap_or_default().to_owned();
    let step = move || Step::new("volume.resize", N_("Resize a volume")).target(&path);
    let work = {
        let (page, uuid) = (page.clone(), pool.uuid.clone());
        let (name, grow) = (volume.name().to_owned(), grow.clone());
        move || {
            let capacity = old.saturating_add(grow.value() as u64 * GIB);
            tracing::info!(old, new = capacity, "new size");
            let work = call(page.connection(), |it| {
                it.resize_volume(&uuid, &name, capacity)
            });
            let page = page.clone();
            async move {
                work.await?;
                page.read_volumes();
                Ok(())
            }
        }
    };
    form.connect_accept(&gettext("Could Not Resize the Volume"), step, work);
    form.present(page, &grow);
}

pub fn clone(page: &VcStoragePage, pool: &PoolState, volume: &VolumeState) {
    let form = FormDialog::new(&gettext("Clone Volume"), &gettext("_Clone"));
    let taken = names(page);
    let name = CheckedRow::new(&gettext("Name of the copy"));
    name.row.set_text(&copy_name(volume.name(), &taken));
    let group = form.add_group("", &[name.row.upcast_ref()]);
    let text = gettext("Makes a full copy of “{name}” in the same storage pool.");
    let text = text.replace("{name}", volume.name());
    group.set_description(Some(&glib::markup_escape_text(&text)));
    form.check(&[&name], {
        let name = name.clone();
        move || name.show_problem(name_problem(&name.text(), &taken).as_deref())
    });
    let path = volume.definition.path().unwrap_or_default().to_owned();
    let step = move || Step::new("volume.clone", N_("Clone a volume")).target(&path);
    let work = {
        let (page, uuid) = (page.clone(), pool.uuid.clone());
        let (old, name) = (volume.name().to_owned(), name.clone());
        // The sidebar shows how it goes on.
        move || {
            let new = name.text();
            let connection = page.connection();
            let job = libvirt_job(connection, |it| it.clone_volume(&uuid, &old, &new));
            let result = job.map(|job| page.add_job(job));
            std::future::ready(result)
        }
    };
    form.connect_accept(&gettext("Could Not Clone the Volume"), step, work);
    form.present(page, &name.row);
}

fn libvirt_job(
    connection: &crate::library::VcConnection,
    start: impl FnOnce(
        &virtual_commando_libvirt::LibvirtConnection,
    ) -> virtual_commando_core::job::JobHandle,
) -> Result<virtual_commando_core::job::JobHandle, VcError> {
    let handle = RefCell::new(None);
    // `call` finds the connection.
    drop(call(connection, |libvirt| {
        handle.replace(Some(start(libvirt)));
        Box::pin(std::future::ready(Ok(())))
    }));
    handle.take().ok_or_else(VcError::connection_lost)
}

pub fn wipe(page: &VcStoragePage, pool: &PoolState, volume: &VolumeState) {
    let words = Words {
        heading: gettext("Wipe “{name}”?"),
        refused: gettext("“{name}” Can't Be Wiped"),
        failed: gettext("Could Not Wipe “{name}”"),
        body: gettext(
            "Everything in it gets overwritten with zeros and can't be brought back. The volume stays, but it is empty.",
        ),
        action: gettext("_Wipe"),
    };
    let step = Step::new("volume.wipe", N_("Wipe a volume"));
    destroy(
        page,
        pool,
        volume,
        step,
        words,
        |libvirt, pool, name, accepted| libvirt.wipe_volume(pool, name, accepted),
    );
}

pub fn delete(page: &VcStoragePage, pool: &PoolState, volume: &VolumeState) {
    let words = Words {
        heading: gettext("Delete “{name}”?"),
        refused: gettext("“{name}” Can't Be Deleted"),
        failed: gettext("Could Not Delete “{name}”"),
        body: gettext("The file gets deleted from the host and can't be brought back."),
        action: gettext("_Delete"),
    };
    let step = Step::new("volume.delete", N_("Delete a volume"));
    destroy(
        page,
        pool,
        volume,
        step,
        words,
        |libvirt, pool, name, accepted| libvirt.delete_volume(pool, name, accepted),
    );
}

/// `{name}` in them stands for the volume.
struct Words {
    heading: String,
    refused: String,
    failed: String,
    body: String,
    action: String,
}

type Destroy = fn(
    &virtual_commando_libvirt::LibvirtConnection,
    &str,
    &str,
    Option<KeepReason>,
) -> virtual_commando_core::job::JobHandle;

/// Finds out who needs the volume, asks the user, and starts the job.
fn destroy(
    page: &VcStoragePage,
    pool: &PoolState,
    volume: &VolumeState,
    step: Step,
    words: Words,
    start: Destroy,
) {
    let step = step.target(volume.definition.path().unwrap_or_default());
    let (pool, name) = (pool.uuid.clone(), volume.name().to_owned());
    let found = call(page.connection(), |it| it.reason_to_keep(&pool, &name));
    let page = page.clone();
    steps::spawn(async move {
        let fill = |text: &str| text.replace("{name}", &name);
        let doubt = match found.await {
            Ok(doubt) => doubt,
            Err(error) => {
                errors::show_with_heading(&page, &fill(&words.failed), &error);
                return;
            }
        };
        let mut body = words.body.clone();
        match &doubt {
            Some(keep @ (KeepReason::UsedBy(_) | KeepReason::BackingFileOf(_))) => {
                refuse(&page, &fill(&words.refused), &refusal(keep));
                return;
            }
            Some(doubt) => {
                let warning = gettext("Careful: {reason}.").replace("{reason}", &reason(doubt));
                body = format!("{warning}\n\n{body}");
            }
            None => {}
        }
        let heading = fill(&words.heading);
        let (weak, failed) = (page.downgrade(), fill(&words.failed));
        confirm(&page, step, &heading, &body, &words.action, move || {
            let Some(page) = weak.upgrade() else { return };
            let job = libvirt_job(page.connection(), |it| {
                start(it, &pool, &name, doubt.clone())
            });
            match job {
                Ok(job) => page.add_job(job),
                Err(error) => errors::show_with_heading(&page, &failed, &error),
            }
        });
    });
}

fn refusal(keep: &KeepReason) -> String {
    match keep {
        KeepReason::UsedBy(vm) => {
            gettext("“{vm}” uses it. Remove it from that virtual machine first.")
                .replace("{vm}", vm)
        }
        other => format!("{}.", reason(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_get_the_right_ending() {
        let qcow2 = DiskFormat::Qcow2;
        assert_eq!(file_name("web", &qcow2), "web.qcow2");
        assert_eq!(file_name("web.QCOW2", &qcow2), "web.QCOW2");
        assert_eq!(file_name("web.v1", &qcow2), "web.v1.qcow2");
        assert_eq!(file_name(".qcow2", &qcow2), ".qcow2.qcow2");
        assert_eq!(file_name("web", &DiskFormat::Raw), "web.img");
        assert_eq!(file_name("web.raw", &DiskFormat::Raw), "web.raw");
        assert_eq!(file_name("", &qcow2), "");
    }

    #[test]
    fn copies_get_a_free_name() {
        let taken = ["web.qcow2", "web-copy.qcow2"].map(str::to_owned);
        assert_eq!(copy_name("web.qcow2", &taken), "web-copy-2.qcow2");
        assert_eq!(copy_name("mail.qcow2", &taken), "mail-copy.qcow2");
        assert_eq!(copy_name("mail", &taken), "mail-copy");
    }
}
