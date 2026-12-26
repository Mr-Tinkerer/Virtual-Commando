// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages Processor and Memory.

use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_libvirt::DomainEdit;
use virtual_commando_xml::{BalloonModel, CpuModel, DomainDef, Topology};

use super::VcHardwareEditor;
use super::form::{Form, Key};
use super::help;
use crate::format;

const MIB: u64 = 1 << 20;

pub fn cpu(form: &Rc<Form>, editor: &VcHardwareEditor) {
    let (threads, limit) = {
        let options = editor.options();
        let host = options.capabilities.as_ref();
        let limit = host.and_then(|host| host.max_vcpus());
        (options.cpu_threads, limit.unwrap_or(512))
    };
    let help = threads.map_or_else(String::new, |threads| {
        gettext("This host has {n}").replace("{n}", &threads.to_string())
    });
    form.group(
        &gettext("vCPUs"),
        &gettext("While the virtual machine runs, it can only get vCPUs up to the maximum."),
    );
    let limit = u64::from(limit);
    // More vCPUs than the host has only make a VM slower, so the sliders stop
    // there.
    let most = threads.map_or(16, |threads| u64::from(threads).min(limit));
    let count = form.number(
        &gettext("vCPUs"),
        &help,
        Key::Vcpus,
        (1, limit, 1),
        |edit| edit.definition.vcpus().into(),
        |edit, count| {
            change_vcpus(edit, |domain| {
                let count = count as u32;
                let max = domain.max_vcpus();
                if domain.topology().is_some() {
                    domain.set_vcpus(count.min(max), max);
                } else {
                    // Without room to grow, the maximum follows.
                    let has_room = max != domain.vcpus();
                    domain.set_vcpus(count, if has_room { max } else { count });
                }
            });
        },
    );
    form.slider(
        &count,
        move |edit| match edit.definition.topology() {
            Some(_) => edit.definition.max_vcpus().into(),
            None => most,
        },
        |count| count.to_string(),
    );
    added_hint(form);
    let max = form.number(
        &gettext("Maximum"),
        &gettext("What it can get without shutting down"),
        Key::Setting("vcpu", &["="]),
        (1, limit, 1),
        |edit| edit.definition.max_vcpus().into(),
        |edit, max| {
            let max = max as u32;
            let current = edit.definition.vcpus().min(max);
            change_vcpus(edit, |domain| domain.set_vcpus(current, max));
        },
    );

    form.on_update(glib::clone!(
        #[weak]
        max,
        move |editor| {
            let is_fixed = editor.read(|edit| edit.definition.topology().is_some());
            max.set_sensitive(!is_fixed.unwrap_or(false));
        }
    ));
    form.slider(&max, move |_| most, |count| count.to_string());
    numa_hint(form);

    form.group(&gettext("Model"), "");
    model(form, editor);
    topology(form, limit);
}

/// Changes the counts of the vCPUs, and the NUMA cells with them.
fn change_vcpus(edit: &mut DomainEdit, change: impl FnOnce(&mut DomainDef)) {
    let original = edit.original().clone();
    edit.definition.change_vcpus(&original, change);
}

/// Turns on every vCPU of a Linux guest.
const TURN_ON: &str = "echo 1 | sudo tee /sys/devices/system/cpu/cpu[1-9]*/online";

/// Without the guest agent, libvirt cannot tell whether the guest uses vCPUs that it
/// got while it runs.
fn added_hint(form: &Rc<Form>) {
    let text = gettext(
        "If the guest does not use them, shut the virtual machine down and start it again, or turn them on in the guest. On Linux, this command does that:",
    );
    let row = adw::ActionRow::builder()
        .title(gettext("The guest may leave added vCPUs switched off"))
        .use_markup(false)
        .subtitle(format!("{text}\n{TURN_ON}"))
        .subtitle_selectable(true)
        .build();
    row.add_prefix(
        &gtk::Image::builder()
            .icon_name("dialog-information-symbolic")
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build(),
    );
    form.on_update(glib::clone!(
        #[weak]
        row,
        move |editor| row.set_visible(editor.adds_vcpus())
    ));
    form.add(&row);
}

