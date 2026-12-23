// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages Overview and Boot Order.

use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_xml::{DeviceRef, DomainDef, Element, Firmware};

use super::super::devices;
use super::VcHardwareEditor;
use super::form::{self, Form, Key};
use crate::{os, rename_dialog};

pub fn overview(form: &Rc<Form>, editor: &VcHardwareEditor) {
    form.group("", "");
    let name = form.info(
        &gettext("Display Name (title)"),
        Key::Setting("title", &[""]),
        |editor| {
            let title = editor.read(|edit| edit.definition.title().map(str::to_owned));
            title
                .flatten()
                .unwrap_or_else(|| editor.vm().with(|vm| vm.name.clone()))
        },
    );
    // Renaming is not part of the settings, and happens right away.
    form.button(&name, &gettext("_Rename…"), |editor| {
        if let Some(view) = editor.main_view() {
            rename_dialog::ask(&view, editor.vm());
        }
    });
    form.info(&gettext("Internal Name (name)"), Key::None, |editor| {
        editor.vm().with(|vm| match &vm.pending_rename {
            Some(new) if *new != vm.name => gettext("{old}, “{new}” after it shuts down")
                .replace("{old}", &vm.name)
                .replace("{new}", new),
            _ => vm.name.clone(),
        })
    });
    form.text(
        &gettext("Description"),
        Key::Setting("description", &[""]),
        form::anything,
        |edit| edit.definition.description().unwrap_or_default().into(),
        |edit, text| edit.definition.set_description(form::non_empty(text)),
    );
    form.choice(
        &gettext("Operating system"),
        &gettext("Only for the icon and for good defaults"),
        Key::None,
        [None]
            .into_iter()
            .chain(os::KNOWN.iter().map(|&id| Some(id.to_owned())))
            .collect(),
        |id| id.as_deref().map_or_else(os::unknown, os::name),
        |edit| edit.definition.os_id().map(str::to_owned),
        |edit, id| edit.definition.set_os_id(id.as_deref()),
    );

    form.group(&gettext("Firmware"), "");
    firmware(form, editor);

    form.advanced();
    template(form);
    form.info("UUID", Key::None, |editor| {
        let uuid = editor.read(|edit| edit.definition.uuid().map(str::to_owned));
        uuid.flatten().unwrap_or_default()
    });
    form.info(
        &gettext("Machine type"),
        Key::Setting("os", &["type@machine"]),
        |editor| {
            let get = |domain: &DomainDef| {
                devices::join(vec![
                    domain.architecture().map(str::to_owned),
                    domain.machine().map(str::to_owned),
                ])
            };
            editor
                .read(|edit| get(&edit.definition))
                .unwrap_or_default()
        },
    );
    form.info(&gettext("Virtualization"), Key::None, |editor| {
        let kind = editor.read(|edit| edit.definition.hypervisor().map(str::to_owned));
        match kind.flatten().as_deref() {
            Some("kvm") => "KVM".into(),
            Some("qemu") => gettext("QEMU without acceleration (slow)"),
            other => other.unwrap_or_default().to_owned(),
        }
    });
}

fn firmware(form: &Rc<Form>, editor: &VcHardwareEditor) {
    const PATHS: &[&str] = &["@firmware", "firmware", "loader"];
    let mut choices = vec![Some(Firmware::Bios)];
    {
        let options = editor.options();
        let host = options.capabilities.as_ref();
        if host.is_none_or(|host| host.has_uefi()) {
            choices.push(Some(Firmware::Uefi { secure_boot: false }));
        }
        if host.is_none_or(|host| host.has_secure_boot()) {
            choices.push(Some(Firmware::Uefi { secure_boot: true }));
        }
    }
    let help =
        gettext("An installed guest usually only starts with the firmware it was installed with");
    form.choice_with_warning(
        &gettext("Firmware"),
        &help,
        Key::Setting("os", PATHS),
        choices,
        |firmware| firmware.map_or_else(|| gettext("Set by hand"), devices::firmware_name),
        |edit| edit.definition.firmware(),
        |edit, firmware| {
            if let Some(firmware) = *firmware {
                edit.definition.set_firmware(firmware);
            }
        },
        |edit, firmware| firmware_warning(&edit.definition, (*firmware)?),
    );
    let row = form.info(
        &gettext("UEFI settings file"),
        Key::Setting("os", &["nvram"]),
        |editor| {
            let file = editor.read(|edit| edit.definition.nvram().map(str::to_owned));
            file.flatten()
                .unwrap_or_else(|| gettext("Created when it first starts"))
        },
    );
    form.show_if(&row, |edit| is_uefi(&edit.definition));
    let button = form.button(&row, &gettext("_Reset"), |editor| {
        editor.change(|edit| {
            edit.definition.reset_nvram();
        });
    });
    button.set_tooltip_text(Some(&gettext(
        "Start with new UEFI settings. The old file stays.",
    )));
    form.show_if(&button, |edit| edit.definition.nvram().is_some());
}

