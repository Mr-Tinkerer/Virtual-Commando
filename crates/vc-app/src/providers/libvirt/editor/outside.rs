// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Shows what another program changed, such as `virsh edit`. It gets a dot that
//! goes away once the user has looked. For what changed only in the running VM,
//! as `virsh domif-setlink` does it, the rows have the values that it runs with.

use std::cell::RefCell;
use std::collections::HashMap;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::{VmId, VmSummary};
use virtual_commando_libvirt::{DomainEdit, DomainState, LibvirtConnection};
use virtual_commando_xml::{Change, DomainDef, Item};

use super::form::Key;
use super::{Mark, Page, VcHardwareEditor, changes, follow, list_items};

/// The changes that still have a dot.
#[derive(Default)]
pub struct Outside {
    /// Those of the pages that were not opened yet.
    pub elsewhere: RefCell<Changes>,
    /// Those that were new when the current page was opened.
    pub on_page: RefCell<Changes>,
    page: RefCell<Option<Page>>,
    /// The titles of the devices that are gone, for their page has gone too.
    removed: RefCell<Vec<String>>,
}

#[derive(Default)]
pub struct Changes {
    /// Only in the running VM.
    live: Vec<Change>,
    /// In the saved settings.
    saved: Vec<Change>,
}

impl Changes {
    /// `waits` is whether the running VM does not have the saved value.
    pub fn mark(&self, has: impl Fn(&[Change]) -> bool, waits: bool) -> Option<Mark> {
        if has(&self.live) {
            Some(Mark::OutsideLive)
        } else if has(&self.saved) {
            let mark = if waits {
                Mark::OutsideWaits
            } else {
                Mark::Outside
            };
            Some(mark)
        } else {
            None
        }
    }
}

/// Like `is_on_page`, but devices that are gone are on the first page.
pub fn is_here(change: &Change, page: &Page, definition: &DomainDef) -> bool {
    match (&change.item, page) {
        (Item::Device { new: None, .. }, page) => *page == Page::Overview,
        _ => changes::is_on_page(change, page, definition),
    }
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

/// Whether the editor of `vm` would have a dot for something that another
/// program changed.
pub fn has_outside_changes(vm: &VmSummary) -> bool {
    let Some(state) = vm.data.get::<DomainState>() else {
        return false;
    };
    // Mostly there is nothing, and this is asked often.
    if state.outside.is_empty() && (state.known.is_none() || state.known == state.inactive) {
        return false;
    }
    let Some(edit) = DomainEdit::of(state) else {
        return false;
    };
    let pages = list_items(&edit.definition);
    let has_page = |change: &Change| {
        let mut pages = pages.iter();
        pages.any(|(page, _)| is_here(change, page, &edit.definition))
    };
    let is_seen = |change: &Change| {
        SEEN.with_borrow(|seen| {
            let seen = seen.get(&vm.id).filter(|seen| seen.run == vm.run);
            seen.is_some_and(|seen| seen.changes.contains(&without_place(change)))
        })
    };
    let mut live = edit.outside_changes().into_iter();
    let mut saved = edit.saved_outside().into_iter();
    live.any(|change| !is_seen(&change) && has_page(&change))
        || saved.any(|(_, here)| has_page(&here))
}

impl VcHardwareEditor {
    /// The user has looked at the changes on the current page.
    pub fn look_at_page(&self) {
        let outside = &self.imp().outside;
        let page = self.page();
        let read = |edit: &DomainEdit| {
            let live = edit.outside_changes().into_iter();
            // What to remember, whether it is saved, and what to show.
            let live = live.map(|change| (without_place(&change), false, change));
            let saved = edit.saved_outside().into_iter();
            let saved = saved.map(|(change, here)| (change, true, here));
            let all: Vec<_> = live.chain(saved).collect();
            (all, edit.definition.clone(), edit.known().cloned())
        };
        let Some((all, definition, known)) = self.read(read) else {
            return;
        };
        let id = self.vm().id();
        let run = self.vm().with(|vm| vm.run.clone());
        let is_here = |change: &Change| is_here(change, &page, &definition);
        let mut has_looked = false;
        let new: Vec<_> = SEEN.with_borrow_mut(|seen| {
            let seen = seen.entry(id.clone()).or_default();
            if seen.run != run {
                *seen = Seen::default();
                seen.run = run;
            }
            // Something that is back to normal counts as new when it is
            // changed again.
            seen.changes
                .retain(|change| all.iter().any(|(other, ..)| other == change));
            let new = all.into_iter();
            let new: Vec<_> = new
                .filter(|(change, ..)| !seen.changes.contains(change))
                .collect();
            let here = new.iter().filter(|(.., here)| is_here(here));
            let count = seen.changes.len();
            seen.changes.extend(here.map(|(change, ..)| change.clone()));
            has_looked = seen.changes.len() != count;
            new
        });

        if outside.page.replace(Some(page.clone())).as_ref() != Some(&page) {
            outside.on_page.take();
            outside.removed.take();
        }
        let titles = known.as_ref().map(list_items).unwrap_or_default();
        let mut elsewhere = Changes::default();
        let mut on_page = outside.on_page.borrow_mut();
        let mut seen = Vec::new();
        for (change, is_saved, shown) in new {
            let target = if is_here(&shown) {
                if is_saved {
                    seen.push(change);
                }
                if let Item::Device { old, new: None } = &shown.item {
                    let old = old.clone().map(Page::Device);
                    let title = titles.iter().find(|(page, _)| Some(page) == old.as_ref());
                    let title = title.map(|(_, description)| description.title.clone());
                    outside.removed.borrow_mut().extend(title);
                }
                &mut *on_page
            } else {
                &mut elsewhere
            };
            if is_saved {
                target.saved.push(shown);
            } else {
                target.live.push(shown);
            }
        }
        drop(on_page);
        if has_looked {
            self.vm().emit_by_name::<()>("outside-seen", &[]);
        }
        outside.elsewhere.replace(elsewhere);
        if !seen.is_empty() {
            // It stays known after the app was closed.
            let _ = self.libvirt(|libvirt| libvirt.saw_outside(&id, seen));
        }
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
        let on_page = &mut *on_page;
        let mut is_same = true;
        for changes in [&mut on_page.live, &mut on_page.saved] {
            let count = changes.len();
            changes.retain(|change| !key.is_in(std::slice::from_ref(change), &definition));
            is_same &= changes.len() == count;
        }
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
        let outside = &self.imp().outside;
        let Page::Device(device) = page else {
            let removed = outside.removed.borrow();
            let text = gettext("Another program removed: {devices}");
            return (*page == Page::Overview && !removed.is_empty())
                .then(|| text.replace("{devices}", &removed.join(", ")));
        };
        let is_it = |change: &Change| matches!(&change.item, Item::Device { old: None, new } if new.as_ref() == Some(device));
        if outside.on_page.borrow().saved.iter().any(is_it) {
            return Some(gettext("Another program added this device."));
        }
        self.read(|edit| {
            let changes = edit.outside_changes();
            changes.iter().any(is_it).then(|| {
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
