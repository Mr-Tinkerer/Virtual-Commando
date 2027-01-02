// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Shows the operating system of a new VM, and lets the user choose another one
//! from a list with logos that is as wide as the row.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};
use virtual_commando_libvirt::osinfo::OsInfo;

use super::os_search::Words;
use super::pages::short_name;
use crate::widgets::VcOsTile;

/// Of the list, in pixels.
const LIST_HEIGHT: i32 = 340;
/// How much narrower the content of the popover is than the row on each side, in
/// pixels. The card around the row is a bit wider than the row.
const PADDING: i32 = 4;

/// One line of the list.
struct Entry {
    /// `None` is for when nobody knows it.
    os: Option<OsInfo>,
    words: Words,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcOsRow {
        pub tile: VcOsTile,
        pub spinner: adw::Spinner,
        pub popover: gtk::Popover,
        pub search: gtk::SearchEntry,
        pub scroller: gtk::ScrolledWindow,
        pub pages: gtk::Stack,
        pub list: gtk::ListView,
        pub entries: OnceCell<gio::ListStore>,
        pub filter: gtk::CustomFilter,
        /// Whether some system fits the search as a whole.
        pub is_whole: Rc<Cell<bool>>,
        /// The ID of the system that the row shows.
        pub current: RefCell<Option<String>>,
        pub is_busy: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcOsRow {
        const NAME: &'static str = "VcOsRow";
        type Type = super::VcOsRow;
        type ParentType = adw::ActionRow;
    }

    impl ObjectImpl for VcOsRow {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("chosen")
                        .param_types([glib::BoxedAnyObject::static_type()])
                        .build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_up();
        }

        fn dispose(&self) {
            self.popover.unparent();
        }
    }

    impl WidgetImpl for VcOsRow {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            // GTK ignores a new size that is asked for in here.
            let row = self.obj().downgrade();
            glib::idle_add_local_once(move || {
                if let Some(row) = row.upgrade() {
                    row.fit_width();
                }
            });
            self.popover.present();
        }
    }
    impl ListBoxRowImpl for VcOsRow {}
    impl PreferencesRowImpl for VcOsRow {}
    impl ActionRowImpl for VcOsRow {
        fn activate(&self) {
            self.obj().open();
        }
    }
}

