// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! A table of things that are read again and again. Rows that stay the same
//! keep their widgets, and with them the focus and open menus. Rows can be
//! below other ones, and the user chooses the width of the columns and which of
//! them are there.

use std::cell::{Cell, OnceCell, RefCell};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::Duration;

use gettextrs::gettext;
use gtk::{gdk, gio, glib, prelude::*};

use crate::library::{items, replace_items};
use crate::logging::steps::{N_, Step};
use crate::settings;

/// So that dragging a line does not store every step.
const SAVE_PAUSE: Duration = Duration::from_millis(400);

/// What is in the models.
#[derive(Clone, PartialEq)]
struct Node<T> {
    row: T,
    has_children: bool,
}

type Nodes = Rc<RefCell<Vec<glib::BoxedAnyObject>>>;

pub struct Table<T> {
    pub view: gtk::ColumnView,
    /// The rows that are not below another one.
    store: gio::ListStore,
    /// The rows below others, by the key of those.
    children: Rc<RefCell<HashMap<String, gio::ListStore>>>,
    tree: gtk::TreeListModel,
    sorted: gtk::SortListModel,
    /// Tells rows apart.
    key: fn(&T) -> &str,
    /// The key of the row that a row is below.
    parent: Option<fn(&T) -> Option<&str>>,
    /// All rows, also those that are not visible.
    nodes: Nodes,
    /// The keys of the rows that hide those below them.
    collapsed: RefCell<HashSet<String>>,
    selection: OnceCell<gtk::SingleSelection>,
    is_updating: Rc<Cell<bool>>,
    /// How many menus are open. A row must not go away under its menu.
    menus: Rc<Cell<u32>>,
    row: PhantomData<T>,
}

fn node_of(row: &gtk::TreeListRow) -> glib::BoxedAnyObject {
    let item = row.item().and_downcast::<glib::BoxedAnyObject>();
    item.expect("a node")
}

/// These models don't tell that they only have rows.
fn visible_rows(model: &impl IsA<gio::ListModel>) -> Vec<gtk::TreeListRow> {
    let rows = (0..model.n_items()).filter_map(|index| model.item(index));
    rows.filter_map(|row| row.downcast().ok()).collect()
}

