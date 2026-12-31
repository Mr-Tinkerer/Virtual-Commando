// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! A table of things that are read again and again. Rows that stay the same
//! keep their widgets, and with them the focus and open menus.

use std::cell::Cell;
use std::cmp::Ordering;
use std::marker::PhantomData;
use std::rc::Rc;

use gettextrs::gettext;
use gtk::{gdk, gio, glib, prelude::*};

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

    /// `fill` puts widgets into an empty cell. A click on the title sorts the
    /// rows with `compare`.
    pub fn column(
        &self,
        title: &str,
        fill: impl Fn(&gtk::Box, &T) + 'static,
        compare: fn(&T, &T) -> Ordering,
    ) -> gtk::ColumnViewColumn {
        let column = self.plain_column(title, fill);
        column.set_sorter(Some(&gtk::CustomSorter::new(move |a, b| {
            let a = a.downcast_ref::<glib::BoxedAnyObject>().expect("a row");
            let b = b.downcast_ref::<glib::BoxedAnyObject>().expect("a row");
            compare(&a.borrow::<T>(), &b.borrow::<T>()).into()
        })));
        column
    }

    fn plain_column(
        &self,
        title: &str,
        fill: impl Fn(&gtk::Box, &T) + 'static,
    ) -> gtk::ColumnViewColumn {
        let key = self.key;
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            let cell = gtk::Box::builder().spacing(8).build();
            let value = item.item().and_downcast::<glib::BoxedAnyObject>();
            let value = value.expect("a row");
            let value = value.borrow::<T>();
            // For `row_at`.
            cell.set_widget_name(key(&value));
            fill(&cell, &value);
            item.set_child(Some(&cell));
        });
        factory.connect_unbind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            item.set_child(gtk::Widget::NONE);
        });
        let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
        self.view.append_column(&column);
        column
    }

    /// Adds the last column, with a button for the menu of its row. A
    /// right-click, a long press and the keyboard open the same menu. `fill`
    /// adds what comes before the button.
    pub fn menu_column(
        &self,
        fill: impl Fn(&gtk::Box, &T) + 'static,
        menu: impl Fn(&T) -> gio::Menu + 'static,
    ) {
        let menu = Rc::new(menu);
        let (menus, menu_of) = (Rc::clone(&self.menus), Rc::clone(&menu));
        self.plain_column("", move |cell, row| {
            cell.set_halign(gtk::Align::End);
            cell.set_spacing(0);
            fill(cell, row);
            let popover = gtk::PopoverMenu::from_model(Some(&menu_of(row)));
            // Like the one of a right-click.
            popover.set_has_arrow(false);
            guard_menu(&menus, &popover);
            let more = gtk::MenuButton::builder()
                .icon_name("view-more-symbolic")
                .tooltip_text(gettext("More"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .popover(&popover)
                .build();
            cell.append(&more);
        });

        let (store, key, menus) = (self.store.clone(), self.key, Rc::clone(&self.menus));
        let show = Rc::new(move |view: &gtk::ColumnView, name: &str, x: f64, y: f64| {
            let rows: Vec<glib::BoxedAnyObject> = items(&store);
            let row = rows.iter().find(|row| key(&row.borrow::<T>()) == name);
            let Some(row) = row else { return false };
            let popover = gtk::PopoverMenu::from_model(Some(&menu(&row.borrow::<T>())));
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.set_parent(view);
            guard_menu(&menus, &popover);
            popover.connect_closed(|popover| {
                // The chosen action only runs after this.
                let popover = popover.clone();
                glib::idle_add_local_once(move || popover.unparent());
            });
            popover.popup();
            true
        });
        connect_menu(&self.view, show);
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

/// Keeps the rows as they are while `popover` is open.
fn guard_menu(menus: &Rc<Cell<u32>>, popover: &gtk::PopoverMenu) {
    let is_open = Rc::new(Cell::new(false));
    let count = |menus: &Rc<Cell<u32>>, is_open: &Rc<Cell<bool>>, is_open_now: bool| {
        let (menus, is_open) = (Rc::clone(menus), Rc::clone(is_open));
        move |_: &gtk::PopoverMenu| {
            if is_open.replace(is_open_now) != is_open_now {
                let count = menus.get();
                menus.set(if is_open_now { count + 1 } else { count - 1 });
            }
        }
    };
    popover.connect_map(count(menus, &is_open, true));
    popover.connect_unmap(count(menus, &is_open, false));
}

/// Calls `show` with the key of a row and the place where the user asked for
/// its menu. It returns whether there is one.
fn connect_menu(
    view: &gtk::ColumnView,
    show: Rc<impl Fn(&gtk::ColumnView, &str, f64, f64) -> bool + 'static>,
) {
    let at = {
        let show = Rc::clone(&show);
        move |gesture: &gtk::EventController, x: f64, y: f64| {
            let view = gesture.widget().and_downcast::<gtk::ColumnView>();
            view.is_some_and(|view| {
                let place = view.pick(x, y, gtk::PickFlags::DEFAULT);
                let row = place.and_then(|place| row_at(&place));
                row.is_some_and(|(key, _)| show(&view, &key, x, y))
            })
        }
    };
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .build();
    let react = at.clone();
    click.connect_pressed(move |click, _, x, y| {
        if react(click.upcast_ref(), x, y) {
            click.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    view.add_controller(click);
    let press = gtk::GestureLongPress::builder().touch_only(true).build();
    press.connect_pressed(move |press, x, y| {
        if at(press.upcast_ref(), x, y) {
            press.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    view.add_controller(press);
    let keys = gtk::ShortcutController::new();
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Shift>F10|Menu"),
        Some(gtk::CallbackAction::new(move |view, _| {
            let view: &gtk::ColumnView = view.downcast_ref().expect("added to it");
            let focus = view.root().and_then(|root| root.focus());
            let row = focus.and_then(|focus| row_at(&focus));
            let is_shown = row.is_some_and(|(key, row)| {
                row.compute_bounds(view).is_some_and(|bounds| {
                    let (x, y) = (bounds.x() + 24.0, bounds.y() + bounds.height() / 2.0);
                    show(view, &key, x.into(), y.into())
                })
            });
            if is_shown {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        })),
    ));
    view.add_controller(keys);
}

/// The key of the row around `widget`, and that row.
fn row_at(widget: &gtk::Widget) -> Option<(String, gtk::Widget)> {
    let mut place = Some(widget.clone());
    while let Some(widget) = place {
        if widget.css_name() == "row" {
            // The first cell, and what `plain_column` puts into it.
            let cell = widget.first_child()?.first_child()?;
            return Some((cell.widget_name().into(), widget));
        }
        place = widget.parent();
    }
    None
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
