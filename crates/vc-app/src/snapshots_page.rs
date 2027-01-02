// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Snapshots view of a VM: a tree or a table, and next to it the selected
//! snapshot (doc 03, section 3.5).

mod card;
mod layout;
mod tree;

use std::cell::{OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{CompositeTemplate, gdk, glib};
use virtual_commando_core::{Snapshot, VmState};

#[cfg(test)]
pub use self::card::SnapshotCard;
use self::layout::layout;
use self::tree::{VcSnapshotTree, ZOOM};
use crate::library::{Status, VcVm, Work, below, watch};
use crate::logging::steps::{self, N_, Step};
use crate::logging::view::local_time;
use crate::main_view::VcMainView;
use crate::widgets::{show_progress, table::Table, while_mapped};
use crate::{format, settings, snapshot_actions};

/// There are no events for snapshots, and other programs can change them too.
const INTERVAL: Duration = Duration::from_secs(5);

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/snapshots-page.ui")]
    pub struct VcSnapshotsPage {
        #[template_child]
        pub progress: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub progress_text: TemplateChild<gtk::Label>,
        #[template_child]
        pub progress_bar: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub progress_percent: TemplateChild<gtk::Label>,
        #[template_child]
        pub stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub error_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub try_again: TemplateChild<gtk::Button>,
        #[template_child]
        pub empty_take: TemplateChild<gtk::Button>,
        #[template_child]
        pub take: TemplateChild<gtk::Button>,
        #[template_child]
        pub view_switch: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub views: TemplateChild<gtk::Stack>,
        #[template_child]
        pub tree: TemplateChild<VcSnapshotTree>,
        #[template_child]
        pub list: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub other_branches: TemplateChild<gtk::Box>,
        #[template_child]
        pub counts: TemplateChild<gtk::Label>,
        #[template_child]
        pub zoom_out: TemplateChild<gtk::Button>,
        #[template_child]
        pub zoom: TemplateChild<gtk::Label>,
        #[template_child]
        pub zoom_in: TemplateChild<gtk::Button>,
        #[template_child]
        pub fit: TemplateChild<gtk::Button>,
        #[template_child]
        pub no_picture: TemplateChild<gtk::Image>,
        #[template_child]
        pub picture: TemplateChild<gtk::Picture>,
        #[template_child]
        pub name: TemplateChild<gtk::Label>,
        #[template_child]
        pub date: TemplateChild<gtk::Label>,
        #[template_child]
        pub pills: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub description: TemplateChild<gtk::Label>,
        #[template_child]
        pub revert: TemplateChild<gtk::Button>,
        #[template_child]
        pub delete: TemplateChild<gtk::Button>,
        #[template_child]
        pub show_xml: TemplateChild<gtk::Button>,
        pub table: OnceCell<Table<Row>>,
        pub vm: OnceCell<VcVm>,
        /// The one in the side panel.
        pub selected: RefCell<Option<String>>,
        /// The one that the VM was based on the last time.
        pub current: RefCell<Option<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcSnapshotsPage {
        const NAME: &'static str = "VcSnapshotsPage";
        type Type = super::VcSnapshotsPage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            VcSnapshotTree::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcSnapshotsPage {}
    impl WidgetImpl for VcSnapshotsPage {}
    impl BinImpl for VcSnapshotsPage {}
}

glib::wrapper! {
    pub struct VcSnapshotsPage(ObjectSubclass<imp::VcSnapshotsPage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// A line of the table.
#[derive(Clone, PartialEq)]
pub struct Row {
    snapshot: Snapshot,
    /// The title of the one that it is based on.
    parent: Option<String>,
}

fn icon(snapshot: &Snapshot) -> &'static str {
    match snapshot.state {
        Some(VmState::Off) => "system-shutdown-symbolic",
        _ => "camera-photo-symbolic",
    }
}

fn date(snapshot: &Snapshot) -> String {
    let format = gettext("%b %-d, %Y at %H:%M");
    let date = snapshot.created.map(|time| local_time(time, &format));
    date.unwrap_or_else(|| gettext("Unknown date"))
}

/// Without the year if it is this one.
fn short_date(snapshot: &Snapshot) -> String {
    let Some(time) = snapshot.created else {
        return gettext("Unknown date");
    };
    let now = glib::DateTime::now_local();
    let this_year = now.and_then(|now| now.format("%Y")).unwrap_or_default();
    if local_time(time, "%Y") == this_year {
        local_time(time, &gettext("%b %-d, %H:%M"))
    } else {
        local_time(time, &gettext("%b %-d, %Y"))
    }
}

fn memory_text(snapshot: &Snapshot) -> String {
    if snapshot.has_memory {
        gettext("With Memory")
    } else {
        gettext("Disks Only")
    }
}

fn cell(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build()
}

fn pill(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["pill-label"])
        .build()
}

impl VcSnapshotsPage {
    /// Called once, right after it was created.
    pub fn set_vm(&self, vm: &VcVm) {
        let imp = self.imp();
        let _ = imp.vm.set(vm.clone());
        settings::app()
            .bind("snapshot-view", &*imp.view_switch, "active-name")
            .build();
        imp.view_switch
            .bind_property("active-name", &*imp.views, "visible-child-name")
            .sync_create()
            .build();
        self.set_up_table();
        self.set_up_tree();
        self.set_up_panel();
        imp.try_again.connect_clicked(glib::clone!(
            #[weak]
            vm,
            move |_| {
                let step = Step::new("snapshots.read", N_("Read the snapshots again"));
                step.vm(&vm).run(|| vm.read_snapshots());
            }
        ));
        for signal in ["changed", "snapshots-changed"] {
            watch(vm, signal, self, Self::update);
        }
        watch(vm, "progress", self, Self::update_progress);
        if let Some(connection) = vm.connection() {
            watch(&connection, "changed", self, Self::update);
        }
        while_mapped(self, INTERVAL, |page| {
            let vm = page.vm();
            // It reads them when it is done.
            if vm.busy().is_none() {
                vm.read_snapshots();
            }
        });
        self.update();
    }

    fn vm(&self) -> &VcVm {
        self.imp().vm.get().expect("set by set_vm()")
    }

    fn set_up_table(&self) {
        let table: Table<Row> = Table::new(&gettext("Snapshots"), |it| &it.snapshot.name);
        let name = table.column(
            "name",
            &gettext("Name"),
            |it, Row { snapshot, .. }| {
                let image = gtk::Image::from_icon_name(icon(snapshot));
                image.add_css_class("dimmed");
                it.append(&image);
                let name = cell(&snapshot.title);
                name.set_width_chars(12);
                name.set_tooltip_text(Some(&snapshot.title));
                it.append(&name);
                if snapshot.is_current {
                    let pill = pill(&gettext("Current"));
                    pill.add_css_class("accent");
                    it.append(&pill);
                }
            },
            |a, b| {
                a.snapshot
                    .title
                    .to_lowercase()
                    .cmp(&b.snapshot.title.to_lowercase())
            },
        );
        name.set_expand(true);
        let created = table.column(
            "created",
            &gettext("Created"),
            |it, Row { snapshot, .. }| it.append(&gtk::Label::new(Some(&short_date(snapshot)))),
            |a, b| a.snapshot.created.cmp(&b.snapshot.created),
        );
        table.column(
            "based-on",
            &gettext("Based On"),
            |it, row| {
                let text = cell(row.parent.as_deref().unwrap_or("—"));
                text.set_width_chars(8);
                text.set_max_width_chars(20);
                it.append(&text);
            },
            |a, b| a.parent.cmp(&b.parent),
        );
        table.column(
            "memory",
            &gettext("Memory"),
            |it, Row { snapshot, .. }| {
                let text = match snapshot.memory_size {
                    Some(size) => format::bytes(size),
                    None if snapshot.has_memory => gettext("Saved"),
                    None => gettext("Not saved"),
                };
                it.append(&gtk::Label::new(Some(&text)));
            },
            |a, b| {
                let memory = |row: &Row| (row.snapshot.has_memory, row.snapshot.memory_size);
                memory(a).cmp(&memory(b))
            },
        );
        table.view.remove_css_class("card");
        table
            .view
            .sort_by_column(Some(&created), gtk::SortType::Descending);
        table.connect_selected(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move || {
                let table = page.imp().table.get();
                if let Some(row) = table.and_then(Table::selected) {
                    page.select(&row.snapshot.name);
                }
            }
        ));
        table.connect_activated(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |row| {
                page.select(&row.snapshot.name);
                page.act(snapshot_actions::ask_to_revert);
            }
        ));
        self.imp().list.set_child(Some(&table.view));
        let _ = self.imp().table.set(table);
    }

    fn set_up_tree(&self) {
        let imp = self.imp();
        imp.tree.connect(
            "selected",
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |tree| {
                    if let Some(name) = tree.selected() {
                        page.select(&name);
                    }
                }
            ),
        );
        imp.tree.connect(
            "activated",
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.act(snapshot_actions::ask_to_revert)
            ),
        );
        imp.tree.connect(
            "zoomed",
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.update_zoom()
            ),
        );
        let tree = &*imp.tree;
        imp.zoom_out.connect_clicked(glib::clone!(
            #[weak]
            tree,
            move |_| tree.zoom_by(0.8)
        ));
        imp.zoom_in.connect_clicked(glib::clone!(
            #[weak]
            tree,
            move |_| tree.zoom_by(1.25)
        ));
        imp.fit.connect_clicked(glib::clone!(
            #[weak]
            tree,
            move |_| tree.fit()
        ));
        self.update_zoom();
    }

    fn set_up_panel(&self) {
        type Action = fn(&VcMainView, &VcVm, &Snapshot);
        let imp = self.imp();
        let actions: [(&gtk::Button, Action); 3] = [
            (&imp.revert, snapshot_actions::ask_to_revert),
            (&imp.delete, snapshot_actions::ask_to_delete),
            (&imp.show_xml, snapshot_actions::show_config),
        ];
        for (button, action) in actions {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.act(action)
            ));
        }
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = page)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete) {
                    page.act(snapshot_actions::ask_to_delete);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        self.add_controller(keys);
    }

    /// Does something with the selected one, if the VM allows that now.
    fn act(&self, action: impl Fn(&VcMainView, &VcVm, &Snapshot)) {
        let view = self.ancestor(VcMainView::static_type());
        let view = view.and_downcast::<VcMainView>();
        if let (Some(view), Some(snapshot)) = (view, self.selected())
            && self.imp().revert.is_sensitive()
        {
            action(&view, self.vm(), &snapshot);
        }
    }

    fn selected(&self) -> Option<Snapshot> {
        let selected = self.imp().selected.borrow().clone()?;
        let mut all = self.vm().snapshots()?.into_iter();
        all.find(|snapshot| snapshot.name == selected)
    }

    fn select(&self, name: &str) {
        let imp = self.imp();
        if imp.selected.replace(Some(name.to_owned())).as_deref() != Some(name) {
            self.show_selected();
        }
    }

    fn show_selected(&self) {
        let imp = self.imp();
        let selected = imp.selected.borrow().clone();
        imp.tree.select(selected.as_deref());
        if let (Some(table), Some(name)) = (imp.table.get(), &selected) {
            table.select(name);
        }
        self.update_panel();
    }

    fn update_progress(&self) {
        let imp = self.imp();
        let vm = self.vm();
        let works = [Work::Snapshot, Work::DeletingSnapshot];
        let text = vm
            .busy()
            .filter(|_| works.into_iter().any(|work| vm.is_doing(work)));
        imp.progress.set_reveal_child(text.is_some());
        if let Some(text) = text {
            imp.progress_text.set_label(&text);
            show_progress(&imp.progress_bar, vm.progress());
            let percent = imp.progress_bar.text().unwrap_or_default();
            imp.progress_percent.set_label(&percent);
        }
    }

    fn update(&self) {
        self.update_progress();
        let imp = self.imp();
        let vm = self.vm();
        let Some(all) = vm.snapshots() else {
            let error = vm.snapshots_error();
            imp.stack
                .set_visible_child_name(if error.is_some() { "error" } else { "loading" });
            if let Some(error) = error {
                let text = glib::markup_escape_text(error.summary());
                imp.error_page.set_description(Some(&text));
            }
            return;
        };
        let why_not = (vm.status() == Status::Suspended).then(|| {
            gettext("Resume it first. A suspended virtual machine can't have a snapshot.")
        });
        for button in [&imp.take, &imp.empty_take] {
            button.set_tooltip_text(why_not.as_deref());
        }

        imp.tree.set_snapshots(&all);
        if let Some(table) = imp.table.get() {
            let title = |name: &String| {
                let parent = all.iter().find(|other| other.name == *name);
                parent.map(|parent| parent.title.clone())
            };
            let rows = all.iter().map(|snapshot| Row {
                snapshot: snapshot.clone(),
                parent: snapshot.parent.as_ref().and_then(title),
            });
            table.update(&rows.collect::<Vec<_>>());
        }
        let layout = layout(&all);
        let branches = layout.branches();
        let has_others = layout.places.iter().any(|place| !place.is_on_path);
        imp.other_branches.set_visible(has_others);
        let count = all.len() as u32;
        let snapshots = ngettext("{n} snapshot", "{n} snapshots", count);
        let mut counts = snapshots.replace("{n}", &count.to_string());
        if branches > 1 {
            let text = ngettext("{n} branch", "{n} branches", branches as u32);
            counts = format!("{counts} · {}", text.replace("{n}", &branches.to_string()));
        }
        imp.counts.set_label(&counts);

        let current = all.iter().find(|snapshot| snapshot.is_current);
        let name = current.map(|snapshot| snapshot.name.clone());
        // A new one, or the one that it went back to.
        let has_moved = name.is_some() && *imp.current.borrow() != name;
        imp.current.replace(name);
        if has_moved || self.selected().is_none() {
            let next = current.or(all.last()).map(|snapshot| snapshot.name.clone());
            imp.selected.replace(next);
        }
        self.show_selected();
        for snapshot in &all {
            match vm.known_snapshot_picture(snapshot) {
                Some(picture) => imp.tree.set_picture(snapshot, picture.as_ref()),
                None => self.load_picture(snapshot.clone()),
            }
        }
        let name = if all.is_empty() { "empty" } else { "content" };
        imp.stack.set_visible_child_name(name);
    }

    fn load_picture(&self, snapshot: Snapshot) {
        let picture = self.vm().load_snapshot_picture(&snapshot);
        steps::spawn(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                let picture = picture.await;
                page.imp().tree.set_picture(&snapshot, picture.as_ref());
                page.update_panel();
            }
        ));
    }

    fn update_zoom(&self) {
        let imp = self.imp();
        let zoom = imp.tree.zoom();
        imp.zoom.set_label(&format!("{:.0} %", zoom * 100.0));
        imp.zoom_out.set_sensitive(zoom > *ZOOM.start());
        imp.zoom_in.set_sensitive(zoom < *ZOOM.end());
    }

    fn update_panel(&self) {
        let imp = self.imp();
        let vm = self.vm();
        let Some(snapshot) = self.selected() else {
            return;
        };
        let picture = vm.known_snapshot_picture(&snapshot).flatten();
        imp.picture.set_paintable(picture.as_ref());
        imp.picture.set_visible(picture.is_some());
        imp.no_picture.set_icon_name(Some(icon(&snapshot)));
        imp.name.set_label(&snapshot.title);
        let mut text = date(&snapshot);
        if let Some(size) = snapshot.memory_size {
            let size = gettext("{size} of memory").replace("{size}", &format::bytes(size));
            text = format!("{text} · {size}");
        }
        imp.date.set_label(&text);

        while let Some(pill) = imp.pills.first_child() {
            imp.pills.remove(&pill);
        }
        if snapshot.is_current {
            let pill = pill(&gettext("Current"));
            pill.add_css_class("accent");
            imp.pills.append(&pill);
        }
        imp.pills.append(&pill(&memory_text(&snapshot)));
        imp.pills.append(&pill(&if snapshot.is_external {
            gettext("External")
        } else {
            gettext("Internal")
        }));
        let all = vm.snapshots().unwrap_or_default();
        let is_child = |it: &&Snapshot| it.parent.as_ref() == Some(&snapshot.name);
        let children = all.iter().filter(is_child).count() as u32;
        if children > 0 {
            let text = ngettext("{n} child", "{n} children", children);
            let text = text.replace("{n}", &children.to_string());
            imp.pills.append(&pill(&text));
        }
        let description = snapshot.description.as_deref().unwrap_or_default();
        imp.description.set_label(description);
        imp.description.set_visible(!description.is_empty());

        // The dots tell that there is a question first.
        imp.delete
            .set_label(&if below(&all, &snapshot.name).is_empty() {
                gettext("_Delete")
            } else {
                gettext("_Delete…")
            });
        let can_revert = snapshot_actions::can_revert(vm);
        for button in [&imp.revert, &imp.delete, &imp.show_xml] {
            button.set_sensitive(can_revert);
        }
    }
}