impl<T: Clone + PartialEq + 'static> Table<T> {
    pub fn new(name: &str, key: fn(&T) -> &str) -> Self {
        Self::with_parents(name, key, None)
    }

    /// With rows below those whose key `parent` gives.
    pub fn new_tree(name: &str, key: fn(&T) -> &str, parent: fn(&T) -> Option<&str>) -> Self {
        Self::with_parents(name, key, Some(parent))
    }

    fn with_parents(
        name: &str,
        key: fn(&T) -> &str,
        parent: Option<fn(&T) -> Option<&str>>,
    ) -> Self {
        let view = gtk::ColumnView::builder()
            .show_column_separators(false)
            .show_row_separators(true)
            .css_classes(["card", "object-table"])
            .overflow(gtk::Overflow::Hidden)
            .build();
        view.update_property(&[gtk::accessible::Property::Label(name)]);
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let children: Rc<RefCell<HashMap<String, gio::ListStore>>> = Rc::default();
        let known = Rc::clone(&children);
        let tree = gtk::TreeListModel::new(store.clone(), false, true, move |item| {
            let node = item
                .downcast_ref::<glib::BoxedAnyObject>()?
                .borrow::<Node<T>>();
            let below = node
                .has_children
                .then(|| known.borrow().get(key(&node.row)).cloned());
            below.flatten().map(Cast::upcast)
        });
        // Sorts the rows below each row for themselves.
        let sorter = gtk::TreeListRowSorter::new(view.sorter());
        let sorted = gtk::SortListModel::new(Some(tree.clone()), Some(sorter));
        view.set_model(Some(&gtk::NoSelection::new(Some(sorted.clone()))));
        Self {
            view,
            store,
            children,
            tree,
            sorted,
            key,
            parent,
            nodes: Rc::default(),
            collapsed: RefCell::default(),
            selection: OnceCell::new(),
            is_updating: Rc::default(),
            menus: Rc::default(),
            row: PhantomData,
        }
    }

    /// One row is always selected. Runs `react` when it is another one.
    pub fn connect_selected(&self, react: impl Fn() + 'static) {
        let selection = gtk::SingleSelection::new(Some(self.sorted.clone()));
        self.view.set_model(Some(&selection));
        let is_updating = Rc::clone(&self.is_updating);
        selection.connect_selected_item_notify(move |_| {
            if !is_updating.get() {
                react();
            }
        });
        let _ = self.selection.set(selection);
    }

    pub fn selected(&self) -> Option<T> {
        let item = self.selection.get()?.selected_item();
        let node = node_of(&item.and_downcast::<gtk::TreeListRow>()?);
        let node = node.borrow::<Node<T>>();
        Some(node.row.clone())
    }

    /// Returns whether there is such a row.
    pub fn select(&self, key: &str) -> bool {
        let Some(selection) = self.selection.get() else {
            return false;
        };
        let rows = visible_rows(&self.sorted);
        let is_it =
            |row: &gtk::TreeListRow| (self.key)(&node_of(row).borrow::<Node<T>>().row) == key;
        let index = rows.iter().position(is_it);
        if let Some(index) = index {
            selection.set_selected(index as u32);
        }
        index.is_some()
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
        id: &str,
        title: &str,
        fill: impl Fn(&gtk::Box, &T) + 'static,
        compare: fn(&T, &T) -> Ordering,
    ) -> gtk::ColumnViewColumn {
        let column = self.plain_column(title, fill);
        column.set_id(Some(id));
        column.set_resizable(true);
        column.set_sorter(Some(&gtk::CustomSorter::new(move |a, b| {
            let a = a.downcast_ref::<glib::BoxedAnyObject>().expect("a node");
            let b = b.downcast_ref::<glib::BoxedAnyObject>().expect("a node");
            compare(&a.borrow::<Node<T>>().row, &b.borrow::<Node<T>>().row).into()
        })));
        column
    }

    fn plain_column(
        &self,
        title: &str,
        fill: impl Fn(&gtk::Box, &T) + 'static,
    ) -> gtk::ColumnViewColumn {
        let key = self.key;
        let is_tree = self.parent.is_some() && self.view.columns().n_items() == 0;
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            let cell = gtk::Box::builder().spacing(8).build();
            let row = item.item().and_downcast::<gtk::TreeListRow>();
            let row = row.expect("a row");
            let node = node_of(&row);
            let value = &node.borrow::<Node<T>>().row;
            fill(&cell, value);
            let child: gtk::Widget = if is_tree {
                let expander = gtk::TreeExpander::new();
                expander.set_list_row(Some(&row));
                expander.set_child(Some(&cell));
                expander.upcast()
            } else {
                cell.upcast()
            };
            // For `row_at`.
            child.set_widget_name(key(value));
            item.set_child(Some(&child));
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

        let (nodes, key, menus) = (Rc::clone(&self.nodes), self.key, Rc::clone(&self.menus));
        let show = Rc::new(move |view: &gtk::ColumnView, name: &str, x: f64, y: f64| {
            let nodes = nodes.borrow();
            let node = nodes
                .iter()
                .find(|it| key(&it.borrow::<Node<T>>().row) == name);
            let Some(node) = node else { return false };
            let menu = menu(&node.borrow::<Node<T>>().row);
            let popover = gtk::PopoverMenu::from_model(Some(&menu));
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            // In a table, GTK makes it too small for all of its items.
            let page = view.ancestor(adw::Bin::static_type());
            let page = page.unwrap_or_else(|| view.clone().upcast());
            let point = gtk::graphene::Point::new(x as f32, y as f32);
            let point = view.compute_point(&page, &point).unwrap_or(point);
            let place = gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1);
            popover.set_pointing_to(Some(&place));
            popover.set_parent(&page);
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
        let selected = self.selected();
        self.is_updating.set(true);
        self.remember_collapsed();
        let parents = self.parents(rows);
        let old = self.nodes.take();
        let mut nodes = Vec::new();
        let mut top = Vec::new();
        let mut below: HashMap<&str, Vec<glib::BoxedAnyObject>> = HashMap::new();
        for row in rows {
            let key = (self.key)(row);
            let has_children = parents.values().any(|parent| *parent == key);
            let new = Node {
                row: row.clone(),
                has_children,
            };
            let same = old.iter().find(|old| *old.borrow::<Node<T>>() == new);
            let node = same.cloned();
            let node = node.unwrap_or_else(|| glib::BoxedAnyObject::new(new));
            nodes.push(node.clone());
            match parents.get(key) {
                Some(parent) => below.entry(parent).or_default().push(node),
                None => top.push(node),
            }
        }
        self.nodes.replace(nodes);
        // First, because a new row asks for those below it at once.
        for (parent, rows) in &below {
            let mut children = self.children.borrow_mut();
            let store = children.entry((*parent).to_owned());
            let new = gio::ListStore::new::<glib::BoxedAnyObject>;
            let store = store.or_insert_with(new).clone();
            drop(children);
            replace_items(&store, rows);
        }
        replace_items(&self.store, &top);
        let is_parent = |key: &String, _: &mut _| below.contains_key(key.as_str());
        self.children.borrow_mut().retain(is_parent);
        self.collapse();
        if let Some(selected) = &selected {
            self.select((self.key)(selected));
        }
        self.is_updating.set(false);
    }

    /// The key of the row that each row is below. Rows in a loop are below
    /// none.
    fn parents<'a>(&self, rows: &'a [T]) -> HashMap<&'a str, &'a str> {
        let Some(parent) = self.parent else {
            return HashMap::new();
        };
        let keys: HashSet<&str> = rows.iter().map(self.key).collect();
        let all = rows.iter().filter_map(|row| {
            let parent = parent(row).filter(|parent| keys.contains(parent))?;
            Some(((self.key)(row), parent))
        });
        let all: HashMap<&str, &str> = all.collect();
        let is_in_loop = |start: &str| {
            let mut next = all.get(start);
            for _ in 0..all.len() {
                match next {
                    Some(key) if *key == start => return true,
                    Some(key) => next = all.get(key),
                    None => return false,
                }
            }
            false
        };
        let no_loops = all.iter().filter(|(key, _)| !is_in_loop(key));
        no_loops.map(|(key, parent)| (*key, *parent)).collect()
    }

    fn remember_collapsed(&self) {
        let mut collapsed = self.collapsed.borrow_mut();
        for row in visible_rows(&self.tree) {
            if row.is_expandable() {
                let node = node_of(&row);
                let node = node.borrow::<Node<T>>();
                let key = (self.key)(&node.row);
                if row.is_expanded() {
                    collapsed.remove(key);
                } else {
                    collapsed.insert(key.to_owned());
                }
            }
        }
    }

    /// New rows are expanded, also those that replace a collapsed one.
    fn collapse(&self) {
        let collapsed = self.collapsed.borrow();
        let mut index = 0;
        while let Some(row) = self.tree.item(index).and_downcast::<gtk::TreeListRow>() {
            let node = node_of(&row);
            if row.is_expandable() && collapsed.contains((self.key)(&node.borrow::<Node<T>>().row))
            {
                row.set_expanded(false);
            }
            index += 1;
        }
    }

    /// Runs `react` after a double click or Enter on a row.
    pub fn connect_activated(&self, react: impl Fn(&T) + 'static) {
        self.view.connect_activate(move |view, position| {
            let item = view.model().and_then(|model| model.item(position));
            if let Some(row) = item.and_downcast::<gtk::TreeListRow>() {
                let row = node_of(&row).borrow::<Node<T>>().row.clone();
                react(&row);
            }
        });
    }

    /// Lets the user choose which columns there are, and keeps that and their
    /// widths in the setting `key`. Needs all columns. The first one always
    /// stays.
    pub fn keep_columns(&self, key: &'static str) {
        let all: Vec<gtk::ColumnViewColumn> = items(&self.view.columns());
        let columns = all.iter().filter_map(|column| {
            Some(Column {
                id: column.id()?.into(),
                expands: column.expands(),
                column: column.clone(),
            })
        });
        let columns: Rc<Vec<Column>> = Rc::new(columns.collect());
        // The buttons are at the end of the table, and get the free space if
        // no other column does.
        if let Some(last) = all.last().filter(|column| column.id().is_none()) {
            for it in columns.iter().filter(|it| it.expands) {
                it.column
                    .bind_property("expand", last, "expand")
                    .sync_create()
                    .invert_boolean()
                    .build();
            }
        }
        let settings = settings::app();
        show_columns(&columns, &settings.get(key));

        let actions = gio::SimpleActionGroup::new();
        let choices = gio::Menu::new();
        for (index, it) in columns.iter().enumerate() {
            let action = gio::PropertyAction::new(&it.id, &it.column, "visible");
            if index == 0 {
                let always = gio::SimpleAction::new_stateful(&it.id, None, &true.to_variant());
                always.set_enabled(false);
                actions.add_action(&always);
            } else {
                actions.add_action(&action);
            }
            let title = it.column.title().unwrap_or_default();
            choices.append(Some(&title), Some(&format!("columns.{}", it.id)));
        }
        let reset = gio::SimpleAction::new("reset", None);
        reset.connect_activate({
            let columns = Rc::clone(&columns);
            move |_, _| {
                let step = Step::new("columns.reset", N_("Reset the columns of a table"));
                step.target(key)
                    .run(|| show_columns(&columns, &SavedColumns::new()));
            }
        });
        actions.add_action(&reset);
        self.view.insert_action_group("columns", Some(&actions));
        let menu = gio::Menu::new();
        menu.append_section(None, &choices);
        let section = gio::Menu::new();
        section.append(Some(&gettext("_Reset Columns")), Some("columns.reset"));
        menu.append_section(None, &section);
        for column in &all {
            column.set_header_menu(Some(&menu));
        }

        let is_planned = Rc::new(Cell::new(false));
        let save = Rc::new({
            let columns = Rc::clone(&columns);
            move || {
                if is_planned.replace(true) {
                    return;
                }
                let (is_planned, columns) = (Rc::clone(&is_planned), Rc::clone(&columns));
                glib::timeout_add_local_once(SAVE_PAUSE, move || {
                    is_planned.set(false);
                    save_columns(key, &columns);
                });
            }
        });
        for it in columns.iter() {
            let react = Rc::clone(&save);
            let all = Rc::clone(&columns);
            it.column.connect_visible_notify(move |_| {
                // The space is for another column now, also if the user has
                // made that one smaller.
                for it in all.iter().filter(|it| it.expands) {
                    it.column.set_fixed_width(-1);
                    it.column.set_expand(true);
                }
                react();
            });
            let react = Rc::clone(&save);
            it.column.connect_fixed_width_notify(move |column| {
                if column.fixed_width() > 0 {
                    // It would get the free space back at once.
                    column.set_expand(false);
                }
                react();
            });
        }
        // The page of another connection has the same table.
        let handler = settings.connect_changed(Some(key), move |settings, key| {
            show_columns(&columns, &settings.get(key));
        });
        let handler = RefCell::new(Some(handler));
        self.view.connect_destroy(move |_| {
            if let Some(handler) = handler.take() {
                settings.disconnect(handler);
            }
        });
    }
}

