// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The page of a disk or drive.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::{ErrorKind, VcError};
use virtual_commando_libvirt::{DiskSize, DomainEdit, NewVolume};
use virtual_commando_xml::{
    CacheMode, DeviceRef, DiscardMode, Disk, DiskBus, DiskDevice, DiskFormat, DiskSource, Element,
    IoMode, VolumeDef, random_serial,
};

use super::super::devices;
use super::form::{self, Form, Key, get, or_default, set, set_to};
use super::help;
use super::images::Choice;
use super::{VcHardwareEditor, images};
use crate::logging::steps::{self, N_, Step};
use crate::{errors, format};

const GIB: u64 = 1 << 30;
const DEFAULT_SIZE: u64 = 20 * GIB;

pub fn disk(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    let removable = editor
        .read(|edit| {
            let disk = edit.definition.device(place).map(Disk);
            disk.is_some_and(|disk| disk.is_removable())
        })
        .unwrap_or(false);
    let has_image = editor
        .read(|edit| Disk(edit.definition.device(place)?).source())
        .flatten()
        .is_some();
    let new = editor.read(|edit| new_volume(edit, place)).flatten();

    form.group("", "");
    image(form, place, removable);
    if !removable && !has_image {
        // The rest depends on the image. Choosing one makes the form again.
        return;
    }
    match new {
        Some(volume) => new_image(form, editor, volume),
        None if !removable => size(form, place),
        None => {}
    }
    bus(form, editor, place, removable);
    form.advanced();
    advanced(form, editor, place, removable);
}

fn image(form: &Rc<Form>, place: &DeviceRef, removable: bool) {
    let title = if removable {
        gettext("Media")
    } else {
        gettext("Image")
    };
    let row = form.info(&title, Key::Device(place.clone(), &["@type", "source"]), {
        let place = place.clone();
        move |editor| {
            let is_new_vm = editor.is_new_vm();
            editor
                .read(|edit| {
                    let source = edit.definition.device(&place).map(Disk)?.source();
                    if let Some(new) = new_volume(edit, &place) {
                        let text = if is_new_vm {
                            gettext("Create makes {file}")
                        } else {
                            gettext("Apply creates {file}")
                        };
                        return Some(text.replace("{file}", &new.path));
                    }
                    Some(match source {
                        Some(DiskSource::File(path) | DiskSource::Block(path)) => path,
                        Some(source) => devices::source_name(&source),
                        None if removable => gettext("Empty"),
                        None => gettext("No image yet"),
                    })
                })
                .flatten()
                .unwrap_or_default()
        }
    });
    row.set_subtitle_lines(0);
    if removable {
        let eject = form.button(&row, &gettext("_Eject"), {
            let place = place.clone();
            move |editor| {
                editor.change(|edit| {
                    if let Some(disk) = edit.definition.device_mut(&place) {
                        Disk(disk).set_source(None);
                    }
                });
            }
        });
        let has_media = get(place, |disk| Disk(disk).source().is_some());
        form.show_if(&eject, has_media);
    }
    let place = place.clone();
    let label = if removable {
        gettext("_Insert…")
    } else {
        gettext("_Choose…")
    };
    form.button(&row, &label, move |editor| {
        let place = place.clone();
        let source = editor.read(|edit| Disk(edit.definition.device(&place)?).source());
        images::choose(
            editor,
            removable,
            source.flatten(),
            move |editor, choice| {
                let image = match choice {
                    Choice::Existing(image) => image,
                    Choice::New => {
                        let step = Step::new("vm.create-disk", N_("Create a new disk"));
                        let (editor, place) = (editor.clone(), place.clone());
                        step.vm(editor.vm()).run(|| {
                            steps::spawn(async move { create_image(&editor, &place).await });
                        });
                        return;
                    }
                };
                editor.change(|edit| {
                    if let Some(disk) = edit.definition.device_mut(&place) {
                        let mut disk = Disk(disk);
                        disk.set_source(Some(&image.source));
                        disk.set_format(Some(image.format.clone()));
                    }
                });
                editor.rebuild();
                if !removable {
                    let (editor, place) = (editor.clone(), place.clone());
                    steps::spawn(async move {
                        use_discard(&editor, &place, &image.source).await;
                    });
                }
            },
        );
    });
}

