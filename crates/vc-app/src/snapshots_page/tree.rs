// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The snapshots as cards, from left to right, with lines between them. The
//! user can move and zoom it.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, glib, graphene, gsk};
use virtual_commando_core::Snapshot;

use super::card::SnapshotCard;
use super::layout::{Direction, Layout, Place, layout};

/// The size of a card, and the space between two of them.
const CARD: (f32, f32) = (148.0, 132.0);
const GAP: (f32, f32) = (40.0, 24.0);
/// The size of "You are here".
const HERE: (f32, f32) = (140.0, 44.0);
/// What stays free around all cards.
const MARGIN: f32 = 24.0;
/// How much of the tree always stays visible.
const LEAST_VISIBLE: f32 = 64.0;
/// Between the dots of the background.
const DOTS: f32 = 16.0;

pub const ZOOM: std::ops::RangeInclusive<f32> = 0.25..=2.0;

mod imp {
    use super::*;

    pub struct VcSnapshotTree {
        pub cards: RefCell<Vec<SnapshotCard>>,
        pub here: gtk::Box,
        pub layout: RefCell<Layout>,
        pub zoom: Cell<f32>,
        /// Where the top left corner of the tree is.
        pub offset: Cell<(f32, f32)>,
        /// Whether to keep all of it visible, until the user moves it.
        pub fits: Cell<bool>,
        pub selected: RefCell<Option<String>>,
        pub drag_start: Cell<(f32, f32)>,
        pub is_dragging: Cell<bool>,
        pub pointer: Cell<(f64, f64)>,
    }

