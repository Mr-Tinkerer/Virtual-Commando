// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages Processor and Memory.

use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use virtual_commando_xml::CpuModel;

use super::VcHardwareEditor;
use super::form::{Form, Key};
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
    form.number(
        &gettext("vCPUs"),
        &help,
        Key::Setting("vcpu", &[""]),
        (1, limit, 1),
        |edit| edit.definition.vcpus().into(),
        |edit, count| {
            let domain = &mut edit.definition;
            let count = count as u32;
            // Without room to grow, the maximum follows.
            let max = if domain.max_vcpus() == domain.vcpus() {
                count
            } else {
                domain.max_vcpus()
            };
            domain.set_vcpus(count, max);
        },
    );
    form.number(
        &gettext("Maximum"),
        &gettext("What it can get without shutting down"),
        Key::Setting("vcpu", &["="]),
        (1, limit, 1),
        |edit| edit.definition.max_vcpus().into(),
        |edit, max| {
            let max = max as u32;
            let current = edit.definition.vcpus().min(max);
            edit.definition.set_vcpus(current, max);
        },
    );

    form.group(&gettext("Model"), "");
    model(form, editor);
}

/// Which kind of processor, without its name.
fn mode_name(model: &CpuModel) -> String {
    match model {
        CpuModel::Default => gettext("Default"),
        CpuModel::HostPassthrough => gettext("Same as the host (host-passthrough)"),
        CpuModel::HostModel => gettext("Close to the host (host-model)"),
        CpuModel::Maximum => gettext("Everything QEMU can emulate (maximum)"),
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
        &gettext("The same as the host is the fastest. A model lets it move to other hosts."),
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
        "",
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
    let topology = form.info(
        &gettext("Topology"),
        Key::Setting("cpu", &["topology"]),
        |editor| {
            let count = |name: &str| {
                let path = format!("cpu/topology@{name}");
                let count =
                    editor.read(|edit| edit.definition.element().get(&path).map(str::to_owned));
                count.flatten().unwrap_or_else(|| "1".into())
            };
            gettext("{sockets} sockets, {cores} cores, {threads} threads")
                .replace("{sockets}", &count("sockets"))
                .replace("{cores}", &count("cores"))
                .replace("{threads}", &count("threads"))
        },
    );
    form.show_if(&topology, |edit| {
        edit.definition.element().find("cpu/topology").is_some()
    });
}

pub fn memory(form: &Rc<Form>, editor: &VcHardwareEditor) {
    let host = editor.options().memory;
    let help = host.map_or_else(String::new, |memory| {
        gettext("This host has {size}").replace("{size}", &format::bytes(memory))
    });
    let limit = host.map_or(16 << 20, |memory| memory / MIB);
    form.group(
        "",
        &gettext("While the virtual machine runs, its memory balloon can take memory back and return it, up to the maximum."),
    );
    form.number(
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
    form.number(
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