/// Turns discard on for an image on an SSD, unless something is set already.
async fn use_discard(editor: &VcHardwareEditor, place: &DeviceRef, source: &DiskSource) {
    if !editor.is_on_ssd(source).await {
        return;
    }
    editor.change(|edit| {
        if let Some(disk) = edit.definition.device_mut(place) {
            let mut disk = Disk(disk);
            if disk.source().as_ref() == Some(source) && disk.discard().is_none() {
                disk.set_discard(Some(DiscardMode::Unmap));
            }
        }
    });
}

// Images that do not exist yet

fn new_volume(edit: &DomainEdit, place: &DeviceRef) -> Option<NewVolume> {
    let disk = edit.definition.device(place).map(Disk)?;
    let Some(DiskSource::File(path)) = disk.source() else {
        return None;
    };
    edit.new_volumes()
        .find(|volume| volume.path == path)
        .cloned()
}

fn path_of(source: DiskSource) -> Option<String> {
    match source {
        DiskSource::File(path) | DiskSource::Block(path) => Some(path),
        _ => None,
    }
}

/// Such as `web-2.qcow2`, for the first number that is free.
pub fn free_name(vm: &str, format: &DiskFormat, is_taken: impl Fn(&str) -> bool) -> String {
    let vm = vm.replace('/', "-");
    let plain = format!("{vm}.{format}");
    if !is_taken(&plain) {
        return plain;
    }
    (2..)
        .map(|number| format!("{vm}-{number}.{format}"))
        .find(|name| !is_taken(name))
        .expect("there are enough numbers")
}

/// Gives a disk a new image, which Apply creates.
pub async fn create_image(editor: &VcHardwareEditor, place: &DeviceRef) {
    let source = |edit: &DomainEdit| Some(Disk(edit.definition.device(place)?).source());
    let Some(old) = editor.read(source).flatten() else {
        return;
    };
    // It has one already, maybe with settings from the user.
    if editor.read(|edit| new_volume(edit, place).is_some()) == Some(true) {
        return;
    }
    let volume = match new_disk(editor).await {
        Ok(Some(volume)) => volume,
        Ok(None) => {
            let error = VcError::new(
                ErrorKind::NotFound,
                gettext("There is no running storage pool for the new disk."),
            );
            errors::show(editor, &error);
            return;
        }
        Err(error) => {
            errors::show(editor, &error);
            return;
        }
    };
    // The user can do something else while this reads the storage pool.
    if editor.read(source).flatten().as_ref() != Some(&old) {
        return;
    }
    tracing::info!(pool = volume.pool, "the disk gets a new image");
    let source = DiskSource::File(volume.path.clone());
    editor.change(|edit| {
        if let Some(disk) = edit.definition.device_mut(place) {
            let mut disk = Disk(disk);
            disk.set_source(Some(&source));
            disk.set_format(volume.definition.format());
        }
        edit.create_volume(volume);
    });
    editor.rebuild();
    use_discard(editor, place, &source).await;
}

/// A new image for a disk. `None` when there is no place for it.
async fn new_disk(editor: &VcHardwareEditor) -> Result<Option<NewVolume>, VcError> {
    let pool = editor
        .options()
        .pools
        .iter()
        .find(|pool| pool.has_files())
        .cloned();
    let Some(pool) = pool else { return Ok(None) };
    let volumes = editor.volumes(&pool.name).await?;
    let format = DiskFormat::Qcow2;
    let vm = editor.vm().with(|vm| vm.name.clone());
    let used: Vec<String> = editor
        .read(|edit| {
            // Also those that the pool does not list, for example because
            // they are missing.
            let sources = edit.definition.disks().filter_map(|disk| disk.source());
            sources.filter_map(path_of).collect()
        })
        .unwrap_or_default();
    let name = free_name(&vm, &format, |name| {
        volumes.iter().any(|volume| volume.name() == Some(name))
            || used.contains(&format!("{}/{name}", pool.path))
    });
    Ok(Some(NewVolume {
        path: format!("{}/{name}", pool.path),
        definition: VolumeDef::new(&name, DEFAULT_SIZE, &format),
        pool: pool.name,
    }))
}

