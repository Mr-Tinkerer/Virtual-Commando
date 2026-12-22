// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::RefCell;

use gtk::subclass::prelude::*;
use gtk::{CompositeTemplate, glib, prelude::*};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate, glib::Properties)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/meter.ui")]
    #[properties(wrapper_type = super::VcMeter)]
    pub struct VcMeter {
        #[template_child(id = "title")]
        pub title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub value: TemplateChild<gtk::Label>,
        #[template_child]
        pub bar: TemplateChild<gtk::ProgressBar>,
        #[property(get, set)]
        title: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcMeter {
        const NAME: &'static str = "VcMeter";
        type Type = super::VcMeter;
        type ParentType = gtk::Box;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for VcMeter {
        fn constructed(&self) {
            self.parent_constructed();
            let meter = self.obj();
            meter
                .bind_property("title", &*self.title_label, "label")
                .sync_create()
                .build();
            // Names the bar for screen readers.
            let label = self.title_label.upcast_ref::<gtk::Accessible>();
            self.bar
                .update_relation(&[gtk::accessible::Relation::LabelledBy(&[label])]);
        }
    }

    impl WidgetImpl for VcMeter {}
    impl BoxImpl for VcMeter {}
}

glib::wrapper! {
    /// A labelled bar that shows how full something is.
    pub struct VcMeter(ObjectSubclass<imp::VcMeter>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl VcMeter {
    /// `fraction` is between 0 and 1. Hides the meter when it is not known.
    pub fn show(&self, value: Option<(f64, String)>) {
        self.set_visible(value.is_some());
        if let Some((fraction, text)) = value {
            self.imp().bar.set_fraction(fraction);
            self.imp().value.set_label(&text);
        }
    }

    /// Turns amber and then red when it gets full.
    pub fn warn_when_full(&self, fraction: f64) {
        let bar = &self.imp().bar;
        bar.remove_css_class("warning");
        bar.remove_css_class("error");
        if fraction > 0.85 {
            bar.add_css_class("error");
        } else if fraction > 0.6 {
            bar.add_css_class("warning");
        }
    }
}
