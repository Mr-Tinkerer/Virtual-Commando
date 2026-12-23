// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The page of a graphics card.

use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_libvirt::DomainEdit;
use virtual_commando_xml::{DeviceRef, VIDEO_MEMORY, Video, VideoModel};

use super::super::devices;
use super::form::{self, Form, Key, get, set, set_to};
use super::{Page, VcHardwareEditor, help};

const MIB: u64 = 1024;

/// Width and height.
const RESOLUTIONS: [(u32, u32); 9] = [
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1600, 900),
    (1920, 1080),
    (1920, 1200),
    (2560, 1440),
    (3440, 1440),
    (3840, 2160),
];

/// The models that also work when another card is the main one.
fn can_be_second(model: Option<&VideoModel>) -> bool {
    matches!(model, Some(VideoModel::Virtio | VideoModel::Qxl))
}

pub fn card(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    form.group("", "");
    let key = |paths| Key::Device(place.clone(), paths);
    let model = || get(place, |video| Video(video).model());
    let is = |wanted: &'static [VideoModel]| {
        let model = model();
        move |edit: &DomainEdit| model(edit).is_some_and(|model| wanted.contains(&model))
    };
    let index = place.index;
    let (count, is_main) = editor
        .read(|edit| {
            let domain = &edit.definition;
            (domain.videos().count(), domain.main_video() == index)
        })
        .unwrap_or((1, true));

    let row = form.choice(
        &gettext("Model"),
        help::video,
        key(&["model@type"]),
        VideoModel::KNOWN.iter().cloned().map(Some).collect(),
        |model| {
            model
                .as_ref()
                .map_or_else(|| gettext("Default"), devices::video_name)
        },
        model(),
        {
            let place = place.clone();
            move |edit, model: &Option<VideoModel>| {
                if let (Some(model), Some(video)) = (model, edit.definition.device_mut(&place)) {
                    Video(video).set_model(model);
                }
            }
        },
    );
    let options = editor.options();
    let host = options.capabilities.as_ref();
    let host = host.map(|host| host.video_models());
    let reasons = VideoModel::KNOWN.iter().zip(0..).filter_map(|(model, at)| {
        let reason = if !form::offers(host.as_ref(), model) {
            gettext("not on this host")
        } else if count > 1 && *model == VideoModel::None {
            gettext("only without other cards")
        } else if !is_main && !can_be_second(Some(model)) {
            gettext("only as the main card")
        } else {
            return None;
        };
        Some((at, reason))
    });
    form::grey_out(&row, reasons.collect());

    if count > 1 {
        main_switch(form, place);
    }

    let heads = form.number(
        &gettext("Screens"),
        &gettext("How many the guest can use at most"),
        key(&["model@heads"]),
        (1, 16, 1),
        get(place, |video| Video(video).heads().unwrap_or(1).into()),
        set(place, |video, heads: u64| {
            Video(video).set_heads(Some(heads as u32));
        }),
    );
    form.show_if(&heads, is(&[VideoModel::Virtio, VideoModel::Qxl]));

    let sizes = RESOLUTIONS.map(Some).into_iter();
    let resolution = form.choice(
        &gettext("Resolution at the start"),
        |_| gettext("The guest can change it later"),
        key(&["model/resolution"]),
        std::iter::once(None).chain(sizes).collect(),
        |size| {
            size.map_or_else(
                || gettext("Default"),
                |(width, height)| format!("{width} × {height}"),
            )
        },
        get(place, |video| Video(video).resolution()),
        set_to(place, |video, size: &Option<(u32, u32)>| {
            Video(video).set_resolution(*size);
        }),
    );
    let with_resolution = &[
        VideoModel::Virtio,
        VideoModel::Qxl,
        VideoModel::Vga,
        VideoModel::Bochs,
    ];
    form.show_if(&resolution, is(with_resolution));

    let memory = memory(
        form,
        place,
        &gettext("Video memory"),
        &gettext("Large resolutions need more"),
        &["model@vram"],
        |video| {
            let default = match Video(video).model() {
                Some(VideoModel::Qxl) => 4 * VIDEO_MEMORY,
                _ => VIDEO_MEMORY,
            };
            Video(video).vram().unwrap_or(default)
        },
        |video, size| Video(video).set_vram(Some(size)),
    );
    // Cirrus always has the same.
    let with_memory = &[
        VideoModel::Qxl,
        VideoModel::Vga,
        VideoModel::Vmvga,
        VideoModel::Bochs,
    ];
    form.show_if(&memory, is(with_memory));

    acceleration(form, place);
    let advanced = form.advanced();
    form.show_if(&advanced, is(&[VideoModel::Virtio, VideoModel::Qxl]));
    qxl(form, place);
    let blob = form.switch(
        &gettext("Share the picture with the host"),
        &gettext("Faster, because nothing is copied (blob). The host needs /dev/udmabuf for it."),
        key(&["model@blob"]),
        get(place, |video| Video(video).blob() == Some(true)),
        {
            let place = place.clone();
            move |edit, on: bool| {
                if let Some(video) = edit.definition.device_mut(&place) {
                    Video(video).set_blob(on.then_some(true));
                }
                if on {
                    edit.definition.use_memfd();
                }
            }
        },
    );
    form.show_if(&blob, is(&[VideoModel::Virtio]));
}

