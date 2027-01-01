// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::RefCell;

use gettextrs::gettext;
use gtk::subclass::prelude::*;
use gtk::{CompositeTemplate, glib, prelude::*};

use super::graph::{Data, LineColor, VcGraph};
use crate::library::watch;

/// What a card shows.
#[derive(Clone, Debug)]
pub struct Graph {
    pub data: Data,
    /// The name of each line, if there are several.
    pub names: Vec<String>,
    /// Below the title, if there is only one line.
    pub note: String,
    pub note_tooltip: Option<String>,
    /// How a value is written.
    pub format: fn(f64) -> String,
    /// Whether the host never told any value.
    pub is_unknown: bool,
}

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate, glib::Properties)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/graph-card.ui")]
    #[properties(wrapper_type = super::VcGraphCard)]
    pub struct VcGraphCard {
        #[template_child(id = "title")]
        pub title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub value: TemplateChild<gtk::Label>,
        #[template_child]
        pub legend: TemplateChild<gtk::Box>,
        #[template_child]
        pub scale: TemplateChild<gtk::Label>,
        #[template_child]
        pub graph: TemplateChild<VcGraph>,
        #[property(get, set)]
        title: RefCell<String>,
        pub shown: RefCell<Option<Graph>>,
        /// The texts below the title, with the color of their lines.
        pub keys: RefCell<Vec<(Option<LineColor>, gtk::Label)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcGraphCard {
        const NAME: &'static str = "VcGraphCard";
        type Type = super::VcGraphCard;
        type ParentType = gtk::Box;

        fn class_init(klass: &mut Self::Class) {
            VcGraph::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for VcGraphCard {
        fn constructed(&self) {
            self.parent_constructed();
            let card = self.obj();
            card.bind_property("title", &*self.title_label, "label")
                .sync_create()
                .build();
            watch(&*self.graph, "hovered", &*card, super::VcGraphCard::update);
        }
    }

    impl WidgetImpl for VcGraphCard {}
    impl BoxImpl for VcGraphCard {}
}

glib::wrapper! {
    /// A graph with its current value, or the one that the mouse points at.
    pub struct VcGraphCard(ObjectSubclass<imp::VcGraphCard>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl VcGraphCard {
    pub fn show(&self, graph: Graph) {
        self.imp().graph.show(graph.data.clone());
        self.imp().shown.replace(Some(graph));
        self.update();
    }

    fn update(&self) {
        let imp = self.imp();
        let shown = imp.shown.borrow();
        let Some(Graph {
            data,
            names,
            note,
            note_tooltip,
            format,
            is_unknown,
        }) = &*shown
        else {
            return;
        };
        let hovered = imp.graph.hovered();
        let index = hovered.or(data.ages.len().checked_sub(1));
        let value = |line: usize| *data.lines[line].values.get(index?)?;
        let values: Vec<_> = (0..data.lines.len()).filter_map(value).collect();
        let text = |value: Option<f64>| value.map_or_else(|| "–".to_owned(), format);
        let sum = (!values.is_empty()).then(|| values.iter().sum::<f64>());
        let current = if *is_unknown {
            gettext("Unknown")
        } else {
            text(sum)
        };
        imp.value.set_label(&current);
        imp.value.set_tooltip_text(
            is_unknown
                .then(|| gettext("The host cannot measure this"))
                .as_deref(),
        );

        if names.is_empty() {
            self.show_keys(&[(None, note.clone())]);
        } else {
            let keys: Vec<_> = (0..)
                .zip(names)
                .map(|(line, name)| {
                    let key = match is_unknown {
                        true => name.clone(),
                        false => format!("{name} {}", text(value(line))),
                    };
                    (Some(data.lines[line].color), key)
                })
                .collect();
            self.show_keys(&keys);
        }
        imp.legend.set_tooltip_text(note_tooltip.as_deref());

        let scale = match hovered {
            Some(index) => gettext("{n} s ago").replace("{n}", &format!("{:.0}", data.ages[index])),
            None if *is_unknown => String::new(),
            None => format(data.max),
        };
        imp.scale.set_label(&scale);
        let top = hovered.is_none().then(|| gettext("The top of the graph"));
        imp.scale.set_tooltip_text(top.as_deref());
        // What a screen reader says about the picture.
        let label = format!("{}: {current}", self.title());
        imp.graph
            .update_property(&[gtk::accessible::Property::Label(&label)]);
    }

    fn show_keys(&self, new: &[(Option<LineColor>, String)]) {
        let imp = self.imp();
        let mut keys = imp.keys.borrow_mut();
        let has_same_colors =
            keys.len() == new.len() && keys.iter().zip(new).all(|((old, _), (new, _))| old == new);
        if !has_same_colors {
            while let Some(child) = imp.legend.first_child() {
                imp.legend.remove(&child);
            }
            keys.clear();
            for (color, _) in new {
                let label = gtk::Label::builder()
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "dimmed", "numeric"])
                    .build();
                let key = gtk::Box::new(gtk::Orientation::Horizontal, 5);
                if let Some(color) = color {
                    let line = gtk::Box::builder()
                        .valign(gtk::Align::Center)
                        .css_classes(["graph-key", color.css_class()])
                        .build();
                    key.append(&line);
                }
                key.append(&label);
                imp.legend.append(&key);
                keys.push((*color, label));
            }
        }
        for ((_, label), (_, text)) in keys.iter().zip(new) {
            label.set_label(text);
        }
    }
}