/// With one NUMA cell, there is nothing to divide.
fn numa_hint(form: &Rc<Form>) {
    let row = adw::ActionRow::builder()
        .title(gettext("The vCPUs are divided between NUMA cells"))
        .use_markup(false)
        .subtitle(gettext(
            "A smaller maximum takes away the vCPUs with the highest numbers, so a cell can end up with fewer than the others or none. New ones go into the first cell. To divide them in another way, change the cells in the XML.",
        ))
        .build();
    row.add_prefix(
        &gtk::Image::builder()
            .icon_name("dialog-information-symbolic")
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build(),
    );
    form.on_update(glib::clone!(
        #[weak]
        row,
        move |editor| {
            let cells = editor.read(|edit| edit.definition.numa_cells().count());
            row.set_visible(cells > Some(1));
        }
    ));
    form.add(&row);
}

/// Which kind of processor, without its name.
fn mode_name(model: &CpuModel) -> String {
    match model {
        CpuModel::Default => gettext("Default"),
        CpuModel::HostPassthrough => gettext("Same as the host (host-passthrough)"),
        CpuModel::HostModel => gettext("Close to the host (host-model)"),
        CpuModel::Maximum => gettext("All that QEMU can do (maximum)"),
        CpuModel::Custom(_) => gettext("Chosen model"),
    }
}

fn model(form: &Rc<Form>, editor: &VcHardwareEditor) {
    let options = editor.options();
    let host = options.capabilities.as_ref();
    let has = |mode| host.is_none_or(|host| host.has_cpu_mode(mode));
    let models: Vec<String> = host
        .map(|host| host.cpu_models().into_iter().map(str::to_owned).collect())
        .unwrap_or_default();
    let mut modes = vec![CpuModel::Default];
    for (name, mode) in [
        ("host-passthrough", CpuModel::HostPassthrough),
        ("host-model", CpuModel::HostModel),
        ("maximum", CpuModel::Maximum),
    ] {
        if has(name) {
            modes.push(mode);
        }
    }
    if !models.is_empty() {
        modes.push(CpuModel::Custom(String::new()));
    }
    let first = models.first().cloned().unwrap_or_default();
    form.choice(
        &gettext("Processor"),
        help::processor,
        Key::Setting("cpu", &["@mode", "model"]),
        modes,
        mode_name,
        |edit| match edit.definition.cpu() {
            CpuModel::Custom(_) => CpuModel::Custom(String::new()),
            other => other,
        },
        move |edit, mode| {
            let is_custom = |mode: &CpuModel| matches!(mode, CpuModel::Custom(_));
            if is_custom(mode) && is_custom(&edit.definition.cpu()) {
                return;
            }
            let model = match mode {
                CpuModel::Custom(_) => CpuModel::Custom(first.clone()),
                other => other.clone(),
            };
            edit.definition.set_cpu(&model);
        },
    );
    let row = form.choice(
        &gettext("Model"),
        help::none,
        Key::Setting("cpu", &["model"]),
        models,
        String::clone,
        |edit| match edit.definition.cpu() {
            CpuModel::Custom(name) => name,
            _ => String::new(),
        },
        |edit, name| {
            if !name.is_empty() {
                edit.definition.set_cpu(&CpuModel::Custom(name.clone()));
            }
        },
    );
    form.show_if(&row, |edit| {
        matches!(edit.definition.cpu(), CpuModel::Custom(_))
    });
}

