// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages of sound cards, and of what plays their sound on the host.

use std::rc::Rc;

use gettextrs::gettext;
use virtual_commando_libvirt::{DomainEdit, pulse_socket};
use virtual_commando_xml::{Audio, AudioKind, DeviceRef, Element, Sound, SoundCodec, SoundModel};

use super::super::devices;
use super::form::{self, Form, Key, get, non_empty, set, set_to};
use super::{VcHardwareEditor, help};

pub fn card(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    form.group("", "");
    let key = |paths| Key::Device(place.clone(), paths);
    let models: Vec<_> = SoundModel::KNOWN.iter().cloned().map(Some).collect();
    let usb = models
        .iter()
        .position(|model| *model == Some(SoundModel::Usb));
    let row = form.choice(
        &gettext("Model"),
        help::sound_model,
        key(&["@model"]),
        models,
        |model| model.as_ref().map_or_else(String::new, devices::sound_name),
        get(place, |sound| Sound(sound).model()),
        set_to(place, |sound, model: &Option<SoundModel>| {
            if let Some(model) = model {
                Sound(sound).set_model(model);
            }
        }),
    );
    let has_usb = editor.read(|edit| edit.definition.has_usb());
    if let Some(usb) = usb.filter(|_| has_usb == Some(false)) {
        let reason = gettext("needs a USB controller");
        form::grey_out(&row, [(usb as u32, reason)].into());
    }

    let codecs = SoundCodec::KNOWN.iter().cloned().map(Some);
    let codec = form.choice(
        &gettext("Connections"),
        help::sound_codec,
        key(&["codec"]),
        std::iter::once(None).chain(codecs).collect(),
        |codec| match codec {
            None => gettext("Default"),
            Some(SoundCodec::Duplex) => gettext("Line out and line in"),
            Some(SoundCodec::Micro) => gettext("Speaker and microphone"),
            Some(SoundCodec::Output) => gettext("Only line out"),
            Some(other) => other.to_string(),
        },
        get(place, |sound| Sound(sound).codec()),
        set_to(place, |sound, codec: &Option<SoundCodec>| {
            Sound(sound).set_codec(codec.clone());
        }),
    );
    form.show_if(&codec, get(place, |sound| Sound(sound).has_codec()));

    let is = |wanted: SoundModel| {
        get(place, move |sound| {
            Sound(sound).model().as_ref() == Some(&wanted)
        })
    };
    let surround = form.switch(
        &gettext("Surround sound"),
        &gettext("Up to 7.1 channels, if the sound output can play them"),
        key(&["@multichannel"]),
        get(place, |sound| Sound(sound).multichannel() == Some(true)),
        set(place, |sound, on: bool| {
            Sound(sound).set_multichannel(on.then_some(true));
        }),
    );
    form.show_if(&surround, is(SoundModel::Usb));
    let streams = form.number(
        &gettext("Streams"),
        &gettext("How many sounds it can play and record at the same time"),
        key(&["@streams"]),
        (1, 64, 1),
        get(place, |sound| Sound(sound).streams().unwrap_or(2).into()),
        set(place, |sound, streams: u64| {
            Sound(sound).set_streams(Some(streams as u32));
        }),
    );
    form.show_if(&streams, is(SoundModel::Virtio));

    let outputs: Vec<_> = editor
        .read(|edit| {
            let outputs = edit.definition.audios();
            let outputs = outputs.filter_map(|audio| Some((audio.id()?, audio.kind()?)));
            outputs.collect()
        })
        .unwrap_or_default();
    // Without a choice, there is nothing to explain.
    if outputs.len() > 1 {
        let ids = outputs.iter().map(|(id, _)| Some(*id));
        let first = outputs.first().map(|(id, _)| *id);
        form.choice(
            &gettext("Sound output"),
            |_| gettext("What plays the sound on the host"),
            key(&["audio"]),
            ids.collect(),
            move |id| {
                let kind = outputs.iter().find(|(other, _)| Some(*other) == *id);
                let kind = kind.map_or_else(String::new, |(_, kind)| devices::audio_name(kind));
                let id = id.map_or_else(String::new, |id| id.to_string());
                devices::join(vec![Some(id), Some(kind)])
            },
            get(place, move |sound| Sound(sound).audio_id().or(first)),
            set_to(place, |sound, id: &Option<u32>| {
                Sound(sound).set_audio_id(*id)
            }),
        );
    }
}

