// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The devices of a VM in the status bar, and the menu with the USB devices of
//! its host.

use std::cell::RefCell;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::DeviceActivity;

use crate::errors;
use crate::library::VcVm;
use crate::logging::steps::{self, N_, Step};
use crate::providers::{self, DeviceKind, ProviderUi, QuickAction, StatusDevice, UsbChoice};

/// In the order of the status bar.
const KINDS: [DeviceKind; 5] = [
    DeviceKind::Disk,
    DeviceKind::Removable,
    DeviceKind::Network,
    DeviceKind::Usb,
    DeviceKind::Sound,
];

fn icon(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Disk => "drive-harddisk-symbolic",
        DeviceKind::Removable => "drive-optical-symbolic",
        DeviceKind::Network => "network-wired-symbolic",
        DeviceKind::Usb => "media-removable-symbolic",
        DeviceKind::Sound => "audio-speakers-symbolic",
    }
}

fn label(kind: DeviceKind) -> String {
    match kind {
        DeviceKind::Disk => gettext("Disks"),
        DeviceKind::Removable => gettext("CD/DVD and Floppy"),
        DeviceKind::Network => gettext("Network"),
        DeviceKind::Usb => gettext("USB"),
        DeviceKind::Sound => gettext("Sound"),
    }
}

/// `None` when the app knows nothing about the devices of this provider.
pub fn ui(vm: &VcVm) -> Option<&'static dyn ProviderUi> {
    vm.connection()?.provider_id().and_then(providers::ui)
}

/// One icon for each kind of device that the VM has.
#[derive(Default)]
pub struct DeviceIcons {
    shown: RefCell<Vec<StatusDevice>>,
    buttons: RefCell<Vec<(DeviceKind, gtk::MenuButton)>>,
    activity: RefCell<Option<DeviceActivity>>,
}

impl DeviceIcons {
    pub fn update(&self, place: &gtk::Box, vm: &VcVm, devices: Vec<StatusDevice>) {
        if *self.shown.borrow() == devices {
            return;
        }
        // Opening a menu can bring news about it.
        let is_open = |button: &gtk::MenuButton| {
            let popover = button.popover();
            popover.is_some_and(|popover| popover.is_visible())
        };
        let old = self.buttons.take();
        let open = old.iter().find(|(_, button)| is_open(button));
        let open = open.map(|(kind, _)| *kind);
        while let Some(child) = place.first_child() {
            place.remove(&child);
        }
        let buttons = KINDS.iter().filter_map(|&kind| {
            let same: Vec<_> = devices.iter().filter(|it| it.kind == kind).collect();
            if same.is_empty() {
                return None;
            }
            let button = button(vm, kind, &same);
            place.append(&button);
            Some((kind, button))
        });
        let buttons: Vec<_> = buttons.collect();
        self.shown.replace(devices);
        let open = buttons.iter().find(|(kind, _)| Some(*kind) == open);
        let open = open.map(|(_, button)| button.clone());
        self.buttons.replace(buttons);
        if let Some(button) = open {
            button.popup();
        }
    }

