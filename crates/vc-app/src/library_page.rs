// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Home, which shows the VMs of every connection, and the page of a single
//! connection (doc 03, sections 3.1 and 3.1b).

mod table;

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, gio, glib};

use crate::library::{
    ConnectionState, Library, Status, VcActivity, VcConnection, VcVm, folder_key, items,
    replace_items, sort_vms, watch,
};
use crate::logging::steps::{self, N_, Step};
use crate::widgets::{VcActionTile, VcHostCard, VcVmCard};
use crate::{errors, format, providers, settings};

/// Lines under Recent Activity.
const ACTIVITY_LINES: usize = 8;

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/library-page.ui")]
    pub struct VcLibraryPage {
        #[template_child]
        pub banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub views: TemplateChild<gtk::Stack>,
        #[template_child]
        pub groups: TemplateChild<gtk::Box>,
        #[template_child]
        pub table: TemplateChild<gtk::ColumnView>,
        #[template_child]
        pub host_card: TemplateChild<VcHostCard>,
        #[template_child]
        pub activity: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub empty: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub note: TemplateChild<gtk::Label>,
        #[template_child]
        pub connecting: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub failed: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub fix: TemplateChild<gtk::Button>,
        #[template_child]
        pub retry: TemplateChild<gtk::Button>,
        #[template_child]
        pub details: TemplateChild<gtk::Button>,

        pub library: OnceCell<Rc<Library>>,
        /// `None` for Home.
        pub only: OnceCell<VcConnection>,
        /// Every VM on the page, for the table.
        pub vms: OnceCell<gio::ListStore>,
        /// The VMs of each folder in the order on the page, and those without
        /// one under `None`.
        pub group_list: RefCell<Vec<Group>>,
        pub refresh_queued: Cell<bool>,
        pub title: adw::WindowTitle,
        pub view_switch: adw::ToggleGroup,
        pub end: gtk::Box,
        pub new_vm: adw::ButtonContent,
    }

    pub struct Group {
        pub folder: Option<String>,
        pub vms: gio::ListStore,
        pub widget: gtk::Box,
        pub count: gtk::Label,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcLibraryPage {
        const NAME: &'static str = "VcLibraryPage";
        type Type = super::VcLibraryPage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            VcActionTile::ensure_type();
            VcHostCard::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcLibraryPage {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("open-vm")
                        .param_types([VcVm::static_type()])
                        .build(),
                ]
            })
        }
    }

    impl WidgetImpl for VcLibraryPage {}
    impl BinImpl for VcLibraryPage {}
}

