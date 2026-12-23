// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The page of a controller. USB has its own in `other.rs`.

use std::rc::Rc;

use gettextrs::gettext;
use virtual_commando_libvirt::DomainEdit;
use virtual_commando_xml::{Controller, ControllerType, DeviceRef};

use super::super::devices;
use super::form::{self, Form, Key, get, non_empty, set, set_to};
use super::{VcHardwareEditor, help};

/// Without `dc390`, because libvirt 12 asks QEMU for a name that it does not
/// know.
const SCSI: [&str; 8] = [
    "virtio-scsi",
    "virtio-transitional",
    "virtio-non-transitional",
    "lsilogic",
    "lsisas1068",
    "lsisas1078",
    "vmpvscsi",
    "am53c974",
];
const SERIAL: [&str; 3] = ["virtio", "virtio-transitional", "virtio-non-transitional"];

/// Why it cannot be removed.
pub fn why_it_stays(edit: &DomainEdit, place: &DeviceRef) -> Option<String> {
    let domain = &edit.definition;
    let controller = Controller(domain.device(place)?);
    let is_first = controller.index().unwrap_or(0) == 0;
    match controller.kind()? {
        ControllerType::Sata if is_first && domain.is_q35() => {
            Some(gettext("This controller is part of the Q35 chipset."))
        }
        ControllerType::VirtioSerial
            if domain
                .channels()
                .map(|it| it.0)
                .chain(domain.consoles().map(|it| it.0))
                .any(|it| it.get("target@type") == Some("virtio")) =>
        {
            Some(gettext(
                "The guest agents and the text consoles need this controller.",
            ))
        }
        _ => {
            let disks = domain.disks_on(&controller);
            (!disks.is_empty()).then(|| {
                gettext("These disks need this controller: {disks}")
                    .replace("{disks}", &disks.join(", "))
            })
        }
    }
}

pub fn page(form: &Rc<Form>, editor: &VcHardwareEditor, place: &DeviceRef) {
    form.group("", "");
    let key = |paths| Key::Device(place.clone(), paths);
    let kind = editor.read(|edit| Controller(edit.definition.device(place)?).kind());
    let kind = kind.flatten();
    let is_storage = matches!(
        kind,
        Some(
            ControllerType::Sata | ControllerType::Scsi | ControllerType::Ide | ControllerType::Fdc
        )
    ) || kind == Some(ControllerType::Nvme);
    let models: &[&str] = match kind {
        Some(ControllerType::Scsi) => &SCSI,
        Some(ControllerType::VirtioSerial) => &SERIAL,
        _ => &[],
    };
    if !models.is_empty() {
        let models = models.iter().map(|model| Some((*model).to_owned()));
        let help: fn(&Option<String>) -> String = if kind == Some(ControllerType::Scsi) {
            help::scsi_model
        } else {
            help::virtio_model
        };
        form.choice(
            &gettext("Model"),
            help,
            key(&["@model"]),
            std::iter::once(None).chain(models).collect(),
            |model| {
                model
                    .as_deref()
                    .map_or_else(|| gettext("Default"), devices::controller_model)
            },
            get(place, |controller| {
                Controller(controller).model().map(str::to_owned)
            }),
            set_to(place, |controller, model: &Option<String>| {
                Controller(controller).change_model(model.as_deref());
            }),
        );
    }
    if is_storage {
        let device = place.clone();
        form.info(&gettext("Disks"), Key::None, move |editor| {
            let disks = editor.read(|edit| {
                let controller = Controller(edit.definition.device(&device)?);
                Some(edit.definition.disks_on(&controller))
            });
            let disks = disks.flatten().unwrap_or_default();
            if disks.is_empty() {
                gettext("None")
            } else {
                disks.join(", ")
            }
        });
    }
    form.info(&gettext("Index"), Key::None, {
        let index = get(place, |controller| Controller(controller).index());
        move |editor| {
            let index = editor.read(&index).flatten();
            index.map_or_else(String::new, |index| index.to_string())
        }
    });
    match kind {
        Some(ControllerType::Nvme) => {
            form.text(
                &gettext("Serial number"),
                key(&["serial"]),
                form::anything,
                get(place, |controller| {
                    Controller(controller)
                        .serial()
                        .unwrap_or_default()
                        .to_owned()
                }),
                set_to(place, |controller, serial: &str| {
                    Controller(controller).set_serial(non_empty(serial));
                }),
            );
        }
        Some(ControllerType::VirtioSerial) => {
            form.number(
                &gettext("Ports"),
                &gettext("How many agents and text consoles it has room for"),
                key(&["@ports"]),
                (1, 31, 1),
                // QEMU has as many when nothing is set.
                get(place, |controller| {
                    Controller(controller).ports().unwrap_or(31).into()
                }),
                set(place, |controller, ports: u64| {
                    Controller(controller).set_ports(Some(ports as u32));
                }),
            );
        }
        Some(ControllerType::Scsi) => {
            let advanced = form.advanced();
            form.number(
                &gettext("Queues"),
                &gettext("As many as the guest has vCPUs is the fastest. 0 is the default."),
                key(&["driver@queues"]),
                (0, 256, 1),
                get(place, |controller| {
                    Controller(controller).queues().unwrap_or(0).into()
                }),
                set(place, |controller, queues: u64| {
                    let queues = (queues > 0).then_some(queues as u32);
                    Controller(controller).set_queues(queues);
                }),
            );
            form.show_if(
                &advanced,
                get(place, |controller| Controller(controller).is_virtio()),
            );
        }
        _ => {}
    }
}