    /// Lights up what did something since the last time.
    pub fn show_activity(&self, new: DeviceActivity) {
        let old = self.activity.replace(Some(new.clone()));
        let shown = self.shown.borrow();
        for (kind, button) in &*self.buttons.borrow() {
            let is_active = shown.iter().filter(|it| it.kind == *kind).any(|device| {
                let count = |all: &DeviceActivity| all.get(device.activity.as_ref()?).copied();
                old.as_ref()
                    .is_some_and(|old| count(old).is_some() && count(old) != count(&new))
            });
            if is_active {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
    }

    /// The VM is off, or runs again and counts from 0.
    pub fn forget_activity(&self) {
        self.activity.take();
        for (_, button) in &*self.buttons.borrow() {
            button.remove_css_class("active");
        }
    }
}

fn button(vm: &VcVm, kind: DeviceKind, devices: &[&StatusDevice]) -> gtk::MenuButton {
    let lines = devices.iter().map(|device| match device.summary.as_str() {
        "" => device.title.clone(),
        summary => format!("{}: {summary}", device.title),
    });
    let list = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let popover = gtk::Popover::builder().child(&list).build();
    for device in devices {
        list.append(&row(vm, device, &popover));
    }
    popover.connect_show(glib::clone!(
        #[strong]
        vm,
        move |_| {
            if let Some(ui) = ui(&vm) {
                ui.refresh_devices(&vm);
            }
        }
    ));
    let button = gtk::MenuButton::builder()
        .icon_name(icon(kind))
        .tooltip_text(lines.collect::<Vec<_>>().join("\n"))
        .popover(&popover)
        .direction(gtk::ArrowType::Up)
        .css_classes(["flat", "console-device"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(&label(kind))]);
    if !devices.iter().any(|device| device.is_on) {
        button.add_css_class("idle");
    }
    button
}

fn row(vm: &VcVm, device: &StatusDevice, popover: &gtk::Popover) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    for (text, class) in [(&device.title, "heading"), (&device.summary, "caption")] {
        let label = gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .max_width_chars(40)
            .css_classes([class])
            .visible(!text.is_empty())
            .build();
        texts.append(&label);
    }
    row.append(&texts);
    if let Some(action) = device.action {
        let text = match action {
            QuickAction::Eject => gettext("_Eject"),
            QuickAction::PlugIn => gettext("_Connect"),
            QuickAction::Unplug | QuickAction::Remove => gettext("_Disconnect"),
        };
        let button = gtk::Button::builder()
            .label(text)
            .use_underline(true)
            .valign(gtk::Align::Center)
            .build();
        button.connect_clicked(glib::clone!(
            #[weak]
            popover,
            #[strong]
            vm,
            #[strong]
            device,
            move |button| {
                popover.popdown();
                quick_action(button, &vm, &device, action);
            }
        ));
        row.append(&button);
    }
    let settings = gtk::Button::builder()
        .icon_name("applications-engineering-symbolic")
        .tooltip_text(gettext("Settings"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    settings.connect_clicked(glib::clone!(
        #[weak]
        popover,
        #[strong]
        vm,
        #[strong(rename_to = page)]
        device.page,
        move |button| {
            popover.popdown();
            let Some(root) = button.root() else { return };
            Step::new("vm.settings", N_("Open the settings"))
                .vm(&vm)
                .target(page.clone())
                .run(|| {
                    if let Some(ui) = ui(&vm) {
                        ui.edit_settings(root.upcast_ref(), &vm, Some(&page));
                    }
                });
        }
    ));
    row.append(&settings);
    row
}

fn quick_action(widget: &gtk::Button, vm: &VcVm, device: &StatusDevice, action: QuickAction) {
    let (Some(ui), Some(root)) = (ui(vm), widget.root()) else {
        return;
    };
    let (title, failed) = match action {
        QuickAction::Eject => (N_("Eject a disc"), gettext("Could Not Eject the Disc")),
        QuickAction::PlugIn => (
            N_("Connect the network"),
            gettext("Could Not Connect the Network"),
        ),
        QuickAction::Unplug => (
            N_("Disconnect the network"),
            gettext("Could Not Disconnect the Network"),
        ),
        QuickAction::Remove => (
            N_("Disconnect a USB device"),
            gettext("Could Not Disconnect the USB Device"),
        ),
    };
    let step = Step::new("vm.device", title).vm(vm).target(&device.id);
    step.run(|| {
        let work = ui.quick_action(vm, device, action);
        let vm = vm.clone();
        steps::spawn(async move {
            match work.await {
                Ok(()) => tracing::info!("device changed"),
                Err(error) => errors::show_for_vm(&root, &vm, &failed, &error),
            }
        });
    });
}

// USB

/// The USB devices of the host, with a check mark at those that the VM has. It
/// reads them whenever it opens.
pub fn usb_popover(vm: &VcVm) -> gtk::Popover {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(360)
        .child(&list)
        .build();
    let popover = gtk::Popover::builder()
        .child(&scrolled)
        .width_request(280)
        .build();
    popover.connect_show(glib::clone!(
        #[strong]
        vm,
        move |popover| {
            let (vm, popover, list) = (vm.clone(), popover.clone(), list.clone());
            glib::spawn_future_local(async move { fill(&vm, &popover, &list).await });
        }
    ));
    popover
}

async fn fill(vm: &VcVm, popover: &gtk::Popover, list: &gtk::Box) {
    let clear = || {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
    };
    let note = |text: &str| {
        let label = gtk::Label::builder()
            .label(text)
            .wrap(true)
            .xalign(0.0)
            .max_width_chars(36)
            .css_classes(["dim-label"])
            .build();
        list.append(&label);
    };
    let Some(ui) = ui(vm) else { return };
    if list.first_child().is_none() {
        list.append(&adw::Spinner::new());
    }
    let choices = ui.usb_devices(vm).await;
    clear();
    let host = vm.connection().map(|connection| connection.label());
    let heading = gettext("USB Devices of {host}").replace("{host}", &host.unwrap_or_default());
    let heading = gtk::Label::builder()
        .label(heading)
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    list.append(&heading);
    match choices {
        Ok(choices) if choices.is_empty() => note(&gettext("Nothing is plugged in.")),
        Ok(choices) => {
            note(&gettext(
                "The host cannot use a device while the virtual machine has it.",
            ));
            for choice in choices {
                list.append(&usb_row(vm, popover, choice));
            }
        }
        Err(error) => {
            tracing::warn!("could not list the USB devices\n{}", error.log_text());
            note(error.summary());
        }
    }
}

fn usb_row(vm: &VcVm, popover: &gtk::Popover, choice: UsbChoice) -> gtk::CheckButton {
    let label = gtk::Label::builder()
        .label(&choice.title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .max_width_chars(40)
        .build();
    let check = gtk::CheckButton::builder()
        .child(&label)
        .active(choice.is_connected)
        .tooltip_text(&choice.title)
        .build();
    check.connect_toggled(glib::clone!(
        #[weak]
        popover,
        #[strong]
        vm,
        move |check| {
            let is_wanted = check.is_active();
            let (Some(ui), Some(root)) = (ui(&vm), check.root()) else {
                return;
            };
            // Opening it again shows what is true by then.
            popover.popdown();
            let (title, failed) = if is_wanted {
                (
                    N_("Connect a USB device"),
                    gettext("Could Not Connect the USB Device"),
                )
            } else {
                (
                    N_("Disconnect a USB device"),
                    gettext("Could Not Disconnect the USB Device"),
                )
            };
            let step = Step::new("vm.device", title).vm(&vm).target(&choice.id);
            step.run(|| {
                let work = ui.set_usb(&vm, &choice, is_wanted);
                let vm = vm.clone();
                steps::spawn(async move {
                    match work.await {
                        Ok(()) => tracing::info!("USB device changed"),
                        Err(error) => errors::show_for_vm(&root, &vm, &failed, &error),
                    }
                });
            });
        }
    ));
    check
}
