// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{Cell, RefCell};

use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, prelude::*};

/// The colors of the lines, chosen so that two in one graph can be told apart
/// by everyone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineColor {
    #[default]
    Blue,
    Purple,
    Green,
    Orange,
}

impl LineColor {
    pub fn css_class(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Green => "green",
            Self::Orange => "orange",
        }
    }

    /// The same as in `style.css`.
    fn rgba(self, is_dark: bool) -> gdk::RGBA {
        let (light, dark) = match self {
            Self::Blue => ("#3584e4", "#4a90e8"),
            Self::Purple => ("#9141ac", "#c061cb"),
            Self::Green => ("#26a269", "#26a269"),
            Self::Orange => ("#e66100", "#e66100"),
        };
        let color = if is_dark { dark } else { light };
        gdk::RGBA::parse(color).expect("a valid color")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub color: LineColor,
    /// One for each time. `None` leaves a gap.
    pub values: Vec<Option<f64>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Data {
    /// Seconds before now, from old to new.
    pub ages: Vec<f64>,
    /// The first one is filled.
    pub lines: Vec<Line>,
    /// The value at the top.
    pub max: f64,
    /// How many seconds fit in.
    pub span: f64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcGraph {
        pub data: RefCell<Data>,
        /// Where the mouse is.
        pub pointer: Cell<Option<f64>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcGraph {
        const NAME: &'static str = "VcGraph";
        type Type = super::VcGraph;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("graph");
            klass.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for VcGraph {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: std::sync::OnceLock<Vec<glib::subclass::Signal>> =
                std::sync::OnceLock::new();
            // The mouse points at another time.
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("hovered").build()])
        }

        fn constructed(&self) {
            self.parent_constructed();
            let graph = self.obj();
            graph.set_overflow(gtk::Overflow::Hidden);
            let motion = gtk::EventControllerMotion::new();
            let point = |graph: &super::VcGraph, x: Option<f64>| {
                graph.imp().pointer.set(x);
                graph.queue_draw();
                graph.emit_by_name::<()>("hovered", &[]);
            };
            motion.connect_enter(glib::clone!(
                #[weak]
                graph,
                move |_, x, _| point(&graph, Some(x))
            ));
            motion.connect_motion(glib::clone!(
                #[weak]
                graph,
                move |_, x, _| point(&graph, Some(x))
            ));
            motion.connect_leave(glib::clone!(
                #[weak]
                graph,
                move |_| point(&graph, None)
            ));
            graph.add_controller(motion);
            adw::StyleManager::default().connect_dark_notify(glib::clone!(
                #[weak]
                graph,
                move |_| graph.queue_draw()
            ));
        }
    }

    impl WidgetImpl for VcGraph {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let graph = self.obj();
            let (width, height) = (graph.width() as f32, graph.height() as f32);
            let data = self.data.borrow();
            let is_dark = adw::StyleManager::default().is_dark();
            let mut dim = graph.color();
            dim.set_alpha(dim.alpha() * 0.1);
            for share in [0.0, 0.5, 1.0] {
                let y = (share * (height - 1.0)).round();
                snapshot.append_color(&dim, &graphene::Rect::new(0.0, y, width, 1.0));
            }
            let place = |index: usize, value: f64| {
                // Half of the line must not be cut off.
                let room = height - 3.0;
                let share = (value / data.max).clamp(0.0, 1.0) as f32;
                (data.x(index, width), 1.5 + room * (1.0 - share))
            };
            let stroke = gsk::Stroke::new(2.0);
            stroke.set_line_join(gsk::LineJoin::Round);
            stroke.set_line_cap(gsk::LineCap::Round);
            for (number, line) in data.lines.iter().enumerate() {
                let color = line.color.rgba(is_dark);
                let parts = line.values.split(Option::is_none);
                let mut start = 0;
                for part in parts {
                    let points: Vec<_> = (start..)
                        .zip(part.iter().flatten())
                        .map(|(index, value)| place(index, *value))
                        .collect();
                    start += part.len() + 1;
                    let (Some(first), Some(last)) = (points.first(), points.last()) else {
                        continue;
                    };
                    let path = |is_area: bool| {
                        let path = gsk::PathBuilder::new();
                        path.move_to(first.0, first.1);
                        for (x, y) in &points[1..] {
                            path.line_to(*x, *y);
                        }
                        if is_area {
                            path.line_to(last.0, height);
                            path.line_to(first.0, height);
                            path.close();
                        }
                        path.to_path()
                    };
                    if number == 0 {
                        let mut light = color;
                        light.set_alpha(0.15);
                        snapshot.append_fill(&path(true), gsk::FillRule::Winding, &light);
                    }
                    snapshot.append_stroke(&path(false), &stroke, &color);
                }
            }
            let Some(index) = graph.hovered() else { return };
            let mut line = graph.color();
            line.set_alpha(line.alpha() * 0.5);
            let x = data.x(index, width).round().min(width - 1.0);
            snapshot.append_color(&line, &graphene::Rect::new(x, 0.0, 1.0, height));
            for line in &data.lines {
                if let Some(Some(value)) = line.values.get(index) {
                    let (x, y) = place(index, *value);
                    let dot = gsk::PathBuilder::new();
                    dot.add_circle(&graphene::Point::new(x, y), 4.0);
                    let color = line.color.rgba(is_dark);
                    snapshot.append_fill(&dot.to_path(), gsk::FillRule::Winding, &color);
                }
            }
        }
    }
}

glib::wrapper! {
    /// Lines over the last seconds. `VcGraphCard` has the numbers.
    pub struct VcGraph(ObjectSubclass<imp::VcGraph>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Data {
    fn x(&self, index: usize, width: f32) -> f32 {
        width * (1.0 - (self.ages[index] / self.span) as f32)
    }
}

impl VcGraph {
    pub fn show(&self, data: Data) {
        if *self.imp().data.borrow() != data {
            self.imp().data.replace(data);
            self.queue_draw();
        }
    }

    /// The time that the mouse points at, as an index.
    pub fn hovered(&self) -> Option<usize> {
        let pointer = self.imp().pointer.get()? as f32;
        let data = self.imp().data.borrow();
        let width = self.width() as f32;
        let distance = |index: &usize| (data.x(*index, width) - pointer).abs();
        let indexes = 0..data.ages.len();
        indexes.min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }
}

/// A round number above `value` for the top of a graph, in binary units.
pub fn round_up(value: f64) -> f64 {
    const LEAST: f64 = 64.0 * 1024.0;
    let mut unit = 1.0;
    while unit * 1024.0 <= value {
        unit *= 1024.0;
    }
    let steps = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1024.0];
    let step = steps.into_iter().find(|step| step * unit >= value);
    (step.unwrap_or(1024.0) * unit).max(LEAST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_is_a_round_number() {
        const KIB: f64 = 1024.0;
        for (value, top) in [
            (0.0, 64.0 * KIB),
            (100.0 * KIB, 100.0 * KIB),
            (101.0 * KIB, 200.0 * KIB),
            (1000.0 * KIB, KIB * KIB),
            (1.5 * KIB * KIB, 2.0 * KIB * KIB),
        ] {
            assert_eq!(round_up(value), top);
        }
    }
}