glib::wrapper! {
    pub struct VcOsRow(ObjectSubclass<imp::VcOsRow>)
        @extends adw::ActionRow, adw::PreferencesRow, gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcOsRow {
    fn set_up(&self) {
        let imp = self.imp();
        self.set_use_markup(false);
        self.set_activatable(true);
        imp.tile.add_css_class("medium");
        self.add_prefix(&imp.tile);
        imp.spinner.set_visible(false);
        self.add_prefix(&imp.spinner);
        let arrow = gtk::Image::from_icon_name("pan-down-symbolic");
        arrow.set_accessible_role(gtk::AccessibleRole::Presentation);
        self.add_suffix(&arrow);
        self.update_property(&[gtk::accessible::Property::HasPopup(true)]);

        let hint = gettext("Search, such as “win11”, “rhel 9” or “arch”");
        imp.search.set_placeholder_text(Some(&hint));
        imp.scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        imp.scroller.set_min_content_height(LIST_HEIGHT);
        imp.scroller.set_child(Some(&imp.list));
        imp.pages.add_named(&imp.scroller, Some("list"));
        let nothing = gtk::Label::builder()
            .label(gettext("No system with this name"))
            .wrap(true)
            .css_classes(["dimmed"])
            .build();
        imp.pages.add_named(&nothing, Some("nothing"));
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        content.append(&imp.search);
        content.append(&imp.pages);
        imp.popover.set_child(Some(&content));
        imp.popover.set_has_arrow(false);
        imp.popover.set_position(gtk::PositionType::Bottom);
        imp.popover.add_css_class("os-list");
        imp.popover.set_parent(self);
        self.set_up_list();
        self.set_up_search();
    }

    fn set_up_list(&self) {
        let imp = self.imp();
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let line = gtk::Box::builder().spacing(12).build();
            line.append(&VcOsTile::default());
            let name = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            line.append(&name);
            line.append(&gtk::Image::from_icon_name("object-select-symbolic"));
            let item = item.downcast_ref::<gtk::ListItem>().expect("a line");
            item.set_child(Some(&line));
        });
        let weak = self.downgrade();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a line");
            let object = item.item().and_downcast::<glib::BoxedAnyObject>();
            let object = object.expect("an entry");
            let entry = object.borrow::<Entry>();
            let tile = item.child().and_then(|line| line.first_child());
            let tile = tile.and_downcast::<VcOsTile>().expect("made above");
            let name = tile.next_sibling().and_downcast::<gtk::Label>();
            let name = name.expect("made above");
            let text = short_name(entry.os.as_ref());
            let id = entry.os.as_ref().map(|os| os.id.as_str());
            tile.set_os(id, &text);
            name.set_label(&text);
            item.set_accessible_label(&text);
            if let (Some(row), Some(check)) = (weak.upgrade(), name.next_sibling()) {
                check.set_visible(row.imp().current.borrow().as_deref() == id);
            }
        });
        let entries = gio::ListStore::new::<glib::BoxedAnyObject>();
        entries.append(&glib::BoxedAnyObject::new(Entry {
            os: None,
            words: Words::default(),
        }));
        imp.filter.set_filter_func(glib::clone!(
            #[weak(rename_to = search)]
            imp.search,
            #[strong(rename_to = is_whole)]
            imp.is_whole,
            #[upgrade_or]
            true,
            move |object| {
                let object = object.downcast_ref::<glib::BoxedAnyObject>();
                let text = search.text();
                let fits = |words: &Words| {
                    if is_whole.get() {
                        words.fit_whole(&text)
                    } else {
                        words.fit_words(&text)
                    }
                };
                text.trim().is_empty()
                    || object.is_some_and(|object| fits(&object.borrow::<Entry>().words))
            }
        ));
        let found = gtk::FilterListModel::new(Some(entries.clone()), Some(imp.filter.clone()));
        let _ = imp.entries.set(entries);
        found.connect_items_changed(glib::clone!(
            #[weak(rename_to = pages)]
            imp.pages,
            move |found, _, _, _| {
                let page = if found.n_items() == 0 {
                    "nothing"
                } else {
                    "list"
                };
                pages.set_visible_child_name(page);
            }
        ));
        imp.list
            .set_model(Some(&gtk::SingleSelection::new(Some(found))));
        imp.list.set_factory(Some(&factory));
        imp.list.set_single_click_activate(true);
        imp.list
            .update_property(&[gtk::accessible::Property::Label(&gettext(
                "Operating systems",
            ))]);
        imp.list.connect_activate(glib::clone!(
            #[weak(rename_to = row)]
            self,
            move |_, position| row.choose(position)
        ));
    }

    fn set_up_search(&self) {
        let imp = self.imp();
        imp.search.connect_changed(glib::clone!(
            #[weak(rename_to = row)]
            self,
            move |_| {
                let imp = row.imp();
                let text = imp.search.text();
                let mut entries = imp.entries.get().into_iter().flat_map(|all| all.iter());
                imp.is_whole.set(entries.any(|entry| {
                    let entry: glib::BoxedAnyObject = entry.expect("nothing changes it here");
                    entry.borrow::<Entry>().words.fit_whole(&text)
                }));
                imp.filter.changed(gtk::FilterChange::Different);
                if row.n_found() > 0 {
                    imp.list.scroll_to(0, gtk::ListScrollFlags::SELECT, None);
                }
            }
        ));
        imp.search.connect_activate(glib::clone!(
            #[weak(rename_to = row)]
            self,
            move |_| {
                let selection = row.imp().list.model();
                let selection = selection.and_downcast::<gtk::SingleSelection>();
                row.choose(selection.expect("set up").selected());
            }
        ));
        imp.search.connect_stop_search(glib::clone!(
            #[weak(rename_to = popover)]
            imp.popover,
            move |_| popover.popdown()
        ));
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = list)]
            imp.list,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key != gdk::Key::Down {
                    return glib::Propagation::Proceed;
                }
                list.grab_focus();
                glib::Propagation::Stop
            }
        ));
        imp.search.add_controller(keys);
    }

    fn entries(&self) -> &gio::ListStore {
        self.imp().entries.get().expect("set up")
    }

    pub fn n_found(&self) -> u32 {
        self.imp().list.model().map_or(0, |found| found.n_items())
    }

    /// Makes the list as wide as the row.
    fn fit_width(&self) {
        if let Some(content) = self.imp().popover.child() {
            content.set_size_request((self.width() - 2 * PADDING).max(0), -1);
        }
    }

    /// Shows the whole list, with the current system in view.
    pub fn open(&self) {
        let imp = self.imp();
        if imp.is_busy.get() {
            return;
        }
        imp.search.set_text("");
        // The check marks are only set when a line is shown.
        let factory = imp.list.factory();
        imp.list.set_factory(None::<&gtk::ListItemFactory>);
        imp.list.set_factory(factory.as_ref());
        self.fit_width();
        imp.popover.popup();
        imp.search.grab_focus();
        let current = imp.current.borrow();
        let position = self
            .entries()
            .iter::<glib::BoxedAnyObject>()
            .position(|it| {
                let Ok(object) = it else { return false };
                let entry = object.borrow::<Entry>();
                entry.os.as_ref().map(|os| &os.id) == current.as_ref()
            });
        let position = position.unwrap_or_default() as u32;
        imp.list
            .scroll_to(position, gtk::ListScrollFlags::SELECT, None);
    }

    fn choose(&self, position: u32) {
        let imp = self.imp();
        let object = imp.list.model().and_then(|found| found.item(position));
        let Some(object) = object.and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        imp.popover.popdown();
        self.emit_by_name::<()>("chosen", &[&object]);
    }

    /// `react` gets what the user chose, or `None` if they don't know it.
    pub fn connect_chosen(&self, react: impl Fn(Option<OsInfo>) + 'static) {
        let react = Rc::new(react);
        self.connect_closure(
            "chosen",
            false,
            glib::closure_local!(move |_: Self, object: glib::BoxedAnyObject| {
                react(object.borrow::<Entry>().os.clone());
            }),
        );
    }

    pub fn set_systems(&self, systems: &Arc<Vec<OsInfo>>) {
        let entries: Vec<_> = systems
            .iter()
            .map(|os| {
                glib::BoxedAnyObject::new(Entry {
                    words: Words::of(os),
                    os: Some(os.clone()),
                })
            })
            .collect();
        let list = self.entries();
        // The first one is that nobody knows it.
        list.splice(1, list.n_items() - 1, &entries);
    }

    pub fn show(&self, os: Option<&OsInfo>, title: &str, subtitle: &str, is_busy: bool) {
        let imp = self.imp();
        imp.current.replace(os.map(|os| os.id.clone()));
        imp.tile
            .set_os(os.map(|os| os.id.as_str()), &short_name(os));
        self.set_title(title);
        self.set_subtitle(subtitle);
        imp.is_busy.set(is_busy);
        imp.spinner.set_visible(is_busy);
        imp.tile.set_visible(!is_busy);
    }
}