fn new_image(form: &Rc<Form>, editor: &VcHardwareEditor, volume: NewVolume) {
    // Its path changes with the name and the pool.
    let path = Rc::new(std::cell::RefCell::new(volume.path.clone()));
    let current = {
        let path = Rc::clone(&path);
        move |edit: &DomainEdit| {
            let path = path.borrow();
            edit.new_volumes()
                .find(|volume| volume.path == *path)
                .cloned()
        }
    };
    let replace = {
        let path = Rc::clone(&path);
        let current = current.clone();
        move |edit: &mut DomainEdit, change: &dyn Fn(&mut NewVolume)| {
            let Some(mut new) = current(edit) else { return };
            change(&mut new);
            let old = path.replace(new.path.clone());
            edit.replace_volume(&old, new);
        }
    };
    let pools: Vec<_> = editor
        .options()
        .pools
        .iter()
        .filter(|pool| pool.has_files())
        .cloned()
        .collect();

    form.text(
        &gettext("New image"),
        Key::None,
        {
            let current = current.clone();
            let pools = pools.clone();
            let editor = editor.downgrade();
            move |edit, name| {
                if name.is_empty() || name.contains('/') || name.starts_with('.') {
                    return Some(gettext("This is not a file name"));
                }
                let volume = current(edit)?;
                let pool = pools.iter().find(|pool| pool.name == volume.pool)?;
                let path = format!("{}/{name}", pool.path);
                let mut sources = edit.definition.disks().filter_map(|disk| disk.source());
                let is_planned = path != volume.path
                    && sources.any(|source| path_of(source).as_ref() == Some(&path));
                let exists = editor.upgrade().is_some_and(|editor| {
                    let volumes = editor.known_volumes(&pool.name);
                    volumes.iter().any(|volume| volume.name() == Some(name))
                });
                (is_planned || exists).then(|| gettext("There is already a file with this name"))
            }
        },
        {
            let current = current.clone();
            move |edit| {
                let volume = current(edit);
                volume
                    .and_then(|volume| volume.definition.name().map(str::to_owned))
                    .unwrap_or_default()
            }
        },
        {
            let replace = replace.clone();
            let pools = pools.clone();
            move |edit, name| {
                replace(edit, &|volume| {
                    if let Some(pool) = pools.iter().find(|pool| pool.name == volume.pool) {
                        volume.path = format!("{}/{name}", pool.path);
                        volume.definition.set_name(Some(name));
                    }
                });
            }
        },
    );
    if pools.len() > 1 {
        let labels = pools.clone();
        form.choice(
            &gettext("Storage pool"),
            help::none,
            Key::None,
            pools.iter().map(|pool| pool.name.clone()).collect(),
            move |name| {
                let pool = labels.iter().find(|pool| pool.name == *name);
                let free = pool.and_then(|pool| pool.available);
                let free =
                    free.map(|free| gettext("{size} free").replace("{size}", &format::bytes(free)));
                devices::join(vec![Some(name.clone()), free])
            },
            {
                let current = current.clone();
                move |edit| current(edit).map(|volume| volume.pool).unwrap_or_default()
            },
            {
                let replace = replace.clone();
                move |edit, name| {
                    replace(edit, &|volume| {
                        if let Some(pool) = pools.iter().find(|pool| pool.name == *name) {
                            volume.pool.clone_from(name);
                            let file = volume.definition.name().unwrap_or_default();
                            volume.path = format!("{}/{file}", pool.path);
                        }
                    });
                }
            },
        );
    }
    form.number(
        &gettext("Size (GiB)"),
        &gettext("It takes up space on the host only as it fills up"),
        Key::None,
        (1, 64 << 10, 1),
        {
            let current = current.clone();
            move |edit| {
                let size = current(edit).and_then(|volume| volume.definition.capacity());
                size.unwrap_or(DEFAULT_SIZE) / GIB
            }
        },
        {
            let replace = replace.clone();
            move |edit, size| {
                replace(edit, &|volume| volume.definition.set_capacity(size * GIB));
            }
        },
    );
    form.choice(
        &gettext("Format"),
        help::new_format,
        Key::None,
        vec![DiskFormat::Qcow2, DiskFormat::Raw],
        DiskFormat::to_string,
        move |edit| {
            let format = current(edit).and_then(|volume| volume.definition.format());
            format.unwrap_or(DiskFormat::Qcow2)
        },
        move |edit, format| {
            replace(edit, &|volume| {
                let old = volume.definition.format().map(|old| format!(".{old}"));
                let name = volume.definition.name().unwrap_or_default().to_owned();
                volume.definition.set_format(Some(format.clone()));
                // Unless the user picked another ending.
                if let Some(start) = old.and_then(|old| name.strip_suffix(&old).map(str::to_owned))
                {
                    let folder = volume.path[..volume.path.len() - name.len()].to_owned();
                    let name = format!("{start}.{format}");
                    volume.path = folder + &name;
                    volume.definition.set_name(Some(&name));
                }
            });
        },
    );
}

