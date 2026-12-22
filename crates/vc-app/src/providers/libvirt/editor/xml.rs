// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Connects the XML view with the edit.

use std::time::Duration;

use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_xml::{DeviceRef, DomainDef, Element};

use super::{Page, VcHardwareEditor, follow, running_settings};
use crate::widgets::{XmlStatus, check_schema};

const SCHEMA: &str = "domain.rng";

impl VcHardwareEditor {
    /// The XML for the current page: the device, or else the whole VM.
    fn xml_text(&self) -> String {
        let page = self.page();
        self.read(|edit| page_xml(&edit.definition, &page))
            .unwrap_or_default()
    }

    pub(super) fn show_xml(&self) {
        let imp = self.imp();
        if !imp.xml_is_broken.get() {
            imp.xml_view.set_text(&self.xml_text());
            self.check_xml();
        }
        self.update_xml_diff();
    }

    pub(super) fn xml_edited(&self, text: &str) {
        let result = match self.page() {
            Page::Device(place) => Element::parse(text)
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
            _ => DomainDef::parse(text)
                .map_err(|error| error.to_string())
                .map(|domain| {
                    self.set_xml(|| self.change(|edit| edit.definition = domain));
                }),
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

    fn set_xml(&self, change: impl FnOnce()) {
        self.imp().xml_is_broken.set(false);
        change();
    }

    /// Asks libvirt's schema about the whole definition, because some parts
    /// only make sense together.
    fn check_xml(&self) {
        let imp = self.imp();
        let check = imp.xml_check.get() + 1;
        imp.xml_check.set(check);
        imp.xml_view.set_status(&XmlStatus::Checking);
        glib::spawn_future_local(glib::clone!(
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
                match self.page() {
                    Page::Device(place) => follow(&place, &edit.definition, &running)
                        .map(|place| device_xml(&running, &place))
                        .unwrap_or_default(),
                    page => page_xml(&running, &page),
                }
            })
        };
        view.set_diff(&old.unwrap_or_default(), &self.xml_text());
    }
}

fn device_xml(domain: &DomainDef, place: &DeviceRef) -> String {
    let device = domain.device(place);
    device.map(Element::to_pretty_string).unwrap_or_default()
}

fn page_xml(domain: &DomainDef, page: &Page) -> String {
    match page {
        Page::Device(place) => device_xml(domain, place),
        _ => domain.xml(),
    }
}