fn topology(form: &Rc<Form>, limit: u64) {
    form.group(
        &gettext("Topology"),
        &gettext("How the vCPUs look to the guest. Some systems, such as Windows, only use one or two sockets."),
    );
    let has_one = |edit: &DomainEdit| edit.definition.topology().is_some();
    let key = || Key::Setting("cpu", &["topology"]);
    form.switch(
        &gettext("Set the topology"),
        &gettext("The maximum of the vCPUs is then sockets × cores × threads"),
        key(),
        has_one,
        |edit, is_on| {
            let domain = &edit.definition;
            let new = Topology {
                sockets: 1,
                cores: domain.max_vcpus(),
                threads: 1,
            };
            change_vcpus(edit, |domain| domain.set_topology(is_on.then_some(new)));
        },
    );
    let row = |title: &str, path, part: fn(&mut Topology) -> &mut u32| {
        let row = form.number(
            title,
            "",
            Key::Setting("cpu", path),
            (1, limit, 1),
            move |edit| {
                let topology = edit.definition.topology();
                topology.map_or(1, |mut topology| u64::from(*part(&mut topology)))
            },
            move |edit, value| {
                let domain = &edit.definition;
                let Some(mut topology) = domain.topology() else {
                    return;
                };
                // The host has a limit for all of them together.
                let others = domain.max_vcpus() / (*part(&mut topology)).max(1);
                let most = limit / u64::from(others.max(1));
                *part(&mut topology) = value.min(most.max(1)) as u32;
                change_vcpus(edit, |domain| domain.set_topology(Some(topology)));
            },
        );
        form.show_if(&row, has_one);
    };
    row(&gettext("Sockets"), &["topology@sockets"], |it| {
        &mut it.sockets
    });
    row(&gettext("Cores per socket"), &["topology@cores"], |it| {
        &mut it.cores
    });
    row(&gettext("Threads per core"), &["topology@threads"], |it| {
        &mut it.threads
    });
}

pub fn memory(form: &Rc<Form>, editor: &VcHardwareEditor) {
    let host = editor.options().memory;
    let help = host.map_or_else(String::new, |memory| {
        gettext("This host has {size}").replace("{size}", &format::bytes(memory))
    });
    let limit = host.map_or(16 << 20, |memory| memory / MIB);
    let group = form.group("", "");
    form.on_update(move |editor| {
        let has_balloon = editor.read(|edit| {
            let mut balloons = edit.definition.balloons();
            balloons.any(|balloon| balloon.model() != Some(BalloonModel::None))
        });
        group.set_description(Some(&if has_balloon == Some(true) {
            gettext("While the virtual machine runs, its memory balloon can take memory back and return it, up to the maximum.")
        } else {
            gettext("Without a memory balloon, the virtual machine always has the maximum.")
        }));
    });
    let size = |mib| format::bytes(mib * MIB);
    let row = form.number(
        &gettext("Memory (MiB)"),
        &help,
        Key::Setting("currentMemory", &[""]),
        (64, limit, 256),
        |edit| edit.definition.memory().unwrap_or_default() / MIB,
        |edit, size| {
            let domain = &mut edit.definition;
            let size = size * MIB;
            let max = domain.max_memory().unwrap_or_default();
            // Without room to grow, the maximum follows.
            let max = if domain.memory() == Some(max) {
                size
            } else {
                max
            };
            domain.set_memory(size, max);
        },
    );
    form.slider(&row, move |_| limit, size);
    let row = form.number(
        &gettext("Maximum (MiB)"),
        &gettext("What it can get without shutting down"),
        Key::Setting("memory", &[""]),
        (64, limit, 256),
        |edit| edit.definition.max_memory().unwrap_or_default() / MIB,
        |edit, max| {
            let max = max * MIB;
            let current = edit.definition.memory().unwrap_or(max).min(max);
            edit.definition.set_memory(current, max);
        },
    );
    form.slider(&row, move |_| limit, size);
    form.advanced();
    let shared = form.switch(
        &gettext("Shared with the host"),
        &gettext("Shared folders with virtiofs need this"),
        Key::Setting("memoryBacking", &["source", "access"]),
        |edit| edit.definition.shared_memory(),
        |edit, on| edit.definition.set_shared_memory(on),
    );
    shared.set_subtitle_lines(0);
}