/// The settings that playing and recording both have.
struct Side {
    is_output: bool,
    device: &'static [&'static str],
    name: &'static [&'static str],
    stream: &'static [&'static str],
    latency: &'static [&'static str],
    server: &'static [&'static str],
    client: &'static [&'static str],
    ports: &'static [&'static str],
    mixing: &'static [&'static str],
    fixed: &'static [&'static str],
    voices: &'static [&'static str],
    buffer: &'static [&'static str],
    settings: &'static str,
    frequency: &'static [&'static str],
    channels: &'static [&'static str],
    format: &'static [&'static str],
}

macro_rules! side {
    ($tag:literal, $is_output:literal) => {
        Side {
            is_output: $is_output,
            device: &[concat!($tag, "@dev")],
            name: &[concat!($tag, "@name")],
            stream: &[concat!($tag, "@streamName")],
            latency: &[concat!($tag, "@latency")],
            server: &[concat!($tag, "@serverName")],
            client: &[concat!($tag, "@clientName")],
            ports: &[concat!($tag, "@connectPorts")],
            mixing: &[concat!($tag, "@mixingEngine")],
            fixed: &[concat!($tag, "@fixedSettings")],
            voices: &[concat!($tag, "@voices")],
            buffer: &[concat!($tag, "@bufferLength")],
            settings: $tag,
            frequency: &[concat!($tag, "/settings@frequency")],
            channels: &[concat!($tag, "/settings@channels")],
            format: &[concat!($tag, "/settings@format")],
        }
    };
}

const SIDES: [Side; 2] = [side!("output", true), side!("input", false)];

/// A text at `paths`. An empty one is not set.
fn text(
    form: &Rc<Form>,
    place: &DeviceRef,
    title: &str,
    paths: &'static [&'static str],
    check: impl Fn(&DomainEdit, &str) -> Option<String> + 'static,
) -> adw::EntryRow {
    let path = paths[0];
    form.text(
        title,
        Key::Device(place.clone(), paths),
        check,
        get(place, move |audio| {
            audio.get(path).unwrap_or_default().to_owned()
        }),
        set_to(place, move |audio, text: &str| {
            audio.set(path, non_empty(text));
        }),
    )
}

/// A number at `paths`. `default` is not set.
fn number(
    form: &Rc<Form>,
    place: &DeviceRef,
    title: &str,
    help: &str,
    paths: &'static [&'static str],
    range: (u64, u64, u64),
    default: u64,
) -> adw::SpinRow {
    let path = paths[0];
    form.number(
        title,
        help,
        Key::Device(place.clone(), paths),
        range,
        get(place, move |audio| {
            let value = audio.get(path).and_then(|value| value.parse().ok());
            value.unwrap_or(default)
        }),
        set(place, move |audio, value: u64| {
            let value = (value != default).then(|| value.to_string());
            audio.set(path, value.as_deref());
        }),
    )
}

/// `socket` is the PulseAudio of the user, if the VM can use it.
fn choose_kind(audio: &mut Element, kind: &AudioKind, socket: Option<&str>) {
    let mut audio = Audio(audio);
    if audio.kind().as_ref() == Some(kind) {
        return;
    }
    audio.set_kind(kind);
    if *kind == AudioKind::PulseAudio {
        audio.element_mut().set("@serverName", socket);
    }
}