/// The other memory sizes of QXL.
fn qxl(form: &Rc<Form>, place: &DeviceRef) {
    let ram = memory(
        form,
        place,
        &gettext("Memory for drawing"),
        &gettext("For the commands of the guest's driver (ram)"),
        &["model@ram"],
        |video| Video(video).ram().unwrap_or(4 * VIDEO_MEMORY),
        |video, size| Video(video).set_ram(Some(size)),
    );
    let vga = memory(
        form,
        place,
        &gettext("Memory without a driver"),
        &gettext("For the picture until the guest loads its driver (vgamem)"),
        &["model@vgamem"],
        |video| Video(video).vga_memory().unwrap_or(VIDEO_MEMORY),
        |video, size| Video(video).set_vga_memory(Some(size)),
    );
    for row in [ram, vga] {
        form.show_if(
            &row,
            get(place, |video| Video(video).model() == Some(VideoModel::Qxl)),
        );
    }
}

/// A list, because libvirt changes every size to a power of two. In KiB.
fn memory(
    form: &Rc<Form>,
    place: &DeviceRef,
    title: &str,
    help: &str,
    paths: &'static [&'static str],
    read: fn(&virtual_commando_xml::Element) -> u64,
    write: fn(&mut virtual_commando_xml::Element, u64),
) -> adw::ComboRow {
    let help = help.to_owned();
    let sizes = [4, 8, 16, 32, 64, 128, 256, 512];
    form.choice(
        title,
        move |_| help.clone(),
        Key::Device(place.clone(), paths),
        sizes.map(|size| size * MIB).to_vec(),
        |size| crate::format::bytes(size * 1024),
        get(place, read),
        set_to(place, move |video, size: &u64| write(video, *size)),
    )
}

fn main_switch(form: &Rc<Form>, place: &DeviceRef) {
    let index = place.index;
    let row = form.switch(
        &gettext("Main graphics card"),
        "",
        Key::Device(place.clone(), &["model@primary"]),
        move |edit| edit.definition.main_video() == index,
        {
            let (place, editor) = (place.clone(), form.editor());
            move |edit, on: bool| {
                if !on {
                    return;
                }
                edit.definition.set_main_video(index);
                // It can have other models now. Not at once, because the
                // settings are in use.
                let (place, editor) = (place.clone(), editor.clone());
                glib::idle_add_local_once(move || {
                    if let Some(editor) = editor.upgrade() {
                        editor.show_page(Page::Device(place));
                    }
                });
            }
        },
    );
    let weak = row.downgrade();
    form.on_update(move |editor| {
        let Some(row) = weak.upgrade() else { return };
        let others_can_follow = editor.read(|edit| {
            let mut others = edit.definition.videos().enumerate();
            others.all(|(at, video)| at == index || can_be_second(video.model().as_ref()))
        });
        let can_be = row.is_active() || others_can_follow == Some(true);
        row.set_subtitle(&if can_be {
            gettext("The guest starts with the screen of this card. To change it, turn this on for another card.")
        } else {
            gettext("The other card only works as the main one. Change its model to VirtIO or QXL first.")
        });
        row.set_sensitive(can_be && !row.is_active());
    });
}

fn acceleration(form: &Rc<Form>, place: &DeviceRef) {
    let row = form.switch(
        &gettext("3D acceleration"),
        &gettext("The guest draws with the host's graphics card. Needs OpenGL, which is on the Display page."),
        Key::Device(place.clone(), &["model/acceleration@accel3d"]),
        get(place, |video| Video(video).accel_3d() == Some(true)),
        set(place, |video, on: bool| {
            Video(video).set_accel_3d(on.then_some(true));
        }),
    );
    let weak = row.downgrade();
    let model = get(place, |video| Video(video).model());
    form.on_update(move |editor| {
        let Some(row) = weak.upgrade() else { return };
        let model = editor.read(&model).flatten();
        row.set_visible(model == Some(VideoModel::Virtio));
        let has_gl = editor.read(|edit| edit.definition.has_gl()) == Some(true);
        // Turning it off always works.
        row.set_sensitive(has_gl || row.is_active());
    });
}
