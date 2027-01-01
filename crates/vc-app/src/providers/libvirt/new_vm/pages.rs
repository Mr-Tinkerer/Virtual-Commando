// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the pages of the wizard show, and how they change the `Draft`.

use std::sync::Arc;

use super::draft::{GIB, MEMORY_STEP, MIB};
use super::*;
use crate::os;

fn page_name(page: usize) -> String {
    match PAGES[page] {
        "source" => gettext("Install source"),
        "os" => gettext("Operating system"),
        "resources" => gettext("Resources"),
        _ => gettext("Summary"),
    }
}

/// Such as "4 GiB", without rounding anything.
fn memory_text(mib: u64) -> String {
    if mib.is_multiple_of(512) && mib >= 1024 {
        format::bytes(mib * MIB)
    } else {
        format!("{mib} MiB")
    }
}

/// Reads "4", "4.5 GiB" or "512 MiB" as MiB.
fn parse_memory(text: &str) -> Option<f64> {
    let text = text.trim().to_lowercase().replace(',', ".");
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.');
    let (number, unit) = text.split_at(end.unwrap_or(text.len()));
    let number: f64 = number.parse().ok()?;
    match unit.trim() {
        "" | "g" | "gb" | "gib" => Some(number * 1024.0),
        "m" | "mb" | "mib" => Some(number),
        _ => None,
    }
}

/// The name of a system without the name of its maker.
pub fn short_name(os: Option<&OsInfo>) -> String {
    os.map_or_else(os::unknown, |os| {
        os.name
            .strip_prefix("Microsoft ")
            .unwrap_or(&os.name)
            .to_owned()
    })
}

/// Such as "2 vCPUs · 4 GiB memory · 20 GiB disk · UEFI".
fn resources_text(draft: &Draft) -> String {
    let memory = gettext("{size} memory").replace("{size}", &format::bytes(draft.memory()));
    let disk = gettext("{size} disk").replace("{size}", &format::bytes(draft.disk_size()));
    devices::join(vec![
        Some(format::vcpus(draft.vcpus())),
        Some(memory),
        (draft.source == Source::Media).then_some(disk),
        Some(devices::firmware_name(draft.firmware())),
    ])
}

/// Only when it is another one, because that moves the cursor.
fn show_text(row: &adw::EntryRow, text: &str) {
    if row.text() != text {
        row.set_text(text);
    }
}

fn show_problem(row: &adw::EntryRow, icon: &gtk::Image, problem: Option<&str>) {
    icon.set_visible(problem.is_some());
    icon.set_tooltip_text(problem);
    let widget: &gtk::Widget = row.upcast_ref();
    widget.update_property(&[gtk::accessible::Property::Description(
        problem.unwrap_or_default(),
    )]);
    if problem.is_some() {
        row.add_css_class("error");
    } else {
        row.remove_css_class("error");
    }
}

/// Also shows or hides it.
fn show_row(row: &adw::ActionRow, subtitle: Option<&str>) {
    row.set_subtitle(subtitle.unwrap_or_default());
    row.set_visible(subtitle.is_some());
}

fn preset_id(preset: Preset) -> &'static str {
    match preset {
        Preset::Nat => "nat",
        Preset::Bridged => "bridged",
        Preset::HostOnly => "host-only",
        Preset::User => "user",
        Preset::Custom => "custom",
    }
}

/// User mode is for hosts without NAT, such as the VMs of a user.
fn presets_to_show(there: &[Preset]) -> impl Iterator<Item = Preset> {
    let has_nat = there.contains(&Preset::Nat);
    let fits = move |preset: &Preset| *preset != Preset::User || !has_nat;
    Preset::ALL.into_iter().filter(fits)
}

/// Puts the numbers on the slider in full steps.
fn on_step(value: f64) -> f64 {
    let step = (MEMORY_STEP / MIB) as f64;
    (value / step).round() * step
}

impl VcNewVmDialog {
    /// Runs `react` for the user, but not when `update` changes the widget.
    fn by_user(&self, react: impl Fn(&Self)) {
        if !self.imp().is_syncing.get() {
            react(self);
            self.update();
        }
    }