pub fn output(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    form.group("", "");
    let key = |paths| Key::Device(place.clone(), paths);
    let kind = || get(place, |audio| Audio(audio).kind());
    let is = |wanted: &'static [AudioKind]| {
        let kind = kind();
        move |edit: &DomainEdit| kind(edit).is_some_and(|kind| wanted.contains(&kind))
    };
    let connection = editor.vm().connection();
    let socket = connection.and_then(|connection| pulse_socket(connection.uri()));
    let row = form.choice(
        &gettext("Plays through"),
        help::audio,
        key(&["@type"]),
        AudioKind::KNOWN.iter().cloned().map(Some).collect(),
        |kind| kind.as_ref().map_or_else(String::new, devices::audio_name),
        kind(),
        set_to(place, move |audio, kind: &Option<AudioKind>| {
            if let Some(kind) = kind {
                choose_kind(audio, kind, socket.as_deref());
            }
        }),
    );
    let displays = editor.read(|edit| {
        let types = edit.definition.graphics_types();
        [AudioKind::Spice, AudioKind::DBus].map(|kind| types.contains(&kind.as_str()))
    });
    let [has_spice, has_dbus] = displays.unwrap_or([true; 2]);
    let reasons = AudioKind::KNOWN
        .iter()
        .zip(0..)
        .filter_map(|(kind, position)| {
            let reason = match kind {
                AudioKind::Spice if !has_spice => gettext("needs a SPICE display"),
                AudioKind::DBus if !has_dbus => gettext("needs a libmks (Beta) display"),
                _ => return None,
            };
            Some((position, reason))
        });
    form::grey_out(&row, reasons.collect());

    let folder = text(
        form,
        place,
        &gettext("Folder of PipeWire's socket (empty for the default)"),
        &["@runtimeDir"],
        form::empty_or_path,
    );
    form.show_if(&folder, is(&[AudioKind::PipeWire]));
    let server = text(
        form,
        place,
        &gettext("Server, or the path of its socket"),
        &["@serverName"],
        form::anything,
    );
    form.show_if(&server, is(&[AudioKind::PulseAudio]));
    let file = text(
        form,
        place,
        &gettext("File"),
        &["@path"],
        form::absolute_path,
    );
    form.show_if(&file, is(&[AudioKind::File]));
    let driver = form.choice(
        &gettext("Driver"),
        |_| gettext("What SDL plays the sound with"),
        key(&["@driver"]),
        ["", "pulseaudio", "alsa", "arts", "esd"]
            .map(str::to_owned)
            .to_vec(),
        |driver| match driver.as_str() {
            "" => gettext("Default"),
            "pulseaudio" => "PulseAudio".into(),
            other => other.to_owned(),
        },
        get(place, |audio| {
            audio.get("@driver").unwrap_or_default().to_owned()
        }),
        set_to(place, |audio, driver: &String| {
            audio.set("@driver", non_empty(driver));
        }),
    );
    form.show_if(&driver, is(&[AudioKind::Sdl]));
    let advanced = form.advanced();
    number(
        form,
        place,
        &gettext("Timer (microseconds)"),
        &gettext("How often QEMU moves sound. 0 is the default."),
        &["@timerPeriod"],
        (0, 1_000_000, 1000),
        0,
    );
    let current = kind();
    form.show_if(&advanced, move |edit| {
        !matches!(current(edit), None | Some(AudioKind::None))
    });

    for side in &SIDES {
        side_group(form, place, side);
    }
}

