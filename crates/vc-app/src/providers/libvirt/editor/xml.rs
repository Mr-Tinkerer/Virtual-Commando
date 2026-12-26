// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Connects the XML view with the edit.

use std::time::Duration;

use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_xml::{DeviceRef, DomainDef, Element, SectionError};

use super::{Page, VcHardwareEditor, follow, running_settings};
use crate::logging::steps;
use crate::widgets::{XmlStatus, check_schema};

const SCHEMA: &str = "domain.rng";

impl VcHardwareEditor {
    /// What the XML view shows of the current page.
    fn xml_part(&self) -> Part {
        if !self.imp().xml_view.wants_section() {
            return Part::All;
        }
        self.section()
    }

    /// The part of the XML that belongs to the current page.
    fn section(&self) -> Part {
        match self.page() {
            Page::Device(place) => Part::Device(place),
            Page::Overview => {
                Part::Named(&["name", "uuid", "title", "description", "metadata", "os"])
            }
            Page::Cpu => Part::Named(&["vcpu", "vcpus", "cputune", "cpu"]),
            Page::Memory => Part::Named(&[
                "maxMemory",
                "memory",
                "currentMemory",
                "memoryBacking",
                "memtune",
            ]),
            Page::Boot => Part::Boot,
        }
    }

    fn xml_text(&self) -> String {
        let part = self.xml_part();
        self.read(|edit| part.xml(&edit.definition))
            .unwrap_or_default()
    }

    /// Whether the user can switch between the section and the whole file.
    pub(super) fn update_xml_scope(&self) {
        let imp = self.imp();
        // Another part would lose what is wrong in this one.
        let can_change = !imp.xml_is_broken.get();
        imp.xml_view.set_can_change_scope(can_change);
    }

    pub(super) fn show_xml(&self) {
        let imp = self.imp();
        if !imp.xml_is_broken.get() {
            let text = self.xml_text();
            imp.xml_view.set_text(&text);
            if self.xml_part() == Part::All
                && let Some(line) = self.section().line_in(&text)
            {
                imp.xml_view.go_to_line(line);
            }
            self.check_xml();
        }
        self.update_xml_scope();
        self.update_xml_diff();
    }

    pub(super) fn xml_edited(&self, text: &str) {
        let result = match self.xml_part() {
            Part::Device(place) => Element::parse(text)
                .map_err(|error| error.to_string())
                .and_then(|device| {
                    if device.name() == place.tag {
                        Ok(device)
                    } else {
                        let text = gettext("This has to stay a <{tag}> element");
                        Err(text.replace("{tag}", &place.tag))
                    }
                })
                .map(|device| {
                    self.set_xml(|| {
                        self.change(|edit| edit.definition.replace_device(&place, device));
                    });
                }),
            Part::Named(names) => {
                self.set_section_xml(|definition| definition.set_section(names, text))
            }
            Part::Boot => self.set_section_xml(|definition| definition.set_boot_section(text)),
            Part::All => DomainDef::parse(text)
                .map_err(|error| error.to_string())
                .map(|new| self.set_xml(|| self.change(|edit| edit.definition = new))),
        };
        if let Err(error) = result {
            let imp = self.imp();
            imp.xml_is_broken.set(true);
            // A check that still runs is about older text.
            imp.xml_check.set(imp.xml_check.get() + 1);
            imp.xml_view.set_status(&XmlStatus::Broken(error));
            self.update_buttons();
        } else {
            self.check_xml();
        }
    }

    fn set_section_xml(
        &self,
        set: impl FnOnce(&mut DomainDef) -> Result<(), SectionError>,
    ) -> Result<(), String> {
        let Some(mut new) = self.read(|edit| edit.definition.clone()) else {
            return Ok(());
        };
        set(&mut new).map_err(|error| match error {
            SectionError::Invalid(error) => error.to_string(),
            SectionError::Stranger(tag) => gettext("<{tag}> does not belong to this section. Switch to the whole file to change it.")
                .replace("{tag}", &tag),
            SectionError::OtherDevices => gettext("Devices cannot be added, removed or moved here. Switch to the whole file for that."),
        })?;
        self.set_xml(|| self.change(|edit| edit.definition = new));
        Ok(())
    }

    fn set_xml(&self, change: impl FnOnce()) {
        let was_broken = self.imp().xml_is_broken.replace(false);
        change();
        if was_broken {
            // It may have missed a renaming. This can change the text, so it
            // waits until the current event is over.
            glib::idle_add_local_once(glib::clone!(
                #[weak(rename_to = editor)]
                self,
                move || {
                    editor.follow_rename();
                }
            ));
        }
    }

    /// Asks libvirt's schema about the whole definition, because some parts
    /// only make sense together.
    fn check_xml(&self) {
        let imp = self.imp();
        let check = imp.xml_check.get() + 1;
        imp.xml_check.set(check);
        imp.xml_view.set_status(&XmlStatus::Checking);
        steps::spawn(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            async move {
                // While the user types, only the last one counts.
                glib::timeout_future(Duration::from_millis(300)).await;
                let is_current = || editor.imp().xml_check.get() == check;
                if !is_current() {
                    return;
                }
                let text = editor.read(|edit| edit.definition.xml());
                let status = check_schema(SCHEMA, text.unwrap_or_default()).await;
                if is_current() {
                    editor.imp().xml_view.set_status(&status);
                }
            }
        ));
    }

    pub(super) fn update_xml_diff(&self) {
        let view = &self.imp().xml_view;
        if !view.shows_diff() {
            return;
        }
        let old = {
            let state = self.imp().state.borrow();
            self.read(|edit| {
                let running = running_settings(edit, state.as_ref());
                match self.xml_part() {
                    Part::Device(place) => follow(&place, &edit.definition, &running)
                        .map(|place| Part::Device(place).xml(&running))
                        .unwrap_or_default(),
                    part => part.xml(&running),
                }
            })
        };
        view.set_diff(&old.unwrap_or_default(), &self.xml_text());
    }
}

/// What the XML view shows.
#[derive(PartialEq)]
enum Part {
    All,
    Device(DeviceRef),
    /// The elements of the domain with these names.
    Named(&'static [&'static str]),
    /// `os` and the devices that it can start from.
    Boot,
}

impl Part {
    fn xml(&self, domain: &DomainDef) -> String {
        match self {
            Self::All => domain.xml(),
            Self::Device(place) => {
                let device = domain.device(place);
                device.map(Element::to_pretty_string).unwrap_or_default()
            }
            Self::Named(names) => domain.section(names),
            Self::Boot => domain.boot_section(),
        }
    }

    /// Where it starts in the XML of the whole VM. That is only for scrolling,
    /// so it goes by the indentation that libvirt always has.
    fn line_in(&self, xml: &str) -> Option<i32> {
        let starts = |line: &str, indent: &str, tag: &str| {
            line.strip_prefix(indent)
                .and_then(|line| line.strip_prefix('<'))
                .and_then(|line| line.strip_prefix(tag))
                .is_some_and(|rest| rest.starts_with([' ', '>', '/']))
        };
        let mut lines = xml.lines();
        let line = match self {
            Self::All => None,
            Self::Device(place) => lines
                .enumerate()
                .filter(|(_, line)| starts(line, "    ", &place.tag))
                .nth(place.index)
                .map(|(number, _)| number),
            Self::Boot => lines.position(|line| starts(line, "  ", "os")),
            Self::Named(names) => {
                lines.position(|line| names.iter().any(|name| starts(line, "  ", name)))
            }
        };
        line.and_then(|line| i32::try_from(line).ok())
    }
}
