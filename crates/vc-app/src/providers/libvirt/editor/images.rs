// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Picks a disk image or ISO that is already there (doc 03, section 3.7).

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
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

/// Calls `picked` once the user chose something. With `media`, it shows ISO
/// files first.
pub fn choose(
    editor: &VcHardwareEditor,
    media: bool,
    picked: impl Fn(&VcHardwareEditor, Image) + 'static,
) {
    let picked = std::rc::Rc::new(picked);
    let dialog = adw::Dialog::builder()
        .title(if media {
            gettext("Insert Media")
        } else {
            gettext("Choose an Image")
        })
        .content_width(560)
        .content_height(600)
        .build();
    let header = adw::HeaderBar::new();
    let page = adw::PreferencesPage::new();
    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&header);
    dialog.set_child(Some(&view));

    // Files of another computer are not in the file chooser.
    let is_local = editor
        .vm()
        .connection()
        .is_some_and(|connection| connection.uri().contains(":///"));
    if is_local {
        let browse = gtk::Button::builder()
            .label(gettext("_Browse…"))
            .use_underline(true)
            .build();
        browse.connect_clicked(glib::clone!(
            #[weak]
            editor,
            #[weak]
            dialog,
            #[strong]
            picked,
            move |_| {
                let picked = std::rc::Rc::clone(&picked);
                glib::spawn_future_local(async move {
                    if let Some(image) = browse_files(&editor, media).await {
                        dialog.close();
                        picked(&editor, image);
                    }
                });
            }
        ));
        header.pack_start(&browse);
    }

    let pools = editor.options().pools.clone();
    if pools.is_empty() {
        let group = adw::PreferencesGroup::builder()
            .description(gettext("This host has no storage pool that is running."))
            .build();
        page.add(&group);
    }
    for pool in pools {
        let group = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(&pool.name))
            .description(glib::markup_escape_text(&pool.path))
            .build();
        page.add(&group);
        let row = adw::ActionRow::builder().title(gettext("Loading…")).build();
        group.add(&row);
        glib::spawn_future_local(glib::clone!(
            #[weak]
            editor,
            #[weak]
            dialog,
            #[strong]
            picked,
            async move {
                let volumes = editor.volumes(&pool.name).await;
                group.remove(&row);
                match volumes {
                    Ok(volumes) => {
                        let rows = volume_rows(&editor, &pool, volumes, media);
                        if rows.is_empty() {
                            row.set_title(&gettext("Nothing here"));
                            row.set_sensitive(false);
                            group.add(&row);
                        }
                        for (row, volume) in rows {
                            row.connect_activated(glib::clone!(
                                #[weak]
                                editor,
                                #[weak]
                                dialog,
                                #[strong]
                                picked,
                                move |_| {
                                    dialog.close();
                                    picked(&editor, image(&volume));
                                }
                            ));
                            group.add(&row);
                        }
                    }
                    Err(error) => {
                        row.set_title(&gettext("Could not read this storage pool"));
                        row.set_use_markup(false);
                        row.set_subtitle(error.summary());
                        group.add(&row);
                    }
                }
            }
        ));
    }
    dialog.present(Some(editor));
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

fn volume_rows(
    editor: &VcHardwareEditor,
    pool: &PoolOption,
    mut volumes: Vec<VolumeDef>,
    media: bool,
) -> Vec<(adw::ActionRow, VolumeDef)> {
    volumes.retain(|volume| {
        volume.path().is_some()
            && !matches!(
                volume.kind(),
                Some(VolumeType::Directory | VolumeType::Network)
            )
            && (is_iso(volume) == media || (media && !pool.has_files()))
    });
    volumes.sort_by_cached_key(|volume| volume.name().unwrap_or_default().to_lowercase());
    volumes
        .into_iter()
        .map(|volume| {
            let path = volume.path().unwrap_or_default();
            let users = users(editor, path);
            let used = (!users.is_empty())
                .then(|| gettext("Used by {vms}").replace("{vms}", &users.join(", ")));
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(volume.name().unwrap_or(path))
                .subtitle(devices::join(vec![
                    volume.capacity().map(format::bytes),
                    volume.format().map(|format| format.to_string()),
                    used,
                ]))
                .activatable(true)
                .build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            (row, volume)
        })
        .collect()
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