// Images that exist

fn current_size(editor: &VcHardwareEditor, place: &DeviceRef) -> Option<DiskSize> {
    // Its name in the saved settings, because the sizes come from there.
    let (target, source) = editor.read(|edit| {
        let place = super::follow(place, &edit.definition, edit.original())?;
        let old = Disk(edit.original().device(&place)?);
        Some((old.target()?.to_owned(), old.source()?))
    })??;
    let now = editor.read(|edit| Disk(edit.definition.device(place)?).source());
    (now?? == source)
        .then(|| editor.disk_size(&target, &source))
        .flatten()
}

fn size(form: &Rc<Form>, place: &DeviceRef) {
    let row = form.info(&gettext("Size"), Key::None, {
        let place = place.clone();
        move |editor| {
            current_size(editor, &place).map_or_else(
                || gettext("Unknown"),
                |size| {
                    gettext("{size} · {used} used on the host")
                        .replace("{size}", &format::bytes(size.capacity))
                        .replace("{used}", &format::bytes(size.allocation))
                },
            )
        }
    });
    let grow = adw::SpinRow::builder()
        .title(gettext("Grow by (GiB)"))
        .use_markup(false)
        .adjustment(&gtk::Adjustment::new(0.0, 0.0, 65536.0, 1.0, 10.0, 0.0))
        .numeric(true)
        .build();
    let dot = form::dot();
    grow.add_prefix(&dot);
    form.add(&grow);
    let syncing = Rc::new(std::cell::Cell::new(false));
    form.on_update({
        let (place, grow, syncing) = (place.clone(), grow.downgrade(), Rc::clone(&syncing));
        let row = row.downgrade();
        move |editor| {
            let (Some(grow), Some(row)) = (grow.upgrade(), row.upgrade()) else {
                return;
            };
            let size = current_size(editor, &place);
            row.set_visible(size.is_some());
            grow.set_visible(size.is_some());
            let new = target(editor, &place)
                .and_then(|target| editor.read(|edit| edit.new_disk_size(&target)).flatten());
            let more = match (&size, new) {
                (Some(size), Some(new)) => new.saturating_sub(size.capacity) / GIB,
                _ => 0,
            };
            form::set_dot(&dot, editor.mark(&Key::DiskSize(place.clone())));
            grow.set_subtitle(&if more > 0 {
                gettext("It cannot shrink again. Also grow the partition in the guest afterwards.")
            } else {
                gettext("Also works while the virtual machine runs")
            });
            syncing.set(true);
            grow.set_value(more as f64);
            syncing.set(false);
        }
    });
    let (place, editor) = (place.clone(), form.editor());
    grow.connect_value_notify(move |grow| {
        let Some(editor) = editor.upgrade().filter(|_| !syncing.get()) else {
            return;
        };
        let (Some(size), Some(target)) = (current_size(&editor, &place), target(&editor, &place))
        else {
            return;
        };
        let more = grow.value() as u64 * GIB;
        editor.change(|edit| {
            if more == 0 {
                edit.keep_disk_size(&target);
            } else {
                edit.grow_disk(&target, size.capacity + more);
            }
        });
    });
}