glib::wrapper! {
    pub struct VcLibraryPage(ObjectSubclass<imp::VcLibraryPage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcLibraryPage {
    /// The page of one connection, or Home.
    pub fn new(library: &Rc<Library>, connection: Option<&VcConnection>) -> Self {
        let page: Self = glib::Object::new();
        let imp = page.imp();
        let _ = imp.library.set(Rc::clone(library));
        if let Some(connection) = connection {
            let _ = imp.only.set(connection.clone());
        }
        page.set_up_header();
        page.set_up_table();
        page.set_up_buttons();

        for connection in page.connections() {
            page.follow(&connection);
        }
        if connection.is_none() {
            library.connections().connect_items_changed(glib::clone!(
                #[weak]
                page,
                move |connections, position, _, added| {
                    for index in position..position + added {
                        if let Some(connection) = connections.item(index).and_downcast() {
                            page.follow(&connection);
                        }
                    }
                    page.queue_refresh();
                }
            ));
        }
        watch(
            library.activity().entries(),
            "items-changed",
            &page,
            Self::update_activity,
        );
        page.update_activity();
        page.refresh();
        page
    }

    pub fn connect_open_vm(&self, react: impl Fn(&VcVm) + 'static) {
        self.connect_closure(
            "open-vm",
            false,
            glib::closure_local!(move |_: Self, vm: VcVm| react(&vm)),
        );
    }

    fn open_vm(&self, vm: &VcVm) {
        self.emit_by_name::<()>("open-vm", &[vm]);
    }

    fn library(&self) -> &Rc<Library> {
        self.imp().library.get().expect("set by new()")
    }

    fn only(&self) -> Option<&VcConnection> {
        self.imp().only.get()
    }

    fn connections(&self) -> Vec<VcConnection> {
        match self.only() {
            Some(connection) => vec![connection.clone()],
            None => self.library().iter().collect(),
        }
    }

    fn follow(&self, connection: &VcConnection) {
        watch(connection, "changed", self, Self::queue_refresh);
        watch(connection, "vms-changed", self, Self::queue_refresh);
    }

    pub fn title_widget(&self) -> gtk::Widget {
        self.imp().title.clone().upcast()
    }

    /// The switch between grid and list, and a button for new VMs on the page of
    /// a connection.
    pub fn end_widget(&self) -> gtk::Widget {
        self.imp().end.clone().upcast()
    }

    /// On the smallest windows, the button for new VMs only has room for its
    /// icon.
    pub fn set_tight(&self, is_tight: bool) {
        let label = if is_tight {
            String::new()
        } else {
            gettext("_New VM")
        };
        self.imp().new_vm.set_label(&label);
    }

    fn set_up_header(&self) {
        let imp = self.imp();
        imp.end.set_spacing(6);
        if self.only().is_some() {
            imp.new_vm.set_icon_name("list-add-symbolic");
            imp.new_vm.set_use_underline(true);
            self.set_tight(false);
            let tooltip = gettext("New virtual machine on this connection");
            let button = gtk::Button::builder()
                .child(&imp.new_vm)
                .action_name("win.new-vm")
                .tooltip_text(&tooltip)
                .build();
            button.update_property(&[gtk::accessible::Property::Label(&tooltip)]);
            imp.end.append(&button);
        }
        imp.end.append(&imp.view_switch);
        for (name, icon, tooltip) in [
            ("grid", "view-grid-symbolic", gettext("Show as Grid")),
            ("list", "view-list-symbolic", gettext("Show as List")),
        ] {
            imp.view_switch.add(
                adw::Toggle::builder()
                    .name(name)
                    .icon_name(icon)
                    .tooltip(tooltip)
                    .build(),
            );
        }
        settings::app()
            .bind("vm-view", &imp.view_switch, "active-name")
            .build();
        imp.view_switch
            .bind_property("active-name", &*imp.views, "visible-child-name")
            .sync_create()
            .build();
    }

    fn set_up_table(&self) {
        let imp = self.imp();
        let vms = gio::ListStore::new::<VcVm>();
        table::set_up(&imp.table, &vms);
        imp.table.connect_activate(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |table, position| {
                let vm = table.model().and_then(|model| model.item(position));
                if let Some(vm) = vm.and_downcast() {
                    page.open_vm(&vm);
                }
            }
        ));
        let _ = imp.vms.set(vms);
    }

    fn set_up_buttons(&self) {
        let imp = self.imp();
        imp.connecting
            .set_paintable(Some(&adw::SpinnerPaintable::new(Some(&*imp.connecting))));
        imp.banner.connect_button_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.reconnect()
        ));
        imp.retry.connect_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.reconnect()
        ));
        imp.details.connect_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| {
                if let Some(error) = page.error() {
                    errors::show(&page, &error);
                }
            }
        ));
        imp.fix.connect_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| {
                let Some(id) = page.error().and_then(|error| Some(error.fix()?.id)) else {
                    return;
                };
                Step::new("fix", N_("Fix a problem")).target(id).run(|| {
                    steps::spawn(async move {
                        if providers::run_fix(page.upcast_ref(), id).await {
                            page.open_connections();
                        }
                    });
                });
            }
        ));
    }

    fn reconnect(&self) {
        let step = Step::new("connection.open", N_("Connect again"));
        step.run(|| self.open_connections());
    }

    fn open_connections(&self) {
        for connection in self.connections() {
            connection.open();
        }
    }

    fn error(&self) -> Option<virtual_commando_core::VcError> {
        self.connections()
            .iter()
            .find_map(|connection| connection.error())
    }

    /// Many VMs can change at once, for example after connecting.
    fn queue_refresh(&self) {
        if self.imp().refresh_queued.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move { page.refresh() }
        ));
    }

    fn refresh(&self) {
        let imp = self.imp();
        imp.refresh_queued.set(false);
        let connections = self.connections();
        let mut vms: Vec<VcVm> = connections
            .iter()
            .flat_map(|connection| items(connection.vms()))
            .collect();
        sort_vms(&mut vms);

        self.update_title(&vms);
        self.update_banner();
        imp.host_card.set_connection(self.host().as_ref());
        self.show_groups(&vms);
        let store = imp.vms.get().expect("set up");
        replace_items(store, &vms);

        let any = |state| connections.iter().any(|c| c.state() == state);
        let page = if !vms.is_empty() {
            "vms"
        } else if any(ConnectionState::Connecting) {
            "connecting"
        } else if any(ConnectionState::Connected) || connections.is_empty() {
            "empty"
        } else {
            "failed"
        };
        match page {
            "empty" => self.update_empty(),
            "failed" => self.update_failed(),
            _ => {}
        }
        imp.stack.set_visible_child_name(page);
    }

    /// The connection on the Host card. On Home, that is the first one that
    /// works, because the local ones share the same host.
    fn host(&self) -> Option<VcConnection> {
        let connections = self.connections();
        let connected = connections
            .iter()
            .find(|connection| connection.state() == ConnectionState::Connected);
        connected.or(connections.first()).cloned()
    }

    fn update_title(&self, vms: &[VcVm]) {
        let title = &self.imp().title;
        let Some(connection) = self.only() else {
            title.set_title(&gettext("Home"));
            return;
        };
        title.set_title(&connection.label());
        let mut parts = vec![connection.uri().to_owned(), format::vms(vms.len() as u32)];
        let running = vms
            .iter()
            .filter(|vm| vm.status() == Status::Running)
            .count();
        if running > 0 {
            parts.push(gettext("{n} running").replace("{n}", &running.to_string()));
        }
        title.set_subtitle(&parts.join(" · "));
    }

    fn update_banner(&self) {
        let connection = self
            .connections()
            .into_iter()
            .find(VcConnection::shows_old_state);
        let banner = &self.imp().banner;
        if let Some(connection) = &connection {
            banner.set_title(&connection.banner_text());
        }
        banner.set_revealed(connection.is_some());
    }

    fn update_empty(&self) {
        let imp = self.imp();
        let others = gettext(
            "VMs that you make with another libvirt tool, such as virt-manager, show up here too.",
        );
        match self.only() {
            Some(connection) => {
                imp.empty.set_icon_name(Some(connection.icon()));
                imp.empty.set_title(&connection.label());
                imp.empty.set_description(Some(&format!(
                    "{}\n{}",
                    glib::markup_escape_text(connection.uri()),
                    gettext("No virtual machines on this connection yet")
                )));
                let note = if connection.is_user_session() {
                    gettext(
                        "User VMs run as your user without a password prompt, but can't use bridged networking.",
                    )
                } else {
                    others
                };
                imp.note.set_label(&note);
            }
            None => {
                imp.empty.set_title(&gettext("No Virtual Machines Yet"));
                imp.note.set_label(&others);
            }
        }
    }

    fn update_failed(&self) {
        let imp = self.imp();
        let error = self.error();
        let closed = error.is_none();
        imp.failed.set_title(&if closed {
            gettext("Not Connected")
        } else {
            gettext("Could Not Connect")
        });
        imp.failed.set_icon_name(Some(if closed {
            "network-offline-symbolic"
        } else {
            "network-error-symbolic"
        }));
        let description = error.as_ref().map(|error| match error.fix() {
            Some(fix) => format!("{}\n{}", error.summary(), fix.text),
            None => error.summary().to_owned(),
        });
        let description = description.map(|text| glib::markup_escape_text(&text));
        imp.failed.set_description(description.as_deref());
        imp.details.set_visible(error.is_some());
        let fix = error.as_ref().and_then(|error| error.fix());
        imp.fix.set_visible(fix.is_some());
        imp.retry.set_label(&if closed {
            gettext("_Connect")
        } else {
            gettext("_Try Again")
        });
    }

    /// Home has one group. A connection has one for each folder.
    fn show_groups(&self, vms: &[VcVm]) {
        let imp = self.imp();
        let folder_of = |vm: &VcVm| match self.only() {
            Some(_) => vm.with(|vm| vm.folder.clone()),
            None => None,
        };
        let mut folders: Vec<Option<String>> = vms.iter().map(folder_of).collect();
        // VMs without a folder come last.
        folders.sort_by_cached_key(|folder| {
            let name = folder.as_deref().map(folder_key);
            (folder.is_none(), name)
        });
        folders.dedup();
        let has_folders = folders.iter().any(Option::is_some);

        let mut groups = imp.group_list.borrow_mut();
        groups.retain(|group| {
            let keep = folders.contains(&group.folder);
            if !keep {
                imp.groups.remove(&group.widget);
            }
            keep
        });
        let mut previous: Option<gtk::Box> = None;
        for folder in folders {
            let position = groups.iter().position(|group| group.folder == folder);
            let position = position.unwrap_or_else(|| {
                groups.push(self.new_group(folder.clone()));
                imp.groups.append(&groups[groups.len() - 1].widget);
                groups.len() - 1
            });
            let group = &groups[position];
            imp.groups
                .reorder_child_after(&group.widget, previous.as_ref());
            previous = Some(group.widget.clone());

            let members: Vec<VcVm> = vms
                .iter()
                .filter(|vm| folder_of(vm) == folder)
                .cloned()
                .collect();
            group.count.set_label(&members.len().to_string());
            replace_items(&group.vms, &members);
            if let Some(heading) = group.widget.first_child() {
                heading.set_visible(has_folders || self.only().is_none());
            }
        }
    }

    fn new_group(&self, folder: Option<String>) -> imp::Group {
        let title = match (&folder, self.only()) {
            (Some(folder), _) => folder.clone(),
            (None, Some(_)) => gettext("Not in a Folder"),
            (None, None) => gettext("Virtual Machines"),
        };
        let vms = gio::ListStore::new::<VcVm>();
        let grid = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .min_children_per_line(1)
            .max_children_per_line(6)
            .column_spacing(16)
            .row_spacing(16)
            .build();
        grid.update_property(&[gtk::accessible::Property::Label(&title)]);
        let page = self.downgrade();
        grid.bind_model(Some(&vms), move |vm| {
            let vm = vm.downcast_ref::<VcVm>().expect("a VM");
            let card = VcVmCard::new(vm);
            card.connect_clicked(glib::clone!(
                #[strong]
                page,
                #[weak]
                vm,
                move || {
                    if let Some(page) = page.upgrade() {
                        page.open_vm(&vm);
                    }
                }
            ));
            // Only the card itself takes the focus.
            gtk::FlowBoxChild::builder()
                .child(&card)
                .focusable(false)
                .build()
                .upcast()
        });

        let count = gtk::Label::builder().css_classes(["dimmed"]).build();
        let heading = gtk::Box::builder().spacing(8).build();
        if folder.is_some() {
            heading.append(&gtk::Image::from_icon_name("folder-symbolic"));
        }
        heading.append(
            &gtk::Label::builder()
                .label(&title)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading"])
                .build(),
        );
        heading.append(&count);
        heading.append(
            &gtk::Box::builder()
                .hexpand(true)
                .valign(gtk::Align::Center)
                .css_classes(["group-line"])
                .build(),
        );
        let widget = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();
        widget.append(&heading);
        widget.append(&grid);
        imp::Group {
            folder,
            vms,
            widget,
            count,
        }
    }

    fn update_activity(&self) {
        let list = &self.imp().activity;
        // `remove_all()` would take the placeholder too.
        while let Some(row) = list.row_at_index(0) {
            list.remove(&row);
        }
        let entries: Vec<VcActivity> = items(self.library().activity().entries());
        let ours = entries
            .iter()
            .filter(|entry| self.only().is_none_or(|only| only.uri() == entry.uri()));
        for entry in ours.take(ACTIVITY_LINES) {
            let row = gtk::Box::builder()
                .spacing(12)
                .margin_start(14)
                .margin_end(14)
                .margin_top(10)
                .margin_bottom(10)
                .build();
            let icon = gtk::Image::from_icon_name(entry.icon());
            icon.add_css_class("dimmed");
            row.append(&icon);
            row.append(
                &gtk::Label::builder()
                    .label(entry.text())
                    .xalign(0.0)
                    .hexpand(true)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .build(),
            );
            row.append(
                &gtk::Label::builder()
                    .label(entry.time())
                    .css_classes(["dimmed", "caption", "numeric"])
                    .build(),
            );
            let row = gtk::ListBoxRow::builder()
                .child(&row)
                .activatable(false)
                .focusable(false)
                .build();
            list.append(&row);
        }
    }
}