/// BIOS and UEFI start a disk in different ways. Secure Boot does not matter
/// for that.
fn firmware_warning(domain: &DomainDef, new: Firmware) -> Option<adw::AlertDialog> {
    let has_disk = domain.disks().any(|disk| !disk.is_removable());
    let becomes_uefi = new != Firmware::Bios;
    if !has_disk || is_uefi(domain) == becomes_uefi {
        return None;
    }
    let (heading, body) = if becomes_uefi {
        (
            gettext("Change the Firmware to UEFI?"),
            gettext(
                "A system that was installed with BIOS may not start any more, unless its disk is converted first: it needs a GPT partition table and an EFI system partition. Back up the disk before you do that. You can change back to BIOS at any time.",
            ),
        )
    } else {
        (
            gettext("Change the Firmware to BIOS?"),
            gettext(
                "A system that was installed with UEFI may not start any more, unless its disk is converted first: it needs a boot loader for BIOS. Back up the disk before you do that. You can change back to UEFI at any time.",
            ),
        )
    };
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("change", &gettext("Change _Firmware"));
    dialog.set_response_appearance("change", adw::ResponseAppearance::Destructive);
    Some(dialog)
}

fn is_uefi(domain: &DomainDef) -> bool {
    matches!(domain.firmware(), Some(Firmware::Uefi { .. }))
}

fn template(form: &Rc<Form>) {
    let template = form.text(
        &gettext("Template for new UEFI settings"),
        Key::Setting("os", &["nvram@template"]),
        |_, text| {
            let is_fine = text.is_empty() || text.starts_with('/');
            (!is_fine).then(|| gettext("The path has to start with “/”"))
        },
        |edit| edit.definition.nvram_template().unwrap_or_default().into(),
        |edit, text| edit.definition.set_nvram_template(form::non_empty(text)),
    );
    form.show_if(&template, |edit| is_uefi(&edit.definition));
}

fn can_boot(device: &Element) -> bool {
    matches!(device.name(), "disk" | "interface" | "hostdev")
}

pub fn boot(form: &Rc<Form>, editor: &VcHardwareEditor) {
    let (order, others) = editor
        .read(|edit| {
            let order = edit.definition.boot_order();
            let others = edit.definition.device_refs();
            let others = others
                .filter(|(place, device)| can_boot(device) && !order.contains(place))
                .map(|(place, _)| place)
                .collect::<Vec<_>>();
            (order, others)
        })
        .unwrap_or_default();

    let group = form.group(
        &gettext("Boot Order"),
        &gettext("The virtual machine tries these from top to bottom."),
    );
    let dot = form::dot();
    group.set_header_suffix(Some(&dot));
    form.on_update(move |editor| form::set_dot(&dot, editor.mark(&Key::BootOrder)));
    let count = order.len();
    for (position, device) in order.iter().chain(&others).enumerate() {
        let Some(row) = boot_row(editor, device) else {
            continue;
        };
        let is_on = position < count;
        let change = |new: Vec<DeviceRef>| {
            glib::clone!(
                #[weak]
                editor,
                move || {
                    editor.change(|edit| edit.definition.set_boot_order(&new));
                    editor.rebuild();
                }
            )
        };
        let toggled = if is_on {
            let mut new = order.clone();
            new.remove(position);
            new
        } else {
            order.iter().chain([device]).cloned().collect()
        };
        let check = gtk::CheckButton::builder()
            .active(is_on)
            .valign(gtk::Align::Center)
            .tooltip_text(gettext("Start from this device"))
            .build();
        let toggle = change(toggled);
        check.connect_toggled(move |_| toggle());
        row.add_prefix(&check);
        row.set_activatable_widget(Some(&check));
        if is_on {
            for (icon, tooltip, other) in [
                (
                    "go-up-symbolic",
                    gettext("Move up"),
                    position.checked_sub(1),
                ),
                (
                    "go-down-symbolic",
                    gettext("Move down"),
                    Some(position + 1).filter(|&next| next < count),
                ),
            ] {
                let button = gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tooltip)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .sensitive(other.is_some())
                    .build();
                if let Some(other) = other {
                    let mut new = order.clone();
                    new.swap(position, other);
                    let moved = change(new);
                    button.connect_clicked(move |_| moved());
                }
                row.add_suffix(&button);
            }
        }
        form.add(&row);
    }

    form.group("", "");
    form.switch(
        &gettext("Boot menu"),
        &gettext("Lets you pick a device on the console while it starts"),
        Key::Setting("os", &["bootmenu"]),
        |edit| edit.definition.boot_menu().unwrap_or(false),
        |edit, on| edit.definition.set_boot_menu(on.then_some(true)),
    );
}

fn boot_row(editor: &VcHardwareEditor, device: &DeviceRef) -> Option<adw::ActionRow> {
    let description = editor
        .read(|edit| edit.definition.device(device).and_then(devices::describe))
        .flatten()?;
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(&description.title)
        .subtitle(&description.summary)
        .build();
    row.add_prefix(&gtk::Image::from_icon_name(description.icon));
    Some(row)
}