fn target(editor: &VcHardwareEditor, place: &DeviceRef) -> Option<String> {
    editor
        .read(|edit| {
            let disk = edit.definition.device(place)?;
            Disk(disk).target().map(str::to_owned)
        })
        .flatten()
}

fn bus(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef, removable: bool) {
    let options = editor.options();
    let host = options.capabilities.as_ref().map(|host| host.disk_buses());
    let known = [
        DiskBus::Virtio,
        DiskBus::Scsi,
        DiskBus::Sata,
        DiskBus::Ide,
        DiskBus::Usb,
        DiskBus::Nvme,
    ];
    let buses = known
        .into_iter()
        .filter(|bus| form::offers(host.as_ref(), bus))
        .filter(|bus| !removable || !matches!(bus, DiskBus::Virtio | DiskBus::Nvme))
        .map(Some)
        .collect();
    let target = place.clone();
    form.choice(
        &gettext("Bus"),
        help::bus,
        Key::Device(place.clone(), &["target@bus"]),
        buses,
        |bus| {
            bus.as_ref()
                .map_or_else(|| gettext("Default"), devices::bus_name)
        },
        get(place, |disk| Disk(disk).bus()),
        move |edit, bus| {
            if let Some(bus) = bus {
                // The new size belongs to the old name.
                let name = |edit: &DomainEdit| {
                    let disk = edit.definition.device(&target)?;
                    Disk(disk).target().map(str::to_owned)
                };
                let old = name(edit);
                let size = old.as_deref().and_then(|old| edit.new_disk_size(old));
                // Changing the bus and going back must not lose anything.
                let saved = saved_disk(edit, &target);
                if let (Some(saved), Some(disk)) = (saved, edit.definition.device_mut(&target)) {
                    Disk(disk).restore_options(&saved, bus);
                }
                edit.definition.set_disk_bus(&target, bus.clone());
                if let (Some(old), Some(new), Some(size)) = (old, name(edit), size) {
                    edit.keep_disk_size(&old);
                    edit.grow_disk(&new, size);
                }
            }
        },
    );
}

/// The disk in the saved settings, if it still has the same image.
fn saved_disk(edit: &DomainEdit, place: &DeviceRef) -> Option<Element> {
    let saved = super::follow(place, &edit.definition, edit.original())?;
    let saved = edit.original().device(&saved)?;
    let is_same = Disk(saved).source() == Disk(edit.definition.device(place)?).source();
    is_same.then(|| saved.clone())
}

fn format_warning(
    edit: &DomainEdit,
    place: &DeviceRef,
    new: &DiskFormat,
) -> Option<adw::AlertDialog> {
    let saved = super::follow(place, &edit.definition, edit.original())
        .and_then(|place| Disk(edit.original().device(&place)?).format());
    // Back to what it was.
    if saved.as_ref() == Some(new) {
        return None;
    }
    let format = |text: String| text.replace("{format}", new.as_str());
    let heading = format(gettext("Read the Image as {format}?"));
    let body = format(gettext(
        "This does not convert the image. It only tells QEMU how to read it. If the image is something other than {format}, the virtual machine cannot start from it, and writing to it can destroy its data.",
    ));
    Some(form::warning(&heading, &body, &gettext("Change _Format")))
}

/// "Default" and then everything that this version knows.
fn options<T: Clone>(known: &[T]) -> Vec<Option<T>> {
    [None]
        .into_iter()
        .chain(known.iter().cloned().map(Some))
        .collect()
}

fn works_with_native(cache: Option<&CacheMode>) -> bool {
    matches!(cache, Some(CacheMode::None | CacheMode::DirectSync))
}

