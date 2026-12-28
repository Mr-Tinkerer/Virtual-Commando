// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! A table of things that are read again and again. Rows that stay the same
//! keep their widgets, and with them the focus and open menus.

use std::cell::Cell;
use std::cmp::Ordering;
use std::marker::PhantomData;
use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

use crate::library::{items, replace_items};

pub struct Table<T> {
    pub view: gtk::ColumnView,
    store: gio::ListStore,
    /// `None` if rows cannot be selected.
    selection: Option<gtk::SingleSelection>,
    /// Tells rows apart.
    key: fn(&T) -> &str,
    /// How many menus are open. A row must not go away under its menu.
    menus: Rc<Cell<u32>>,
    is_updating: Rc<Cell<bool>>,
    row: PhantomData<T>,
}

impl<T: Clone + PartialEq + 'static> Table<T> {
    pub fn new(name: &str, can_select: bool, key: fn(&T) -> &str) -> Self {
        let view = gtk::ColumnView::builder()
            .show_column_separators(false)
            .show_row_separators(true)
            .css_classes(["card", "object-table"])
            .overflow(gtk::Overflow::Hidden)
            .build();
        view.update_property(&[gtk::accessible::Property::Label(name)]);
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let sorted = gtk::SortListModel::new(Some(store.clone()), view.sorter());
        let selection = if can_select {
            let selection = gtk::SingleSelection::new(Some(sorted));
            view.set_model(Some(&selection));
            Some(selection)
        } else {
            view.set_model(Some(&gtk::NoSelection::new(Some(sorted))));
            None
        };
        Self {
            view,
            store,
            selection,
            key,
            menus: Rc::default(),
            is_updating: Rc::default(),
            row: PhantomData,
        }
    }

    /// The table for a page: as high as its rows, and it can scroll sideways.
    pub fn scrolled(&self) -> gtk::ScrolledWindow {
        gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .child(&self.view)
            .overflow(gtk::Overflow::Visible)
            .build()
    }

    /// `fill` puts widgets into an empty cell.
    pub fn column(
        &self,
        title: &str,
        fill: impl Fn(&gtk::Box, &T) + 'static,
        compare: Option<fn(&T, &T) -> Ordering>,
    ) -> gtk::ColumnViewColumn {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            let cell = gtk::Box::builder().spacing(8).build();
            let value = item.item().and_downcast::<glib::BoxedAnyObject>();
            fill(&cell, &value.expect("a row").borrow::<T>());
            item.set_child(Some(&cell));
        });
        factory.connect_unbind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            item.set_child(gtk::Widget::NONE);
        });
        let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
        if let Some(compare) = compare {
            column.set_sorter(Some(&gtk::CustomSorter::new(move |a, b| {
                let a = a.downcast_ref::<glib::BoxedAnyObject>().expect("a row");
                let b = b.downcast_ref::<glib::BoxedAnyObject>().expect("a row");
                compare(&a.borrow::<T>(), &b.borrow::<T>()).into()
            })));
        }
        self.view.append_column(&column);
        column
    }

    /// Keeps the rows as they are while `button` shows its menu.
    pub fn guard_menu(menus: &Rc<Cell<u32>>, button: &gtk::MenuButton) {
        let menus = Rc::clone(menus);
        let is_open = Cell::new(false);
        button.connect_active_notify(move |button| {
            let is_active = button.is_active();
            if is_open.replace(is_active) != is_active {
                let count = menus.get();
                menus.set(if is_active { count + 1 } else { count - 1 });
            }
        });
    }

    pub fn menus(&self) -> Rc<Cell<u32>> {
        Rc::clone(&self.menus)
    }

    pub fn update(&self, rows: &[T]) {
        if self.menus.get() > 0 {
            return;
        }
        let old: Vec<glib::BoxedAnyObject> = items(&self.store);
        let new: Vec<_> = rows
            .iter()
            .map(|row| {
                let same = old.iter().find(|old| *old.borrow::<T>() == *row);
                let same = same.cloned();
                same.unwrap_or_else(|| glib::BoxedAnyObject::new(row.clone()))
            })
            .collect();
        let selected = self.selected();
        self.is_updating.set(true);
        replace_items(&self.store, &new);
        if let Some(key) = &selected {
            self.select(key);
        }
        self.is_updating.set(false);
        if let Some(selection) = &self.selection
            && self.selected() != selected
        {
            selection.notify("selected-item");
        }
    }

    pub fn rows(&self) -> Vec<T> {
        let rows: Vec<glib::BoxedAnyObject> = items(&self.store);
        rows.iter().map(|row| row.borrow::<T>().clone()).collect()
    }

    pub fn selected(&self) -> Option<String> {
        let item = self.selection.as_ref()?.selected_item();
        let item = item.and_downcast::<glib::BoxedAnyObject>()?;
        let key = (self.key)(&item.borrow::<T>()).to_owned();
        Some(key)
    }

    pub fn select(&self, key: &str) {
        let Some(selection) = &self.selection else {
            return;
        };
        let is_it = |index: &u32| {
            let item = selection.item(*index);
            let item = item.and_downcast::<glib::BoxedAnyObject>();
            item.is_some_and(|item| (self.key)(&item.borrow::<T>()) == key)
        };
        if let Some(index) = (0..selection.n_items()).find(is_it) {
            selection.set_selected(index);
        }
    }

    /// Also runs when the selected row went away.
    pub fn connect_selected(&self, react: impl Fn() + 'static) {
        if let Some(selection) = &self.selection {
            let is_updating = Rc::clone(&self.is_updating);
            selection.connect_selected_item_notify(move |_| {
                if !is_updating.get() {
                    react();
                }
            });
        }
    }
}

/// Text that gets cut off where it has no room.
pub fn text(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .xalign(0.0)
        .build()
}

/// Text that is always there as a whole.
pub fn short_text(content: &str) -> gtk::Label {
    let label = text(content);
    label.set_ellipsize(gtk::pango::EllipsizeMode::None);
    label
}

/// An address or something similar.
pub fn code(text: &str) -> gtk::Label {
    let label = short_text(text);
    label.add_css_class("monospace");
    label
}

pub fn pill(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["pill-label"])
        .valign(gtk::Align::Center)
        .build()
}

/// The state of something that is on or off.
pub fn dot(is_on: bool) -> gtk::Box {
    let dot = gtk::Box::builder()
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Center)
        .css_classes(["status-dot", if is_on { "running" } else { "off" }])
        .build();
    let text = if is_on {
        gettextrs::gettext("Running")
    } else {
        gettextrs::gettext("Not running")
    };
    dot.set_tooltip_text(Some(&text));
    dot
}

/// A button with only an icon.
pub fn icon_button(icon: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(name)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button
}