    impl Default for VcSnapshotTree {
        fn default() -> Self {
            Self {
                cards: RefCell::default(),
                here: gtk::Box::default(),
                layout: RefCell::default(),
                zoom: Cell::new(1.0),
                offset: Cell::default(),
                fits: Cell::new(true),
                selected: RefCell::default(),
                drag_start: Cell::default(),
                is_dragging: Cell::default(),
                pointer: Cell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcSnapshotTree {
        const NAME: &'static str = "VcSnapshotTree";
        type Type = super::VcSnapshotTree;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("snapshot-tree");
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for VcSnapshotTree {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("selected").build(),
                    // A double click or Enter on the selected one.
                    glib::subclass::Signal::builder("activated").build(),
                    glib::subclass::Signal::builder("zoomed").build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_up();
        }

        fn dispose(&self) {
            for card in self.cards.take() {
                card.widget.unparent();
            }
            self.here.unparent();
        }
    }

    impl WidgetImpl for VcSnapshotTree {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (200, 600, -1, -1),
                _ => (160, 400, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            self.obj().place_all(width as f32, height as f32);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw(snapshot);
            self.parent_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct VcSnapshotTree(ObjectSubclass<imp::VcSnapshotTree>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// Where a place is in the tree before zooming, without the margin. The lines
/// start and end at half of the height.
fn rect(place: &Place, size: (f32, f32)) -> graphene::Rect {
    let x = place.column as f32 * (CARD.0 + GAP.0);
    let y = place.row as f32 * (CARD.1 + GAP.1) + (CARD.1 - size.1) / 2.0;
    graphene::Rect::new(x, y, size.0, size.1)
}

impl VcSnapshotTree {
    fn set_up(&self) {
        let imp = self.imp();
        self.set_overflow(gtk::Overflow::Hidden);
        self.update_property(&[gtk::accessible::Property::Label(&gettext("Snapshots"))]);

        imp.here.add_css_class("you-are-here");
        imp.here.set_spacing(6);
        let content = gtk::Box::builder()
            .spacing(6)
            .halign(gtk::Align::Center)
            .hexpand(true)
            .build();
        content.append(&gtk::Image::from_icon_name("mark-location-symbolic"));
        content.append(&gtk::Label::new(Some(&gettext("You are here"))));
        imp.here.append(&content);
        imp.here.set_parent(self);

        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = tree)]
            self,
            move |_, _, _| {
                let imp = tree.imp();
                imp.drag_start.set(imp.offset.get());
                imp.is_dragging.set(false);
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = tree)]
            self,
            move |drag, x, y| {
                // A click can move a little too.
                let is_moving = tree.imp().is_dragging.get() || x.hypot(y) > 8.0;
                if is_moving {
                    tree.imp().is_dragging.set(true);
                    drag.set_state(gtk::EventSequenceState::Claimed);
                    let start = tree.imp().drag_start.get();
                    tree.move_to(start.0 + x as f32, start.1 + y as f32);
                }
            }
        ));
        self.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak(rename_to = tree)]
            self,
            move |_, x, y| tree.imp().pointer.set((x, y))
        ));
        self.add_controller(motion);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = tree)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |scroll, x, y| {
                let modifiers = scroll.current_event_state();
                let step = match scroll.unit() {
                    gdk::ScrollUnit::Wheel => 60.0,
                    _ => 1.0,
                };
                if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
                    let (at_x, at_y) = tree.imp().pointer.get();
                    let factor = (-y * step / 400.0).exp() as f32;
                    tree.zoom_at(tree.zoom() * factor, at_x as f32, at_y as f32);
                } else {
                    let sideways = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
                    let (x, y) = if sideways { (y, x) } else { (x, y) };
                    let offset = tree.imp().offset.get();
                    let moved = |offset: f32, delta: f64| offset - (delta * step) as f32;
                    tree.move_to(moved(offset.0, x), moved(offset.1, y));
                }
                glib::Propagation::Stop
            }
        ));
        self.add_controller(scroll);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = tree)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| {
                if tree.key_pressed(key, modifiers) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        self.add_controller(keys);
        // The lines have the accent color.
        let manager = adw::StyleManager::for_display(&self.display());
        for property in ["accent-color", "dark"] {
            crate::library::watch(
                &manager,
                &format!("notify::{property}"),
                self,
                WidgetExt::queue_draw,
            );
        }
    }

    pub fn connect(&self, signal: &str, react: impl Fn(&Self) + 'static) {
        self.connect_closure(
            signal,
            false,
            glib::closure_local!(move |tree: Self| react(&tree)),
        );
    }

    /// Shows these. Cards that stay the same keep their widgets, and with them
    /// the focus.
    pub fn set_snapshots(&self, snapshots: &[Snapshot]) {
        let imp = self.imp();
        let mut old = imp.cards.take();
        let cards: Vec<SnapshotCard> = snapshots
            .iter()
            .map(|snapshot| {
                let is_it = |card: &SnapshotCard| card.is_of(snapshot);
                if let Some(index) = old.iter().position(is_it) {
                    let mut card = old.swap_remove(index);
                    card.update(snapshot);
                    return card;
                }
                let card = SnapshotCard::new(snapshot);
                card.widget.set_parent(self);
                self.follow(&card);
                card
            })
            .collect();
        // So that Tab goes through them in order.
        let mut before: Option<&gtk::Box> = None;
        for card in &cards {
            card.widget.insert_after(self, before);
            before = Some(&card.widget);
        }
        let had_focus = old.iter().any(|card| card.widget.has_focus());
        for card in old {
            card.widget.unparent();
        }
        imp.cards.replace(cards);
        imp.layout.replace(layout(snapshots));
        let selected = imp.selected.borrow().clone();
        self.select(selected.as_deref());
        if had_focus {
            self.grab_focus();
        }
        self.queue_allocate();
        self.queue_draw();
    }

    fn follow(&self, card: &SnapshotCard) {
        let name = card.snapshot().name.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(glib::clone!(
            #[weak(rename_to = tree)]
            self,
            #[strong]
            name,
            move |_, count, _, _| {
                tree.select_by_user(&name);
                if count == 2 {
                    tree.emit_by_name::<()>("activated", &[]);
                }
            }
        ));
        card.widget.add_controller(click);
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(
            #[weak(rename_to = tree)]
            self,
            move |_| {
                tree.select_by_user(&name);
                tree.show_card(&name);
            }
        ));
        card.widget.add_controller(focus);
    }

    pub fn set_picture(&self, snapshot: &Snapshot, picture: Option<&gdk::Texture>) {
        let cards = self.imp().cards.borrow();
        if let Some(card) = cards.iter().find(|card| card.is_of(snapshot)) {
            card.set_picture(picture);
        }
    }

    pub fn selected(&self) -> Option<String> {
        self.imp().selected.borrow().clone()
    }

    fn select_by_user(&self, name: &str) {
        if self.selected().as_deref() == Some(name) {
            return;
        }
        self.select(Some(name));
        let card = self.card(name);
        if let Some(card) = card.filter(|card| !card.has_focus()) {
            card.grab_focus();
        }
        self.emit_by_name::<()>("selected", &[]);
    }

    /// Does not emit `selected`.
    pub fn select(&self, name: Option<&str>) {
        let imp = self.imp();
        imp.selected.replace(name.map(str::to_owned));
        for card in &*imp.cards.borrow() {
            card.set_selected(Some(card.snapshot().name.as_str()) == name);
        }
    }

    fn card(&self, name: &str) -> Option<gtk::Box> {
        let cards = self.imp().cards.borrow();
        let card = cards.iter().find(|card| card.snapshot().name == name)?;
        Some(card.widget.clone())
    }

    fn key_pressed(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let imp = self.imp();
        if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
            match key {
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => self.zoom_by(1.25),
                gdk::Key::minus | gdk::Key::KP_Subtract => self.zoom_by(0.8),
                gdk::Key::_0 | gdk::Key::KP_0 => self.fit(),
                _ => return false,
            }
            return true;
        }
        let direction = match key {
            gdk::Key::Left => Direction::Left,
            gdk::Key::Right => Direction::Right,
            gdk::Key::Up => Direction::Up,
            gdk::Key::Down => Direction::Down,
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                self.emit_by_name::<()>("activated", &[]);
                return true;
            }
            _ => return false,
        };
        let selected = self.selected();
        let next = {
            let cards = imp.cards.borrow();
            let from = cards
                .iter()
                .position(|card| Some(&card.snapshot().name) == selected.as_ref());
            let next = from.and_then(|from| imp.layout.borrow().neighbor(from, direction));
            next.map(|index| cards[index].widget.clone())
        };
        // That selects it. At the end, the focus must not leave the tree.
        if let Some(next) = next {
            next.grab_focus();
        }
        true
    }

    // Moving and zooming

    pub fn zoom(&self) -> f32 {
        self.imp().zoom.get()
    }

    /// The size of the whole tree before zooming, with the margins.
    fn whole_size(&self) -> (f32, f32) {
        let (columns, rows) = self.imp().layout.borrow().size;
        let length =
            |count: usize, size: f32, gap: f32| count as f32 * (size + gap) - gap + 2.0 * MARGIN;
        (
            length(columns.max(1), CARD.0, GAP.0),
            length(rows.max(1), CARD.1, GAP.1),
        )
    }

    /// Shows all of it, and keeps that up until the user moves it.
    pub fn fit(&self) {
        self.imp().fits.set(true);
        self.queue_allocate();
        self.emit_by_name::<()>("zoomed", &[]);
    }

    /// Zooms around the center.
    pub fn zoom_by(&self, factor: f32) {
        let center = (self.width() as f32 / 2.0, self.height() as f32 / 2.0);
        self.zoom_at(self.zoom() * factor, center.0, center.1);
    }

    /// What is at this place stays there.
    fn zoom_at(&self, zoom: f32, x: f32, y: f32) {
        let imp = self.imp();
        let (old, offset) = (self.zoom(), imp.offset.get());
        let new = zoom.clamp(*ZOOM.start(), *ZOOM.end());
        let moved = |offset: f32, at: f32| at - (at - offset) * new / old;
        imp.zoom.set(new);
        self.move_to(moved(offset.0, x), moved(offset.1, y));
        self.emit_by_name::<()>("zoomed", &[]);
    }

    fn move_to(&self, x: f32, y: f32) {
        let imp = self.imp();
        let whole = self.whole_size();
        let limit = |offset: f32, whole: f32, size: i32| {
            let least = LEAST_VISIBLE - whole * self.zoom();
            offset.clamp(least, (size as f32 - LEAST_VISIBLE).max(least))
        };
        imp.fits.set(false);
        imp.offset.set((
            limit(x, whole.0, self.width()),
            limit(y, whole.1, self.height()),
        ));
        self.queue_allocate();
        self.queue_draw();
    }

    /// Moves the tree so that the whole card is visible.
    fn show_card(&self, name: &str) {
        let imp = self.imp();
        let cards = imp.cards.borrow();
        let index = cards.iter().position(|card| card.snapshot().name == name);
        let Some(index) = index.filter(|_| !imp.fits.get()) else {
            return;
        };
        let rect = rect(&imp.layout.borrow().places[index], CARD);
        drop(cards);
        let (zoom, offset) = (self.zoom(), imp.offset.get());
        let moved = |offset: f32, start: f32, length: f32, size: i32| {
            let start = offset + (start + MARGIN) * zoom;
            let most = (size as f32 - length * zoom - MARGIN).max(MARGIN);
            offset + start.clamp(MARGIN, most) - start
        };
        let new = (
            moved(offset.0, rect.x(), rect.width(), self.width()),
            moved(offset.1, rect.y(), rect.height(), self.height()),
        );
        if new != offset {
            self.move_to(new.0, new.1);
        }
    }

    fn place_all(&self, width: f32, height: f32) {
        let imp = self.imp();
        if imp.fits.get() {
            let whole = self.whole_size();
            let zoom = (width / whole.0).min(height / whole.1);
            let zoom = zoom.clamp(*ZOOM.start(), 1.0);
            let has_changed = imp.zoom.replace(zoom).to_bits() != zoom.to_bits();
            // One that is too large starts with its first snapshot.
            let center = |size: f32, whole: f32| ((size - whole * zoom) / 2.0).max(0.0);
            imp.offset
                .set((center(width, whole.0), center(height, whole.1)));
            if has_changed {
                // Not now, because that changes a label.
                glib::idle_add_local_once(glib::clone!(
                    #[weak(rename_to = tree)]
                    self,
                    move || tree.emit_by_name::<()>("zoomed", &[])
                ));
            }
        }
        let layout = imp.layout.borrow();
        let allocate = |widget: &gtk::Widget, place: &Place, size| {
            let rect = rect(place, size);
            let transform = self.transform();
            let transform = transform.translate(&graphene::Point::new(rect.x(), rect.y()));
            // GTK wants to be asked first.
            let _ = widget.measure(gtk::Orientation::Horizontal, -1);
            widget.allocate(size.0 as i32, size.1 as i32, -1, Some(transform));
        };
        for (card, place) in imp.cards.borrow().iter().zip(&layout.places) {
            allocate(card.widget.upcast_ref(), place, CARD);
        }
        if let Some(here) = &layout.here {
            allocate(imp.here.upcast_ref(), here, HERE);
        }
    }

    fn transform(&self) -> gsk::Transform {
        let (x, y) = self.imp().offset.get();
        let zoom = self.zoom();
        gsk::Transform::new()
            .translate(&graphene::Point::new(x, y))
            .scale(zoom, zoom)
            .translate(&graphene::Point::new(MARGIN, MARGIN))
    }

    // Drawing

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let imp = self.imp();
        let text = self.color();
        let gray = |alpha: f32| gdk::RGBA::new(text.red(), text.green(), text.blue(), alpha);
        self.draw_dots(snapshot, &gray(0.12));

        let manager = adw::StyleManager::for_display(&self.display());
        let accent = manager.accent_color().to_standalone_rgba(manager.is_dark());
        let layout = imp.layout.borrow();
        snapshot.save();
        snapshot.transform(Some(&self.transform()));
        // Those of the current branch are on top.
        for is_on_path in [false, true] {
            let color = if is_on_path { accent } else { gray(0.45) };
            let places = layout.places.iter().map(|place| (place, CARD, false));
            let here = layout.here.iter().map(|place| (place, HERE, true));
            for (place, size, is_here) in places.chain(here) {
                let parent = place.parent.map(|parent| &layout.places[parent]);
                let Some(parent) = parent.filter(|_| place.is_on_path == is_on_path) else {
                    continue;
                };
                let (start, end) = (rect(parent, CARD), rect(place, size));
                let stroke = gsk::Stroke::new(2.0);
                if is_here {
                    stroke.set_dash(&[5.0, 4.0]);
                }
                snapshot.append_stroke(&curve(&start, &end), &stroke, &color);
            }
        }
        snapshot.restore();
    }

    fn draw_dots(&self, snapshot: &gtk::Snapshot, color: &gdk::RGBA) {
        let (width, height) = (self.width() as f32, self.height() as f32);
        // They move with the tree.
        let (x, y) = self.imp().offset.get();
        let distance = DOTS * self.zoom().max(0.5);
        let bounds = graphene::Rect::new(0.0, 0.0, width, height);
        let (x, y) = (x.rem_euclid(distance), y.rem_euclid(distance));
        let tile = graphene::Rect::new(x, y, distance, distance);
        snapshot.push_repeat(&bounds, Some(&tile));
        snapshot.append_color(color, &graphene::Rect::new(x, y, 1.5, 1.5));
        snapshot.pop();
    }
}

/// From the right side of one to the left side of the other.
fn curve(start: &graphene::Rect, end: &graphene::Rect) -> gsk::Path {
    let from = (start.x() + start.width(), start.y() + start.height() / 2.0);
    let to = (end.x(), end.y() + end.height() / 2.0);
    let middle = f32::midpoint(from.0, to.0);
    let path = gsk::PathBuilder::new();
    path.move_to(from.0, from.1);
    path.cubic_to(middle, from.1, middle, to.1, to.0, to.1);
    path.to_path()
}