fn advanced(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef, removable: bool) {
    let key = |paths| Key::Device(place.clone(), paths);
    form.info(&gettext("Name in the definition"), Key::None, {
        let place = place.clone();
        move |editor| target(editor, &place).unwrap_or_default()
    });
    let format = form.choice_with_warning(
        &gettext("Image format"),
        help::format,
        key(&["driver@type"]),
        vec![
            Some(DiskFormat::Qcow2),
            Some(DiskFormat::Raw),
            Some(DiskFormat::Vmdk),
            Some(DiskFormat::Vdi),
            Some(DiskFormat::Vpc),
        ],
        or_default,
        get(place, |disk| Disk(disk).format()),
        set_to(place, |disk, format: &Option<DiskFormat>| {
            Disk(disk).set_format(format.clone());
        }),
        {
            let place = place.clone();
            move |edit, format| format_warning(edit, &place, format.as_ref()?)
        },
    );
    // A new image gets the format that is chosen for it.
    let is_new = {
        let place = place.clone();
        move |edit: &DomainEdit| new_volume(edit, &place).is_some()
    };
    form.show_if(&format, move |edit| !is_new(edit));
    if !removable {
        let caches = options(&CacheMode::KNOWN[1..]);
        let modes = options(IoMode::KNOWN);
        let cache = form.choice(
            &gettext("Cache"),
            help::cache,
            key(&["driver@cache"]),
            caches.clone(),
            or_default,
            get(place, |disk| Disk(disk).cache()),
            set_to(place, |disk, cache: &Option<CacheMode>| {
                Disk(disk).set_cache(cache.clone());
            }),
        );
        let mode = form.choice(
            &gettext("I/O mode"),
            help::io_mode,
            key(&["driver@io"]),
            modes.clone(),
            or_default,
            get(place, |disk| Disk(disk).io_mode()),
            set_to(place, |disk, mode: &Option<IoMode>| {
                Disk(disk).set_io_mode(mode.clone());
            }),
        );
        // libvirt refuses the other caches together with native I/O.
        let native = modes.iter().position(|mode| *mode == Some(IoMode::Native));
        let native = native.unwrap_or_default() as u32;
        let current = get(place, |disk| Disk(disk).cache());
        form::grey_out_when(form, &mode, move |edit| {
            if works_with_native(current(edit).as_ref()) {
                return HashMap::new();
            }
            [(native, gettext("needs the cache “none” or “directsync”"))].into()
        });
        let current = get(place, |disk| Disk(disk).io_mode());
        form::grey_out_when(form, &cache, move |edit| {
            if current(edit) != Some(IoMode::Native) {
                return HashMap::new();
            }
            let others = caches.iter().enumerate();
            others
                .filter(|(_, cache)| !works_with_native(cache.as_ref()))
                .map(|(place, _)| (place as u32, gettext("not with native I/O")))
                .collect()
        });
        let is_on_ssd = Rc::new(Cell::new(false));
        form.choice(
            &gettext("Discard"),
            {
                let is_on_ssd = Rc::clone(&is_on_ssd);
                move |mode| help::discard(mode, is_on_ssd.get())
            },
            key(&["driver@discard"]),
            options(DiscardMode::KNOWN),
            or_default,
            get(place, |disk| Disk(disk).discard()),
            set_to(place, |disk, mode: &Option<DiscardMode>| {
                Disk(disk).set_discard(mode.clone());
            }),
        );
        let source = editor.read(|edit| Disk(edit.definition.device(place)?).source());
        if let Some(source) = source.flatten() {
            steps::spawn(glib::clone!(
                #[weak]
                editor,
                #[weak]
                form,
                async move {
                    if editor.is_on_ssd(&source).await {
                        is_on_ssd.set(true);
                        form.sync(&editor);
                    }
                }
            ));
        }
        let serial = form.text(
            &gettext("Serial number"),
            key(&["serial"]),
            |_, text| {
                let is_fine = text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " _.+-".contains(c));
                (!is_fine).then(|| gettext("Only letters, digits, spaces and _ . + - work here"))
            },
            get(place, |disk| {
                Disk(disk).serial().unwrap_or_default().to_owned()
            }),
            set_to(place, |disk, text: &str| {
                Disk(disk).set_serial(form::non_empty(text));
            }),
        );
        let weak = serial.downgrade();
        let generate = form.button(&serial, &gettext("_Generate"), move |_| {
            if let Some(serial) = weak.upgrade() {
                serial.set_text(&random_serial());
            }
        });
        generate.add_css_class("flat");
        let has_none = {
            let place = place.clone();
            move |edit: &DomainEdit| Some(Disk(edit.definition.device(&place)?).serial().is_none())
        };
        form.on_update(glib::clone!(
            #[weak]
            serial,
            move |editor| {
                let has_none = editor.read(&has_none).flatten().unwrap_or(false);
                // Most disks have none, which is fine.
                serial.set_title(&if has_none {
                    gettext("Serial number (not set)")
                } else {
                    gettext("Serial number")
                });
            }
        ));
        // There, the controller has it.
        form.show_if(
            &serial,
            get(place, |disk| Disk(disk).bus() != Some(DiskBus::Nvme)),
        );
        form.switch(
            &gettext("Read-only"),
            "",
            key(&["readonly"]),
            get(place, |disk| Disk(disk).read_only()),
            set(place, |disk, on| Disk(disk).set_read_only(on)),
        );
        let help = gettext(
            "Lets several virtual machines use it at once. The guests need a file system for that.",
        );
        let shareable = form.switch(
            &gettext("Shareable"),
            &help,
            key(&["shareable"]),
            get(place, |disk| Disk(disk).shareable()),
            set(place, |disk, on| Disk(disk).set_shareable(on)),
        );
        let can_share = get(place, |disk| {
            let disk = Disk(disk);
            disk.read_only() || matches!(disk.format(), None | Some(DiskFormat::Raw))
        });
        let weak = shareable.downgrade();
        form.on_update(move |editor| {
            let (Some(row), Some(can_share)) = (weak.upgrade(), editor.read(&can_share)) else {
                return;
            };
            row.set_subtitle(&if can_share {
                help.clone()
            } else {
                gettext("Only works with the image format “raw”, or when the disk is read-only")
            });
            // Turning it off always works.
            row.set_sensitive(can_share || row.is_active());
        });
    }
}

