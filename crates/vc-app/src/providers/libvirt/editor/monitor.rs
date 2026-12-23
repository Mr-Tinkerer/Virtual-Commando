// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages of the devices that look after a running guest: the watchdog and
//! the memory balloon.

use std::rc::Rc;

use gettextrs::gettext;
use virtual_commando_xml::{
    BalloonModel, DeviceRef, MemoryBalloon, Watchdog, WatchdogAction, WatchdogModel,
};

use super::super::devices;
use super::form::{self, Form, Key, get, set, set_to};
use super::{VcHardwareEditor, help};

pub fn watchdog(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    form.group(
        "",
        &gettext("It notices when the guest hangs. For that, a program in the guest, such as “watchdog” or systemd, has to report to it regularly."),
    );
    let key = |paths| Key::Device(place.clone(), paths);
    let model = get(place, |watchdog| Watchdog(watchdog).model());
    let row = form.choice(
        &gettext("Model"),
        help::watchdog_model,
        key(&["@model"]),
        WatchdogModel::KNOWN.iter().cloned().map(Some).collect(),
        |model| {
            model
                .as_ref()
                .map_or_else(String::new, devices::watchdog_name)
        },
        model.clone(),
        set_to(place, |watchdog, model: &Option<WatchdogModel>| {
            if let Some(model) = model {
                Watchdog(watchdog).set_model(model);
            }
        }),
    );
    let facts = editor.read(|edit| {
        let domain = &edit.definition;
        // libvirt would add it again.
        let is_built_in = domain.is_q35() && model(edit) == Some(WatchdogModel::Itco);
        (domain.is_q35(), domain.is_i440fx(), is_built_in)
    });
    let (is_q35, is_i440fx, is_built_in) = facts.unwrap_or_default();
    let reasons = WatchdogModel::KNOWN
        .iter()
        .zip(0..)
        .filter_map(|(model, at)| {
            let reason = match model {
                WatchdogModel::Itco if is_built_in => return None,
                _ if is_built_in => gettext("add another watchdog for it"),
                WatchdogModel::Itco if is_q35 => gettext("the chipset already has it"),
                WatchdogModel::Itco => gettext("needs the Q35 chipset"),
                WatchdogModel::Ib700 if !is_i440fx => gettext("needs the i440FX chipset"),
                WatchdogModel::Diag288 => gettext("only for IBM Z"),
                _ => return None,
            };
            Some((at, reason))
        });
    form::grey_out(&row, reasons.collect());

    form.choice(
        &gettext("When the guest hangs"),
        help::watchdog_action,
        key(&["@action"]),
        WatchdogAction::KNOWN
            .to_vec()
            .into_iter()
            .map(Some)
            .collect(),
        |action| {
            action
                .as_ref()
                .map_or_else(String::new, devices::watchdog_action)
        },
        get(place, |watchdog| {
            // What QEMU does when nothing is set.
            Some(Watchdog(watchdog).action().unwrap_or(WatchdogAction::Reset))
        }),
        |edit, action: &Option<WatchdogAction>| {
            if let Some(action) = action {
                edit.definition.set_watchdog_action(action);
            }
        },
    );
}

pub fn balloon(form: &Rc<Form>, place: &DeviceRef) {
    form.group(
        "",
        &gettext("It takes memory from the running guest and gives it back. How much is on the Memory page."),
    );
    let key = |paths| Key::Device(place.clone(), paths);
    form.choice(
        &gettext("Model"),
        help::balloon,
        key(&["@model"]),
        BalloonModel::KNOWN.iter().cloned().map(Some).collect(),
        |model| {
            model
                .as_ref()
                .map_or_else(String::new, devices::balloon_name)
        },
        get(place, |balloon| MemoryBalloon(balloon).model()),
        set_to(place, |balloon, model: &Option<BalloonModel>| {
            if let Some(model) = model {
                MemoryBalloon(balloon).set_model(model);
            }
        }),
    );
    let reporting = form.switch(
        &gettext("Return unused memory"),
        &gettext("Memory that the guest does not use goes back to the host by itself. Needs a current Linux guest."),
        key(&["@freePageReporting"]),
        get(place, |balloon| {
            MemoryBalloon(balloon).free_page_reporting() == Some(true)
        }),
        set(place, |balloon, on: bool| {
            MemoryBalloon(balloon).set_free_page_reporting(on.then_some(true));
        }),
    );
    let deflate = form.switch(
        &gettext("Help when memory runs out"),
        &gettext("The guest gets memory back before it has to stop one of its programs"),
        key(&["@autodeflate"]),
        get(place, |balloon| {
            MemoryBalloon(balloon).auto_deflate() == Some(true)
        }),
        set(place, |balloon, on: bool| {
            MemoryBalloon(balloon).set_auto_deflate(on.then_some(true));
        }),
    );
    let period = form.number(
        &gettext("Ask for memory use (seconds)"),
        &gettext("How often the guest reports how much memory it uses. 0 means never."),
        key(&["stats"]),
        (0, 3600, 1),
        get(place, |balloon| {
            MemoryBalloon(balloon).stats_period().unwrap_or(0).into()
        }),
        set(place, |balloon, period: u64| {
            let period = (period > 0).then_some(period as u32);
            MemoryBalloon(balloon).set_stats_period(period);
        }),
    );
    let is_on = || {
        get(place, |balloon| {
            MemoryBalloon(balloon).model() != Some(BalloonModel::None)
        })
    };
    form.show_if(&reporting, is_on());
    form.show_if(&deflate, is_on());
    form.show_if(&period, is_on());
}