fn side_group(form: &Rc<Form>, place: &DeviceRef, side: &'static Side) {
    let key = |paths| Key::Device(place.clone(), paths);
    let title = if side.is_output {
        gettext("Playing")
    } else {
        gettext("Recording")
    };
    let group = form.group(&title, "");
    let kind = get(place, |audio| Audio(audio).kind());
    form.show_if(&group, move |edit| match kind(edit) {
        // It only plays.
        Some(AudioKind::File) => side.is_output,
        kind => !matches!(kind, None | Some(AudioKind::None)),
    });
    let is = |wanted: &'static [AudioKind]| {
        let kind = get(place, |audio| Audio(audio).kind());
        move |edit: &DomainEdit| kind(edit).is_some_and(|kind| wanted.contains(&kind))
    };
    let servers = &[AudioKind::PipeWire, AudioKind::PulseAudio];

    let device = gettext("Device (empty for the default)");
    let row = text(form, place, &device, side.device, form::anything);
    form.show_if(&row, is(&[AudioKind::Alsa, AudioKind::Oss]));
    let row = text(form, place, &device, side.name, form::anything);
    form.show_if(&row, is(servers));
    let row = text(
        form,
        place,
        &gettext("Name in the volume control (empty for the default)"),
        side.stream,
        form::anything,
    );
    form.show_if(&row, is(servers));
    let jack = [
        (gettext("Server (empty for the default)"), side.server),
        (gettext("Client name (empty for the default)"), side.client),
        (
            gettext("Connect to these ports (empty for none)"),
            side.ports,
        ),
    ];
    for (title, paths) in jack {
        let row = text(form, place, &title, paths, form::anything);
        form.show_if(&row, is(&[AudioKind::Jack]));
    }

    form.advanced();
    let row = number(
        form,
        place,
        &gettext("Latency (microseconds)"),
        &gettext("Less is more direct, but can crackle. 0 is the default."),
        side.latency,
        (0, 1_000_000, 1000),
        0,
    );
    form.show_if(&row, is(servers));
    number(
        form,
        place,
        &gettext("Buffer (microseconds)"),
        &gettext("More helps against crackling. 0 is the default."),
        side.buffer,
        (0, 1_000_000, 1000),
        0,
    );
    number(
        form,
        place,
        &gettext("Voices"),
        &gettext("How many sounds QEMU hands to the host separately"),
        side.voices,
        (1, 64, 1),
        1,
    );
    form.switch(
        &gettext("Convert the sound"),
        &gettext("QEMU adapts the sound of the guest to the host. Surround sound needs this off."),
        key(side.mixing),
        get(place, |audio| audio.get(side.mixing[0]) != Some("no")),
        set(place, |audio, on: bool| {
            audio.set(side.mixing[0], (!on).then_some("no"));
            if !on {
                audio.set(side.fixed[0], None);
                forget_format(audio, side);
            }
        }),
    );
    form.switch(
        &gettext("Always the same format"),
        &gettext("Otherwise, QEMU follows the guest"),
        key(side.fixed),
        get(place, |audio| audio.get(side.fixed[0]) == Some("yes")),
        set(place, |audio, on: bool| {
            audio.set(side.fixed[0], on.then_some("yes"));
            if on {
                // libvirt wants to see it.
                audio.set(side.mixing[0], Some("yes"));
            } else {
                forget_format(audio, side);
            }
        }),
    );

    let is_fixed = || get(place, |audio| audio.get(side.fixed[0]) == Some("yes"));
    let value = |path: &'static str| {
        get(place, move |audio| {
            audio.get(path).unwrap_or_default().to_owned()
        })
    };
    let set_value = |path: &'static str| {
        set_to(place, move |audio, value: &String| {
            audio.set(path, non_empty(value));
        })
    };
    let default = || gettext("Default");
    let rates = ["", "22050", "32000", "44100", "48000", "96000", "192000"];
    let row = form.choice(
        &gettext("Sample rate"),
        help::none,
        key(side.frequency),
        rates.map(str::to_owned).to_vec(),
        move |rate| match rate.as_str() {
            "" => default(),
            rate => format!("{rate} Hz"),
        },
        value(side.frequency[0]),
        set_value(side.frequency[0]),
    );
    form.show_if(&row, is_fixed());
    let row = number(
        form,
        place,
        &gettext("Channels"),
        &gettext("2 is stereo"),
        side.channels,
        (1, 8, 1),
        2,
    );
    form.show_if(&row, is_fixed());
    let formats = ["", "s8", "u8", "s16", "u16", "s32", "u32", "f32"];
    let row = form.choice(
        &gettext("Format"),
        |format: &String| help::sound_format(format),
        key(side.format),
        formats.map(str::to_owned).to_vec(),
        move |format| match format.as_str() {
            "" => default(),
            format => format.to_owned(),
        },
        value(side.format[0]),
        set_value(side.format[0]),
    );
    form.show_if(&row, is_fixed());
}

/// libvirt only takes one when it is fixed.
fn forget_format(audio: &mut Element, side: &Side) {
    if let Some(element) = audio.find_mut(side.settings) {
        element.remove("settings");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulseaudio_starts_with_the_socket_of_the_user() {
        let mut audio = Element::parse("<audio id='1' type='spice'/>").unwrap();
        let socket = Some("/run/user/1000/pulse/native");
        choose_kind(&mut audio, &AudioKind::PulseAudio, socket);
        assert_eq!(audio.get("@serverName"), socket);
        // What the user entered stays.
        audio.set("@serverName", Some("host.example"));
        choose_kind(&mut audio, &AudioKind::PulseAudio, socket);
        assert_eq!(audio.get("@serverName"), Some("host.example"));
        choose_kind(&mut audio, &AudioKind::PipeWire, socket);
        assert_eq!(audio.to_string(), "<audio id='1' type='pipewire'/>");
        choose_kind(&mut audio, &AudioKind::PulseAudio, None);
        assert_eq!(audio.get("@serverName"), None);
    }
}