/// A new disk or drive, without its source.
pub fn new_device(editor: &VcHardwareEditor, device: DiskDevice) -> Disk<Element> {
    let options = editor.options();
    let host = options.capabilities.as_ref().map(|host| host.disk_buses());
    // What the VM already uses works in the guest.
    let used = editor.read(|edit| {
        let mut disks = edit.definition.disks();
        let same = disks.find(|disk| disk.device_type().unwrap_or(DiskDevice::Disk) == device);
        same.and_then(|disk| disk.bus())
    });
    let is_disk = device == DiskDevice::Disk;
    let preferred = if is_disk {
        [DiskBus::Virtio, DiskBus::Sata, DiskBus::Scsi, DiskBus::Ide]
    } else {
        [DiskBus::Sata, DiskBus::Scsi, DiskBus::Ide, DiskBus::Usb]
    };
    let bus = used.flatten().unwrap_or_else(|| {
        let has = |bus: &DiskBus| form::offers(host.as_ref(), bus);
        preferred
            .iter()
            .find(|bus| has(bus))
            .unwrap_or(&preferred[0])
            .clone()
    });
    let format = if is_disk {
        DiskFormat::Qcow2
    } else {
        DiskFormat::Raw
    };
    Disk::new(device, bus, format)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_images_get_a_free_name() {
        let taken = ["web.qcow2", "web-2.qcow2"];
        let name = |vm| free_name(vm, &DiskFormat::Qcow2, |name| taken.contains(&name));
        assert_eq!(name("web"), "web-3.qcow2");
        assert_eq!(name("a/b"), "a-b.qcow2");
    }
}