    pub(super) fn set_up(&self) {
        let imp = self.imp();
        let connection = self.connection();
        let place = match connection.short_uri() {
            short if short.is_empty() => connection.label(),
            short => format!("{} ({short})", connection.label()),
        };
        let place = gettext("on {host}").replace("{host}", &place);
        imp.window_title
            .set_subtitle(&format!("{place} · {}", connection.provider_name()));
        for page in 0..PAGES.len() {
            if page > 0 {
                let line = gtk::Box::builder()
                    .valign(gtk::Align::Center)
                    .css_classes(["wizard-line"])
                    .build();
                imp.steps.append(&line);
            }
            let step = gtk::Box::builder()
                .spacing(8)
                .css_classes(["wizard-step"])
                .build();
            let number = gtk::Label::builder().css_classes(["number"]).build();
            step.append(&number);
            step.append(&gtk::Label::new(Some(&page_name(page))));
            imp.steps.append(&step);
        }

        if !self.is_local() {
            imp.browse_button.set_label(&gettext("_Choose…"));
        }
        imp.pages.connect_visible_page_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                let page = PAGES[dialog.page()];
                Step::new("vm.new-page", N_("Go to a page of the wizard"))
                    .target(page)
                    .run(|| tracing::debug!(page, "page shown"));
                dialog.update();
            }
        ));
        imp.from_disk.connect_toggled(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.source_changed()
        ));
        imp.image_row.connect_changed(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.image_typed()
        ));
        self.set_up_memory();
        self.react_to_rows();
        self.update();
    }

    fn set_up_memory(&self) {
        let imp = self.imp();
        let spin = &imp.memory_spin;
        spin.connect_input(|spin| Some(parse_memory(&spin.text()).ok_or(())));
        spin.connect_output(|spin| {
            let text = memory_text(spin.adjustment().value() as u64);
            if spin.text() != text {
                spin.set_text(&text);
            }
            glib::Propagation::Stop
        });
        spin.connect_value_changed(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |spin| dialog.by_user(|dialog| {
                let memory = spin.value() as u64 * MIB;
                dialog.imp().draft.borrow_mut().set_memory(memory);
            })
        ));
        imp.memory_scale.connect_value_changed(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |scale| dialog.by_user(|dialog| {
                let memory = on_step(scale.value()).max(scale.adjustment().lower());
                let mut draft = dialog.imp().draft.borrow_mut();
                let max = draft.max_memory();
                draft.set_memory((memory as u64 * MIB).min(max));
            })
        ));
    }

    fn react_to_rows(&self) {
        let imp = self.imp();
        imp.os_choice.connect_selected_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |row| dialog.by_user(|dialog| {
                let imp = dialog.imp();
                let systems = Arc::clone(&imp.systems.borrow());
                // The first one is that nobody knows it.
                let chosen = (row.selected() as usize).checked_sub(1);
                let chosen = chosen.and_then(|index| systems.get(index)).cloned();
                imp.draft.borrow_mut().choose_os(chosen);
            })
        ));
        imp.name_row.connect_changed(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |row| dialog.by_user(|dialog| {
                dialog.imp().draft.borrow_mut().set_name(&row.text());
            })
        ));
        imp.vcpus_row.connect_value_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |row| dialog.by_user(|dialog| {
                let count = row.value() as u32;
                dialog.imp().draft.borrow_mut().set_vcpus(count);
            })
        ));
        imp.disk_row.connect_value_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |row| dialog.by_user(|dialog| {
                let size = row.value() as u64 * GIB;
                dialog.imp().draft.borrow_mut().set_disk_size(size);
            })
        ));
        imp.pool_row.connect_selected_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |row| dialog.by_user(|dialog| {
                let imp = dialog.imp();
                if let Some(name) = imp.pool_names.borrow().get(row.selected() as usize) {
                    imp.draft.borrow_mut().set_pool(name);
                }
            })
        ));
        imp.network_kind.connect_active_name_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |kind| dialog.by_user(|dialog| {
                let imp = dialog.imp();
                let name = kind.active_name();
                let mut presets = Preset::ALL.into_iter();
                let Some(preset) = presets.find(|it| Some(preset_id(*it)) == name.as_deref())
                else {
                    return;
                };
                imp.wants_custom.set(preset == Preset::Custom);
                let mut draft = imp.draft.borrow_mut();
                let first = preset.first(&draft.host);
                // Custom starts with what was there.
                if let (false, Some(first)) = (imp.wants_custom.get(), first) {
                    draft.set_network(first);
                }
            })
        ));
        imp.network_choice.connect_selected_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |row| dialog.by_user(|dialog| {
                let imp = dialog.imp();
                if let Some(source) = imp.networks.borrow().get(row.selected() as usize) {
                    imp.draft.borrow_mut().set_network(source.clone());
                }
            })
        ));
        imp.firmware_row.connect_selected_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |row| dialog.by_user(|dialog| {
                let imp = dialog.imp();
                if let Some(firmware) = imp.firmwares.borrow().get(row.selected() as usize) {
                    imp.draft.borrow_mut().set_firmware(*firmware);
                }
            })
        ));
        imp.customize_row.connect_active_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.update()
        ));
        imp.tpm_row.connect_active_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |row| dialog.by_user(|dialog| {
                dialog.imp().draft.borrow_mut().set_tpm(row.is_active());
            })
        ));
    }

    // Lists

    /// What the host has.
    pub(super) fn fill_lists(&self) {
        let imp = self.imp();
        imp.is_syncing.set(true);
        let draft = imp.draft.borrow();
        let pools = draft.pools();
        let pools: Vec<String> = pools.iter().map(|pool| pool.name.clone()).collect();
        set_strings(&imp.pool_row, &pools);
        imp.pool_names.replace(pools);

        let (choices, missing) = editor::firmware_choices(draft.host.capabilities.as_ref());
        let firmwares: Vec<Firmware> = choices.into_iter().flatten().collect();
        let names: Vec<_> = firmwares
            .iter()
            .map(|firmware| devices::firmware_name(*firmware))
            .collect();
        set_strings(&imp.firmware_row, &names);
        editor::grey_out(&imp.firmware_row, missing);
        imp.firmwares.replace(firmwares);

        imp.network_kind.remove_all();
        let presets = draft.presets();
        for preset in presets_to_show(&presets) {
            let is_there = presets.contains(&preset);
            let help = if is_there {
                preset.help()
            } else {
                gettext("This host has no such network")
            };
            let toggle = adw::Toggle::builder()
                .name(preset_id(preset))
                .label(preset.name())
                .tooltip(help)
                .enabled(is_there)
                .build();
            imp.network_kind.add(toggle);
        }
        let range = imp.memory_spin.adjustment();
        let max = (draft.max_memory() / MIB) as f64;
        let step = (MEMORY_STEP / MIB) as f64;
        range.configure(64.0, 64.0, max, step, step * 4.0, 0.0);
        let range = imp.memory_scale.adjustment();
        range.configure(64.0, 64.0, max, step, step * 4.0, 0.0);
        let max = f64::from(draft.max_vcpus());
        imp.vcpus_row.adjustment().set_upper(max);
        drop(draft);
        imp.is_syncing.set(false);
    }

    pub(super) fn fill_systems(&self) {
        let imp = self.imp();
        let systems = Arc::clone(&imp.systems.borrow());
        let names: Vec<String> = [os::unknown()]
            .into_iter()
            .chain(systems.iter().map(|os| os.name.clone()))
            .collect();
        imp.is_syncing.set(true);
        imp.os_choice
            .set_expression(Some(gtk::PropertyExpression::new(
                gtk::StringObject::static_type(),
                gtk::Expression::NONE,
                "string",
            )));
        set_strings(&imp.os_choice, &names);
        imp.is_syncing.set(false);
    }

    fn fill_networks(&self, preset: Preset) {
        let imp = self.imp();
        let draft = imp.draft.borrow();
        let sources = preset.sources(&draft.host);
        imp.network_choice
            .set_visible(sources.len() > 1 || preset == Preset::Custom);
        if *imp.networks.borrow() == sources {
            return;
        }
        let label = |source: &NicSource| editor::network_label(source, &draft.host);
        let labels: Vec<String> = sources.iter().map(label).collect();
        set_strings(&imp.network_choice, &labels);
        imp.networks.replace(sources);
    }

    // Showing

    /// Shows the draft, after any change.
    pub(super) fn update(&self) {
        let imp = self.imp();
        if imp.is_syncing.replace(true) {
            return;
        }
        self.update_header();
        self.update_source();
        self.update_os();
        self.update_resources();
        self.update_summary();
        imp.is_syncing.set(false);
    }

    fn update_header(&self) {
        let imp = self.imp();
        let current = self.page();
        imp.back_button.set_label(&if current == 0 {
            gettext("_Cancel")
        } else {
            gettext("_Back")
        });
        imp.next_button.set_label(&if self.is_last_page() {
            if imp.customize_row.is_active() {
                gettext("C_ustomize…")
            } else {
                gettext("_Create")
            }
        } else {
            gettext("_Next")
        });
        let is_working = imp.is_working.get();
        imp.working.set_visible(is_working);
        imp.back_button.set_sensitive(!is_working);
        imp.pages.set_sensitive(!is_working);
        let has_image = imp.draft.borrow().image().is_some();
        let has_name = imp.draft.borrow().name_problem().is_none();
        let can_go = has_image && imp.is_ready.get() && (has_name || current < 2);
        imp.next_button.set_sensitive(can_go && !is_working);

        // Every second child is a line.
        let mut child = imp.steps.first_child();
        for page in 0..PAGES.len() {
            let Some(step) = child else { break };
            let set = |class, is_on| {
                if is_on {
                    step.add_css_class(class);
                } else {
                    step.remove_css_class(class);
                }
            };
            set("current", page == current);
            set("done", page < current);
            if let Some(number) = step.first_child().and_downcast::<gtk::Label>() {
                let text = if page < current {
                    "✓".into()
                } else {
                    (page + 1).to_string()
                };
                number.set_label(&text);
            }
            child = step.next_sibling().and_then(|line| line.next_sibling());
        }
        let text = gettext("Step {n} of {count}: {page}")
            .replace("{n}", &(current + 1).to_string())
            .replace("{count}", &PAGES.len().to_string())
            .replace("{page}", &page_name(current));
        imp.narrow_step.set_label(&text);
    }

    fn update_source(&self) {
        let imp = self.imp();
        let draft = imp.draft.borrow();
        let is_media = draft.source == Source::Media;
        imp.image_row.set_title(&if is_media {
            gettext("ISO image")
        } else {
            gettext("Disk image")
        });
        let problem = imp.image_problem_text.borrow();
        show_problem(&imp.image_row, &imp.image_problem, problem.as_deref());
        imp.problem_row
            .set_title(problem.as_deref().unwrap_or_default());
        imp.problem_row.set_visible(problem.is_some());

        let is_checking = imp.is_checking.get();
        imp.detecting.set_visible(is_checking);
        imp.detected_tile.set_visible(!is_checking);
        imp.change_button.set_visible(!is_checking);
        let (title, subtitle) = self.detected_text(&draft);
        imp.detected_row.set_title(&title);
        imp.detected_row.set_subtitle(&subtitle);
        imp.detected_row
            .set_visible(problem.is_none() && (is_checking || draft.image().is_some()));
        let os = draft.os();
        imp.detected_tile
            .set_os(os.map(|os| os.id.as_str()), &short_name(os));

        let blocked = imp.blocked.borrow();
        let text = blocked.as_ref().map(|blocked| {
            let folders: Vec<_> = blocked
                .folders
                .iter()
                .map(|folder| folder.display().to_string())
                .collect();
            let text = if blocked.can_allow {
                gettext(
                    "It may not pass through {folders}. Giving access lets it do that, but not list what is in there.",
                )
            } else {
                gettext(
                    "It may not pass through {folders}. Move the image to the folder of a storage pool.",
                )
            };
            text.replace("{folders}", &folders.join(", "))
        });
        show_row(&imp.access_row, text.as_deref());
        let can_allow = blocked.as_ref().is_some_and(|blocked| blocked.can_allow);
        imp.access_button.set_visible(can_allow);

        let users = imp.users.borrow();
        let text = (!users.is_empty()).then(|| {
            gettext("{vms} has it as a disk. If both run at the same time, they destroy its data.")
                .replace("{vms}", &users.join(", "))
        });
        show_row(&imp.used_row, text.as_deref());
    }

    fn detected_text(&self, draft: &Draft) -> (String, String) {
        let recommended =
            || gettext("Recommended: {resources}").replace("{resources}", &resources_text(draft));
        if self.imp().is_checking.get() {
            return (gettext("Looking at the image…"), String::new());
        }
        if let Some(arch) = self.foreign_architecture(draft) {
            let text = gettext("It is for {arch} processors, and will not start on this host");
            let title = gettext("This Image Does Not Fit");
            return (title, text.replace("{arch}", &arch));
        }
        if draft.os().is_some() {
            let title = if draft.is_detected() {
                gettext("Detected: {os}")
            } else {
                gettext("Chosen: {os}")
            };
            return (
                title.replace("{os}", &short_name(draft.os())),
                recommended(),
            );
        }
        if draft.source == Source::Disk {
            let text = gettext("Choose what is installed on it for good defaults");
            return (gettext("The Image Is Ready"), text);
        }
        let text = if draft.detected.as_ref().is_some_and(|it| !it.is_bootable) {
            gettext("It does not look like an image that a computer can start from")
        } else {
            gettext("Choose it on the next page for good defaults")
        };
        (gettext("Operating System Not Recognized"), text)
    }

    /// If the medium is for another kind of computer.
    fn foreign_architecture(&self, draft: &Draft) -> Option<String> {
        let arch = draft.detected.as_ref()?.architecture.clone()?;
        let host = draft.host.capabilities.as_ref()?.architecture()?;
        let is_32_bit = arch.len() == 4 && arch.starts_with('i') && arch.ends_with("86");
        let fits = draft.source == Source::Disk
            || arch == host
            || arch == "all"
            || (is_32_bit && host == "x86_64");
        (!fits).then_some(arch)
    }

    /// The name of the image without its folder.
    fn file(draft: &Draft) -> String {
        let image = draft.image();
        image.map_or_else(String::new, |image| devices::source_name(&image.source))
    }

    fn update_os(&self) {
        let imp = self.imp();
        let draft = imp.draft.borrow();
        let os = draft.os();
        imp.os_tile
            .set_os(os.map(|os| os.id.as_str()), &short_name(os));
        imp.os_row.set_title(&short_name(os));
        let file = Self::file(&draft);
        let arch = draft
            .detected
            .as_ref()
            .and_then(|it| it.architecture.clone());
        let text = if draft.is_detected() {
            let text = gettext("Detected from {file} by libosinfo").replace("{file}", &file);
            devices::join(vec![Some(text), arch])
        } else if os.is_some() {
            gettext("Chosen by you for {file}").replace("{file}", &file)
        } else {
            gettext(
                "The virtual machine gets hardware that almost every system can use, which is slower. Choose the system below if it is in the list.",
            )
        };
        imp.os_row.set_subtitle(&text);
        let systems = imp.systems.borrow();
        let index = os.and_then(|os| systems.iter().position(|other| other.id == os.id));
        let index = index.map_or(0, |index| index as u32 + 1);
        if imp.os_choice.model().is_some() && imp.os_choice.selected() != index {
            imp.os_choice.set_selected(index);
        }
    }

    fn update_resources(&self) {
        let imp = self.imp();
        let draft = imp.draft.borrow();
        show_text(&imp.name_row, &draft.name());
        let problem = draft.name_problem();
        show_problem(&imp.name_row, &imp.name_problem, problem.as_deref());

        imp.vcpus_row.set_value(draft.vcpus().into());
        let threads = draft.host.cpu_threads.map(|threads| {
            gettextrs::ngettext("Host has {n} thread", "Host has {n} threads", threads)
                .replace("{n}", &threads.to_string())
        });
        imp.vcpus_row.set_subtitle(&threads.unwrap_or_default());

        let memory = (draft.memory() / MIB) as f64;
        imp.memory_spin.set_value(memory);
        imp.memory_scale.set_value(memory);
        let recommended = format::bytes(draft.recommended().memory);
        imp.memory_row.set_subtitle(&match draft.os() {
            Some(_) => gettext("Recommended for {os}: {size} or more")
                .replace("{os}", &short_name(draft.os()))
                .replace("{size}", &recommended),
            None => String::new(),
        });

        let is_new = draft.source == Source::Media;
        imp.disk_row.set_visible(is_new);
        imp.pool_row.set_visible(is_new);
        imp.existing_row.set_visible(!is_new);
        if let Some(image) = draft.image() {
            let text = format!("{} · {}", image_text(&image.source), image.format);
            imp.existing_row.set_subtitle(&text);
        }
        let size = draft.disk_size();
        imp.disk_row.set_value((size / GIB) as f64);
        let pool = draft.pool();
        let free = pool.and_then(|pool| pool.available);
        let is_too_big = free.is_some_and(|free| size > free);
        imp.disk_row.set_subtitle(&if is_too_big {
            gettext("More than what is free. The virtual machine pauses when the host runs out of space.")
        } else {
            gettext("New {format} image, which only takes up what the guest uses")
                .replace("{format}", draft.defaults.format.as_str())
        });
        let names = imp.pool_names.borrow();
        if let Some(pool) = pool
            && let Some(index) = names.iter().position(|name| *name == pool.name)
        {
            imp.pool_row.set_selected(index as u32);
        }
        imp.pool_row.set_subtitle(&if draft.is_pool_planned() {
            let path = pool.map(|pool| pool.path.clone());
            gettext("New, in {folder}").replace("{folder}", &path.unwrap_or_default())
        } else if let Some(free) = free {
            gettext("{size} free").replace("{size}", &format::bytes(free))
        } else if pool.is_none() {
            gettext("This host has none that is running")
        } else {
            String::new()
        });

        let stopped = draft.network().and_then(|source| match source {
            NicSource::Network(name) => {
                let mut networks = draft.host.networks.iter();
                networks.find(|it| it.name == name && !it.active)
            }
            _ => None,
        });
        imp.network_row.set_subtitle(&if stopped.is_some() {
            gettext("It is off. Starting the new VM turns it on.")
        } else {
            String::new()
        });

        let preset = match draft.network() {
            Some(_) if imp.wants_custom.get() => Some(Preset::Custom),
            Some(source) => Some(Preset::of(&source, &draft.host)),
            None => None,
        };
        // Not every network has a toggle, and there are none before the host is
        // read.
        let has_toggle = |preset| imp.network_kind.toggle_by_name(preset_id(preset)).is_some();
        let preset = preset.map(|preset| match has_toggle(preset) {
            true => preset,
            false => Preset::Custom,
        });
        if let Some(preset) = preset.filter(|preset| has_toggle(*preset)) {
            imp.network_kind.set_active_name(Some(preset_id(preset)));
            self.fill_networks(preset);
            let network = draft.network();
            let networks = imp.networks.borrow();
            if let Some(index) = networks
                .iter()
                .position(|other| Some(other) == network.as_ref())
            {
                imp.network_choice.set_selected(index as u32);
            }
        } else {
            imp.network_choice.set_visible(false);
        }

        let firmware = draft.firmware();
        let firmwares = imp.firmwares.borrow();
        if let Some(index) = firmwares.iter().position(|other| *other == firmware) {
            imp.firmware_row.set_selected(index as u32);
        }
        let needs_secure_boot =
            draft.is_windows_11() && firmware != (Firmware::Uefi { secure_boot: true });
        imp.firmware_row.set_subtitle(&if needs_secure_boot {
            gettext("Windows 11 only installs with UEFI and Secure Boot")
        } else {
            editor::firmware_about(firmware)
        });
        let can_have_tpm = draft.can_have_tpm();
        imp.tpm_row.set_sensitive(can_have_tpm);
        imp.tpm_row.set_active(draft.tpm());
        imp.tpm_row
            .set_subtitle(&match (can_have_tpm, draft.is_windows_11()) {
                (true, true) => gettext("Required by Windows 11"),
                (true, false) => gettext("Keeps the keys of encrypted disks"),
                (false, true) => gettext(
                    "Required by Windows 11, but the host can't do it. Install the package “swtpm” on it.",
                ),
                (false, false) => {
                    gettext("The host can't do it. Install the package “swtpm” on it.")
                }
            });
    }

    fn update_summary(&self) {
        let imp = self.imp();
        let draft = imp.draft.borrow();
        let os = draft.os();
        imp.ready_tile
            .set_os(os.map(|os| os.id.as_str()), &short_name(os));
        let title = gettext("Ready to create {vm}").replace("{vm}", draft.name().trim());
        imp.ready_row.set_title(&title);
        let name = gettext("Internal name: {name}").replace("{name}", &draft.internal_name());
        imp.ready_row.set_subtitle(&name);
        imp.sum_os.set_subtitle(&short_name(os));
        let is_new = draft.source == Source::Media;
        imp.sum_source.set_title(&if is_new {
            gettext("Install from")
        } else {
            gettext("Starts from")
        });
        let path = draft.image().map(|image| image_text(&image.source));
        imp.sum_source.set_subtitle(&path.unwrap_or_default());

        imp.sum_hardware.set_subtitle(&format!(
            "{} · {}",
            format::vcpus(draft.vcpus()),
            format::bytes(draft.memory())
        ));
        imp.sum_disk.set_subtitle(&match (is_new, draft.pool()) {
            (true, Some(pool)) => gettext("{size} {format} image in the storage pool “{pool}”")
                .replace("{size}", &format::bytes(draft.disk_size()))
                .replace("{format}", draft.defaults.format.as_str())
                .replace("{pool}", &pool.name),
            (true, None) => gettext("This host has no running storage pool"),
            (false, _) => draft
                .image()
                .map(|image| format!("{} · {}", Self::file(&draft), image.format))
                .unwrap_or_default(),
        });
        imp.sum_firmware.set_subtitle(&devices::join(vec![
            Some(devices::firmware_name(draft.firmware())),
            draft.tpm().then(|| "TPM 2.0".into()),
        ]));
        imp.sum_network.set_subtitle(&draft.network().map_or_else(
            || gettext("None"),
            |source| editor::network_label(&source, &draft.host),
        ));
        let has_spice = draft
            .host
            .capabilities
            .as_ref()
            .is_some_and(|host| host.graphics_types().contains(&"spice"));
        imp.sum_display
            .set_subtitle(if has_spice { "SPICE" } else { "VNC" });
    }
}

fn set_strings(row: &adw::ComboRow, texts: &[String]) {
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&texts)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_read_as_it_is_written() {
        for (mib, text) in [
            (64, "64 MiB"),
            (512, "512 MiB"),
            (1024, "1 GiB"),
            (1280, "1280 MiB"),
            (4608, "4.5 GiB"),
            (65536, "64 GiB"),
        ] {
            assert_eq!(memory_text(mib), text);
            assert_eq!(parse_memory(text), Some(mib as f64));
        }
        assert_eq!(parse_memory("8"), Some(8192.0));
        assert_eq!(parse_memory("1,5 gb"), Some(1536.0));
        assert_eq!(parse_memory("lots"), None);
        assert_eq!(parse_memory("3 TiB"), None);
    }
}
