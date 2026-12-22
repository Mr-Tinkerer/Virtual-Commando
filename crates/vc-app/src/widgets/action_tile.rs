// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::RefCell;

use gtk::subclass::prelude::*;
use gtk::{CompositeTemplate, glib, prelude::*};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate, glib::Properties)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/action-tile.ui")]
    #[properties(wrapper_type = super::VcActionTile)]
    pub struct VcActionTile {
        #[template_child]
        pub image: TemplateChild<gtk::Image>,
        #[template_child(id = "title")]
        pub title_label: TemplateChild<gtk::Label>,
        #[template_child(id = "description")]
        pub description_label: TemplateChild<gtk::Label>,
        #[template_child(id = "shortcut")]
        pub shortcut_label: TemplateChild<gtk::Label>,
        #[property(get, set)]
        tile_icon: RefCell<String>,
        #[property(get, set)]
        title: RefCell<String>,
        #[property(get, set)]
        description: RefCell<String>,
        /// As an accelerator, such as `<Control>n`.
        #[property(get, set)]
        shortcut: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcActionTile {
        const NAME: &'static str = "VcActionTile";
        type Type = super::VcActionTile;
        type ParentType = gtk::Button;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for VcActionTile {
        fn constructed(&self) {
            self.parent_constructed();
            let tile = self.obj();
            let bind = |from: &str, widget: &gtk::Widget, to: &str| {
                tile.bind_property(from, widget, to).sync_create().build();
            };
            bind("tile-icon", self.image.upcast_ref(), "icon-name");
            bind("title", self.title_label.upcast_ref(), "label");
            bind("description", self.description_label.upcast_ref(), "label");
            tile.bind_property("shortcut", &*self.shortcut_label, "label")
                .transform_to(|_, accelerator: String| Some(crate::shortcuts::label(&accelerator)))
                .sync_create()
                .build();
        }
    }

    impl WidgetImpl for VcActionTile {}
    impl ButtonImpl for VcActionTile {}
}

glib::wrapper! {
    /// A big button on the pages without VMs. It is greyed out as long as its
    /// action does not exist.
    pub struct VcActionTile(ObjectSubclass<imp::VcActionTile>)
        @extends gtk::Button, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}
