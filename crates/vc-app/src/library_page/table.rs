// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The VMs as a table with columns to sort by.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gettextrs::gettext;
use gtk::{gio, glib, prelude::*};

use crate::format;
use crate::library::{VcVm, items, sort_key};
use crate::widgets::{VcOsTile, set_status_class, while_mapped};

/// How often to read the IP addresses of all VMs.
const ADDRESS_INTERVAL: Duration = Duration::from_secs(15);

pub fn set_up(table: &gtk::ColumnView, vms: &gio::ListStore) {
    let name = column(
        gettext("Name"),
        |cell, vm| {
            let tile = VcOsTile::default();
            tile.set_vm(vm);
            cell.append(&tile);
            let name = text(&vm.display_name());
            name.set_width_chars(14);
            cell.append(&name);
        },
        |a, b| compare_text(&a.display_name(), &b.display_name()),
    );
    name.set_expand(true);
    table.append_column(&name);
    table.append_column(&column(
        gettext("State"),
        |cell, vm| {
            if vm.busy().is_some() {
                cell.append(&adw::Spinner::new());
            } else {
                let dot = gtk::Box::builder()
                    .valign(gtk::Align::Center)
                    .css_classes(["status-dot"])
                    .build();
                set_status_class(&dot, vm.status());
                cell.append(&dot);
            }
            let status = text(&vm.status_text());
            status.set_ellipsize(gtk::pango::EllipsizeMode::None);
            cell.append(&status);
        },
        |a, b| a.status().cmp(&b.status()),
    ));
    table.append_column(&column(
        gettext("Operating System"),
        |cell, vm| cell.append(&text(&vm.os_name())),
        |a, b| compare_text(&a.os_name(), &b.os_name()),
    ));
    table.append_column(&column(
        gettext("vCPUs"),
        |cell, vm| {
            let vcpus = vm.with(|vm| vm.vcpus);
            cell.append(&text(&vcpus.map(|n| n.to_string()).unwrap_or_default()));
        },
        |a, b| a.with(|vm| vm.vcpus).cmp(&b.with(|vm| vm.vcpus)),
    ));
    table.append_column(&column(
        gettext("Memory"),
        |cell, vm| {
            let memory = vm.with(|vm| vm.memory);
            cell.append(&text(&memory.map(format::bytes).unwrap_or_default()));
        },
        |a, b| a.with(|vm| vm.memory).cmp(&b.with(|vm| vm.memory)),
    ));

    let address = |vm: &VcVm| vm.addresses().map(|known| known.addresses[0]);
    table.append_column(&column(
        gettext("IP Address"),
        move |cell, vm| {
            let address = address(vm).map(|address| address.to_string());
            cell.append(&text(&address.unwrap_or_default()));
        },
        move |a, b| address(a).cmp(&address(b)),
    ));
    while_mapped(
        table,
        ADDRESS_INTERVAL,
        glib::clone!(
            #[strong]
            vms,
            move |_| {
                for vm in items::<VcVm>(&vms) {
                    vm.read_addresses();
                }
            }
        ),
    );

    let sorted = gtk::SortListModel::new(Some(vms.clone()), table.sorter());
    table.set_model(Some(&gtk::NoSelection::new(Some(sorted))));
    keep_sorted(table, vms);
}

/// A sort model does not see that a VM in it changed, so this tells it. Rows
/// that are in the right place already stay as they are.
fn keep_sorted(table: &gtk::ColumnView, vms: &gio::ListStore) {
    let is_queued = Rc::new(Cell::new(false));
    // Many VMs can change at once.
    let queue = move |table: &gtk::ColumnView| {
        if is_queued.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak]
            table,
            #[strong]
            is_queued,
            async move {
                is_queued.set(false);
                if let Some(sorter) = table.sorter() {
                    sorter.changed(gtk::SorterChange::Different);
                }
            }
        ));
    };
    // One for each VM in `vms`, in the same order.
    let handlers = RefCell::new(Vec::new());
    vms.connect_items_changed(glib::clone!(
        #[weak]
        table,
        move |vms, position, removed, added| {
            let new = (position..position + added).map(|index| {
                let vm = vms.item(index).and_downcast::<VcVm>().expect("a VM");
                let queue = queue.clone();
                // Gone with the table, because the VM can live longer.
                let changed = glib::closure_local!(
                    #[watch]
                    table,
                    move |_: VcVm| queue(table)
                );
                let handler = vm.connect_closure("changed", false, changed);
                (vm, handler)
            });
            let old = position as usize..(position + removed) as usize;
            for (vm, handler) in handlers.borrow_mut().splice(old, new) {
                vm.disconnect(handler);
            }
        }
    ));
}

fn text(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .xalign(0.0)
        .build()
}

fn compare_text(a: &str, b: &str) -> Ordering {
    sort_key(a).cmp(&sort_key(b))
}

/// `fill` puts widgets into an empty cell, and runs again when the VM changes.
fn column(
    title: String,
    fill: impl Fn(&gtk::Box, &VcVm) + 'static,
    compare: impl Fn(&VcVm, &VcVm) -> Ordering + 'static,
) -> gtk::ColumnViewColumn {
    let fill = Rc::new(fill);
    let handlers = Rc::new(RefCell::new(HashMap::new()));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(glib::clone!(
        #[strong]
        handlers,
        move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            let vm = item.item().and_downcast::<VcVm>().expect("a VM");
            let update = glib::clone!(
                #[weak]
                item,
                #[strong]
                fill,
                move |vm: &VcVm| {
                    let cell = gtk::Box::builder().spacing(8).build();
                    fill(&cell, vm);
                    item.set_child(Some(&cell));
                }
            );
            update(&vm);
            let changed = glib::closure_local!(move |vm: VcVm| update(&vm));
            let handler = vm.connect_closure("changed", false, changed);
            handlers.borrow_mut().insert(item.clone(), (vm, handler));
        }
    ));
    factory.connect_unbind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
        if let Some((vm, handler)) = handlers.borrow_mut().remove(item) {
            vm.disconnect(handler);
        }
        item.set_child(gtk::Widget::NONE);
    });
    let sorter = gtk::CustomSorter::new(move |a, b| {
        let a = a.downcast_ref::<VcVm>().expect("a VM");
        let b = b.downcast_ref::<VcVm>().expect("a VM");
        compare(a, b).into()
    });
    let column = gtk::ColumnViewColumn::new(Some(&title), Some(factory));
    column.set_sorter(Some(&sorter));
    column.set_resizable(true);
    column
}