struct Column {
    id: String,
    column: gtk::ColumnViewColumn,
    /// Whether it takes the free space while the user has not set its width.
    expands: bool,
}

/// Whether a column is there, and its width or -1. Without those that are as
/// they were made.
type SavedColumns = HashMap<String, (bool, i32)>;

fn show_columns(columns: &[Column], saved: &SavedColumns) {
    let state = |it: &Column| saved.get(&it.id).copied().unwrap_or((true, -1));
    // First, because this can change the widths.
    for (index, it) in columns.iter().enumerate() {
        let is_visible = state(it).0 || index == 0;
        if it.column.is_visible() != is_visible {
            it.column.set_visible(is_visible);
        }
    }
    for it in columns {
        let width = state(it).1;
        let width = if width > 0 { width } else { -1 };
        if it.column.fixed_width() != width {
            it.column.set_fixed_width(width);
        }
        it.column.set_expand(it.expands && width < 0);
    }
}

fn save_columns(key: &str, columns: &[Column]) {
    let new = columns.iter().map(|it| {
        let state = (it.column.is_visible(), it.column.fixed_width());
        (it.id.clone(), state)
    });
    let new: SavedColumns = new.filter(|(_, state)| *state != (true, -1)).collect();
    let settings = settings::app();
    if settings.get::<SavedColumns>(key) != new
        && let Err(error) = settings.set(key, &new)
    {
        tracing::warn!("Could not save the columns: {error}");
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
