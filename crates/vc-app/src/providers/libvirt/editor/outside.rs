// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Shows what another program changed only in the running VM, such as
//! `virsh domif-setlink`. The rows have the values that the VM runs with, and
//! a dot that goes away once the user has looked.

use std::cell::RefCell;
use std::collections::HashMap;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::VmId;
use virtual_commando_libvirt::LibvirtConnection;
use virtual_commando_xml::{Change, Item};

use super::form::Key;
use super::{Page, VcHardwareEditor, changes, follow};

/// The changes that still have a dot.
#[derive(Default)]
pub struct Outside {
    /// Those of the pages that were not opened yet.
    pub elsewhere: RefCell<Vec<Change>>,
    /// Those that were new when the current page was opened.
    pub on_page: RefCell<Vec<Change>>,
    page: RefCell<Option<Page>>,
}

/// What the user has looked at, of one run of a VM.
#[derive(Default)]
struct Seen {
    run: Option<String>,
    changes: Vec<Change>,
}

thread_local! {
    /// Until the app closes, so that a dot stays away when the settings are
    /// opened again.
    static SEEN: RefCell<HashMap<VmId, Seen>> = RefCell::default();
}

/// `change` without the new place of a device, which moves while the user
/// changes something.
fn without_place(change: &Change) -> Change {
    let item = match &change.item {
        Item::Device { old, new } => Item::Device {
            old: old.clone(),
            new: new.clone().filter(|_| old.is_none()),
        },
        item => item.clone(),
    };
    let values = change.values.clone();
    Change { item, values }
}

impl VcHardwareEditor {
    /// The user has looked at the changes on the current page.
    pub fn look_at_page(&self) {
        let imp = self.imp();
        let page = self.page();
        let Some((all, definition)) =
            self.read(|edit| (edit.outside_changes(), edit.definition.clone()))
        else {
            return;
        };
        let run = self.vm().with(|vm| vm.run.clone());
        let new: Vec<_> = SEEN.with_borrow_mut(|seen| {
            let seen = seen.entry(self.vm().id()).or_default();
            if seen.run != run {
                *seen = Seen::default();
                seen.run = run;
            }
            // Something that is back to normal counts as new when it is
            // changed again.
            let now: Vec<_> = all.iter().map(without_place).collect();
            seen.changes.retain(|change| now.contains(change));
            let new = all.into_iter().filter(|change| {
                let change = without_place(change);
                !seen.changes.contains(&change)
            });
            let new: Vec<_> = new.collect();
            let here = new
                .iter()
                .filter(|change| changes::is_on_page(change, &page, &definition));
            seen.changes.extend(here.map(without_place));
            new
        });
        let (here, elsewhere): (Vec<_>, Vec<_>) = new
            .into_iter()
            .partition(|change| changes::is_on_page(change, &page, &definition));
        imp.outside.elsewhere.replace(elsewhere);
        let mut on_page = imp.outside.on_page.borrow_mut();
        if imp.outside.page.replace(Some(page.clone())).as_ref() != Some(&page) {
            on_page.clear();
        }
        on_page.extend(here);
    }

    /// The user clicked on the row of `key`.
    pub fn forget_outside(&self, key: &Key) {
        let Some(definition) = self.read(|edit| edit.definition.clone()) else {
            return;
        };
        let key = match key {
            Key::Vcpus => &Key::Setting("vcpu", &[""]),
            key => key,
        };
        let mut on_page = self.imp().outside.on_page.borrow_mut();
        let count = on_page.len();
        on_page.retain(|change| !key.is_in(std::slice::from_ref(change), &definition));
        let is_same = on_page.len() == count;
        drop(on_page);
        if is_same {
            return;
        }
        // Not now, because the row still gets the click.
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move || {
                let form = editor.imp().current_form.borrow().clone();
                if let Some(form) = form {
                    form.sync(&editor);
                }
            }
        ));
    }

    /// What to say about a device that another program added or removed.
    pub fn outside_device(&self, page: &Page) -> Option<String> {
        let Page::Device(device) = page else {
            return None;
        };
        self.read(|edit| {
            let changes = edit.outside_changes();
            let mut changes = changes.iter().filter(|change| change.is_added_device());
            let is_it = |change: &Change| matches!(&change.item, Item::Device { new, .. } if new.as_ref() == Some(device));
            changes.any(is_it).then(|| {
                if follow(device, &edit.definition, edit.saved()).is_some() {
                    gettext("Another program took this device out of the running virtual machine. It is back the next time the virtual machine starts.")
                } else {
                    gettext("Another program added this device to the running virtual machine. It is gone after the virtual machine shuts down.")
                }
            })
        })
        .flatten()
    }

    /// Reads the VM again now, and when the user comes back from another
    /// window, such as a terminal. libvirt has no event for every change.
    pub fn refresh_when_used(&self, parent: &gtk::Widget) {
        let refresh = |editor: &Self| {
            let id = editor.vm().id();
            if let Err(error) = editor.libvirt(|libvirt: &LibvirtConnection| libvirt.refresh(&id)) {
                tracing::debug!("Could not read the VM again: {error}");
            }
        };
        refresh(self);
        if let Some(window) = parent.root().and_downcast::<gtk::Window>() {
            window.connect_closure(
                "notify::is-active",
                false,
                glib::closure_local!(
                    #[watch(rename_to = editor)]
                    self,
                    move |window: gtk::Window, _: glib::ParamSpec| {
                        if window.is_active() {
                            refresh(editor);
                        }
                    }
                ),
            );
        }
    }
}
