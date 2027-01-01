// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Storage page (doc 03, section 3.9): all storage pools, and the volumes
//! in the selected one.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use virtual_commando_core::VcError;
use virtual_commando_libvirt::{PoolState, VolumeRole, VolumeState};
use virtual_commando_xml::{DiskFormat, PoolType};

use super::table::{Table, code, dot, pill, short_text, text};
use super::{
    Frame, add_button, call, confirm, find_vms, heading, is_local, show_xml, stack_when_narrow,
    storage_dialogs, toast,
};
use crate::library::{Library, VcConnection, VcVm, watch};
use crate::logging::steps::{self, N_, Step};
use crate::widgets::{VcMeter, VcOsTile, while_mapped};
use crate::{errors, format};

/// There are no events for volumes.
const INTERVAL: Duration = Duration::from_secs(3);
/// Reading a slow pool may take up at most one part in this many of the time.
const SHARE: u32 = 10;
const POOLS_WIDTH: i32 = 184;

/// A line of the table.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub volume: VolumeState,
    vms: Vec<VcVm>,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcStoragePage {
        pub connection: OnceCell<VcConnection>,
        pub library: OnceCell<Rc<Library>>,
        pub(in super::super) frame: OnceCell<Frame>,
        pub start: OnceCell<gtk::Button>,
        pub end: gtk::Box,
        pub actions: gio::SimpleActionGroup,
        pub list: gtk::ListBox,
        pub title: OnceCell<gtk::Label>,
        pub summary: gtk::Label,
        pub new_volume: OnceCell<gtk::Button>,
        /// The volumes, or why there are none.
        pub stack: gtk::Stack,
        pub failed: adw::StatusPage,
        pub table: OnceCell<Table<Row>>,
        /// In the order of `list`.
        pub pools: RefCell<Vec<PoolState>>,
        /// The volumes of the pool with this UUID.
        pub volumes: RefCell<Option<(String, Vec<VolumeState>)>>,
        /// The UUIDs of the pools that something is being done with.
        pub busy: RefCell<HashSet<String>>,
        /// A new pool that gets selected when it is in the list.
        pub wanted: RefCell<Option<String>>,
        /// The app itself changes the list.
        pub is_showing: Cell<bool>,
        pub is_reading: Cell<bool>,
        pub read_again: Cell<bool>,
        pub is_reading_volumes: Cell<bool>,
        pub read_volumes_again: Cell<bool>,
        /// A slow pool gets a break.
        pub next: Cell<Option<Instant>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcStoragePage {
        const NAME: &'static str = "VcStoragePage";
        type Type = super::VcStoragePage;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for VcStoragePage {}
    impl WidgetImpl for VcStoragePage {}
    impl BinImpl for VcStoragePage {}
}

glib::wrapper! {
    pub struct VcStoragePage(ObjectSubclass<imp::VcStoragePage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn pool_type(kind: Option<&PoolType>) -> String {
    match kind {
        Some(PoolType::Directory) => gettext("Directory"),
        Some(PoolType::FileSystem) => gettext("File system"),
        Some(PoolType::NetworkFileSystem) => gettext("Network folder"),
        Some(PoolType::Lvm) => "LVM".into(),
        Some(PoolType::Disk) => gettext("Disk"),
        Some(PoolType::Iscsi | PoolType::IscsiDirect) => "iSCSI".into(),
        Some(PoolType::Scsi) => "SCSI".into(),
        Some(PoolType::Multipath) => "Multipath".into(),
        Some(PoolType::Rbd) => "RBD".into(),
        Some(PoolType::Zfs) => "ZFS".into(),
        Some(PoolType::Gluster) => "Gluster".into(),
        Some(other) => other.to_string(),
        None => gettext("Unknown"),
    }
}

fn role_name(role: VolumeRole) -> String {
    match role {
        VolumeRole::Disk => gettext("Disk"),
        VolumeRole::BaseImage => gettext("Base image"),
        VolumeRole::SnapshotDisk => gettext("Snapshot disk"),
        VolumeRole::SnapshotMemory => gettext("Snapshot memory"),
        VolumeRole::SavedState => gettext("Saved state"),
        VolumeRole::Nvram => "NVRAM".into(),
        VolumeRole::TpmState => gettext("TPM state"),
        VolumeRole::IsoImage => gettext("ISO image"),
        VolumeRole::CloudInitSeed => gettext("Cloud-init seed"),
        VolumeRole::Unknown => gettext("Unknown"),
    }
}

fn role_icon(role: VolumeRole) -> &'static str {
    match role {
        VolumeRole::Disk | VolumeRole::BaseImage => "drive-harddisk-symbolic",
        VolumeRole::SnapshotDisk | VolumeRole::SnapshotMemory => "camera-photo-symbolic",
        VolumeRole::SavedState => "document-save-symbolic",
        VolumeRole::Nvram => "application-x-firmware-symbolic",
        VolumeRole::TpmState => "dialog-password-symbolic",
        VolumeRole::IsoImage | VolumeRole::CloudInitSeed => "media-optical-symbolic",
        VolumeRole::Unknown => "text-x-generic-symbolic",
    }
}

/// Whether nobody would miss it. ISO images are used only now and then, and
/// nobody knows what the unknown files are for.
fn is_unused(volume: &VolumeState) -> bool {
    let can_tell = !matches!(
        volume.role,
        VolumeRole::IsoImage | VolumeRole::CloudInitSeed | VolumeRole::Unknown
    );
    can_tell && volume.vms.is_empty() && volume.overlays.is_empty()
}

/// For the log, which knows how to hide paths.
fn target(volume: &VolumeState) -> &str {
    volume
        .definition
        .path()
        .unwrap_or("a volume without a path")
}

impl VcStoragePage {
    pub fn new(connection: &VcConnection, library: &Rc<Library>) -> Self {
        let page: Self = glib::Object::new();
        let imp = page.imp();
        let _ = imp.connection.set(connection.clone());
        let _ = imp.library.set(Rc::clone(library));
        page.set_up_actions();
        page.set_up_header();
        page.set_up_content();
        // Reading the volumes makes such an event too, so it must not read
        // them again.
        watch(connection, "storage-changed", &page, Self::read);
        watch(connection, "changed", &page, Self::read);
        while_mapped(&page, INTERVAL, |page| {
            page.read();
            let next = page.imp().next.get();
            if next.is_none_or(|next| next <= Instant::now()) {
                page.read_volumes();
            }
        });
        page
    }

    pub fn connection(&self) -> &VcConnection {
        self.imp().connection.get().expect("set by new()")
    }

    pub fn start_widget(&self) -> gtk::Widget {
        let start = self.imp().start.get().expect("set by new()");
        start.clone().upcast()
    }

    pub fn end_widget(&self) -> gtk::Widget {
        self.imp().end.clone().upcast()
    }

    pub(super) fn table(&self) -> &Table<Row> {
        self.imp().table.get().expect("set by new()")
    }

    pub fn pools(&self) -> Vec<PoolState> {
        self.imp().pools.borrow().clone()
    }

    /// The selected one.
    pub fn pool(&self) -> Option<PoolState> {
        let index = self.imp().list.selected_row()?.index();
        let pools = self.imp().pools.borrow();
        pools.get(usize::try_from(index).ok()?).cloned()
    }

    /// What is in the selected pool.
    pub fn volumes(&self) -> Vec<VolumeState> {
        let volumes = self.imp().volumes.borrow();
        volumes.iter().flat_map(|(_, all)| all.clone()).collect()
    }

    fn set_up_actions(&self) {
        let add = |name: &str, react: fn(&Self, &PoolState)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, _| {
                    if let Some(pool) = page.pool() {
                        react(&page, &pool);
                    }
                }
            ));
            self.imp().actions.add_action(&action);
        };
        add("start", Self::start);
        add("stop", Self::stop);
        add("refresh", Self::refresh);
        add("delete", Self::delete);
        add("xml", |page, pool| {
            let step = Step::new("pool.xml", N_("Show the XML of a storage pool"));
            step.target(&pool.name)
                .run(|| show_xml(page, &pool.name, &pool.definition.xml()));
        });
        let autostart = gio::SimpleAction::new_stateful("autostart", None, &false.to_variant());
        autostart.connect_activate(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_, _| {
                if let Some(pool) = page.pool() {
                    page.toggle_autostart(&pool);
                }
            }
        ));
        self.imp().actions.add_action(&autostart);

        let volumes = gio::SimpleActionGroup::new();
        let add = |name: &str, react: fn(&Self, &PoolState, &VolumeState)| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            action.connect_activate(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, name| {
                    let name = name.and_then(glib::Variant::str).unwrap_or_default();
                    let mut volumes = page.volumes().into_iter();
                    let volume = volumes.find(|volume| volume.name() == name);
                    if let Some((pool, volume)) = page.pool().zip(volume) {
                        react(&page, &pool, &volume);
                    }
                }
            ));
            volumes.add_action(&action);
        };
        add("resize", |page, pool, volume| {
            let step = Step::new("volume.open-resize", N_("Open Resize Volume"));
            step.target(target(volume))
                .run(|| storage_dialogs::resize(page, pool, volume));
        });
        add("clone", |page, pool, volume| {
            let step = Step::new("volume.open-clone", N_("Open Clone Volume"));
            step.target(target(volume))
                .run(|| storage_dialogs::clone(page, pool, volume));
        });
        add("move", |page, pool, volume| {
            let step = Step::new("volume.open-move", N_("Open Move Volume"));
            step.target(target(volume))
                .run(|| storage_dialogs::move_to(page, pool, volume));
        });
        add("wipe", |page, pool, volume| {
            let step = Step::new("volume.open-wipe", N_("Open Wipe Volume"));
            step.target(target(volume))
                .run(|| storage_dialogs::wipe(page, pool, volume));
        });
        add("delete", |page, pool, volume| {
            let step = Step::new("volume.open-delete", N_("Open Delete Volume"));
            step.target(target(volume))
                .run(|| storage_dialogs::delete(page, pool, volume));
        });
        add("xml", |page, _, volume| {
            let step = Step::new("volume.xml", N_("Show the XML of a volume"));
            step.target(target(volume))
                .run(|| show_xml(page, volume.name(), &volume.definition.xml()));
        });
        self.insert_action_group("volume", Some(&volumes));
    }

    pub fn add(&self) {
        storage_dialogs::add_pool(self);
    }

    fn set_up_header(&self) {
        let imp = self.imp();
        let add = add_button(
            &gettext("_Add Pool"),
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move || {
                    let step = Step::new("pool.add", N_("Open Add Pool"));
                    step.run(|| page.add());
                }
            ),
        );
        let _ = imp.start.set(add);
        let refresh = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text(gettext("Refresh"))
            .action_name("pool.refresh")
            .build();
        refresh.update_property(&[gtk::accessible::Property::Label(&gettext("Refresh"))]);
        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some(&gettext("_Start")), Some("pool.start"));
        section.append(Some(&gettext("S_top")), Some("pool.stop"));
        section.append(
            Some(&gettext("Start with the _Host")),
            Some("pool.autostart"),
        );
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some(&gettext("Show _XML")), Some("pool.xml"));
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some(&gettext("_Delete…")), Some("pool.delete"));
        menu.append_section(None, &section);
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(gettext("The selected storage pool"))
            .menu_model(&menu)
            .build();
        imp.end.append(&refresh);
        imp.end.append(&more);
        // The buttons are in the header bar, which is not inside this page.
        imp.end.insert_action_group("pool", Some(&imp.actions));
        self.insert_action_group("pool", Some(&imp.actions));
    }

    fn update_actions(&self) {
        let imp = self.imp();
        let pool = self.pool();
        let is_free = pool
            .as_ref()
            .is_some_and(|pool| !imp.busy.borrow().contains(&pool.uuid));
        let is = |fits: fn(&PoolState) -> bool| is_free && pool.as_ref().is_some_and(fits);
        for (name, is_enabled) in [
            ("start", is(|pool| !pool.active)),
            ("stop", is(|pool| pool.active)),
            ("refresh", is(|pool| pool.active)),
            ("autostart", is(|pool| pool.persistent)),
            ("delete", is_free),
            ("xml", pool.is_some()),
        ] {
            let action = imp.actions.lookup_action(name);
            if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
                action.set_enabled(is_enabled);
                if name == "autostart" {
                    action.set_state(&is(|pool| pool.autostart).to_variant());
                }
            }
        }
        if let Some(button) = imp.new_volume.get() {
            button.set_sensitive(is(|pool| pool.active && can_make_volumes(pool)));
        }
    }

    fn set_up_content(&self) {
        let imp = self.imp();
        imp.list.set_selection_mode(gtk::SelectionMode::Browse);
        imp.list.set_css_classes(&["boxed-list", "pool-list"]);
        imp.list.set_valign(gtk::Align::Start);
        imp.list
            .update_property(&[gtk::accessible::Property::Label(&gettext("Storage pools"))]);
        imp.list.connect_row_selected(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_, _| {
                if !page.imp().is_showing.get() {
                    page.pool_selected();
                }
            }
        ));
        let pools = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .width_request(POOLS_WIDTH)
            .build();
        pools.append(&heading(&gettext("Pools")));
        pools.append(&imp.list);

        let columns = gtk::Box::builder()
            .spacing(18)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(18)
            .margin_end(18)
            .build();
        columns.append(&pools);
        columns.append(&self.new_volumes_part());
        let content = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&columns)
            .build();
        let content = stack_when_narrow(&content, &columns, 760);
        let empty = adw::StatusPage::builder()
            .icon_name("drive-harddisk-symbolic")
            .title(gettext("No Storage Pools"))
            .description(gettext(
                "A storage pool is a place for disk images, such as a folder.",
            ))
            .build();
        let frame = Frame::new(self.connection(), content.upcast_ref(), &empty);
        self.set_child(Some(&frame.root));
        let _ = imp.frame.set(frame);
        self.update_actions();
    }

    fn new_volumes_part(&self) -> gtk::Box {
        let imp = self.imp();
        let title = heading("");
        imp.summary.set_xalign(0.0);
        imp.summary.set_wrap(true);
        imp.summary.set_css_classes(&["dimmed", "caption"]);
        let texts = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        texts.append(&title);
        texts.append(&imp.summary);
        let _ = imp.title.set(title);
        let new = gtk::Button::with_mnemonic(&gettext("_New Volume"));
        new.set_valign(gtk::Align::Center);
        new.connect_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| {
                if let Some(pool) = page.pool() {
                    let step = Step::new("volume.new", N_("Open New Volume"));
                    step.target(&pool.name)
                        .run(|| storage_dialogs::new_volume(&page, &pool));
                }
            }
        ));
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        header.append(&texts);
        header.append(&new);
        let _ = imp.new_volume.set(new);

        let start = gtk::Button::builder()
            .label(gettext("_Start"))
            .use_underline(true)
            .halign(gtk::Align::Center)
            .action_name("pool.start")
            .css_classes(["pill", "suggested-action"])
            .build();
        let stopped = adw::StatusPage::builder()
            .icon_name("media-playback-stop-symbolic")
            .title(gettext("This Pool Is Not Running"))
            .description(gettext("Start it to see what is in it."))
            .child(&start)
            .css_classes(["compact"])
            .build();
        let empty = adw::StatusPage::builder()
            .icon_name("folder-symbolic")
            .title(gettext("No Volumes"))
            .description(gettext("There is nothing in this storage pool yet."))
            .css_classes(["compact"])
            .build();
        imp.failed.set_icon_name(Some("dialog-warning-symbolic"));
        imp.failed
            .set_title(&gettext("Could Not Read This Storage Pool"));
        imp.failed.add_css_class("compact");
        let table = self.new_table();
        imp.stack.set_vhomogeneous(false);
        let loading = adw::Spinner::builder().height_request(120).build();
        imp.stack.add_named(&loading, Some("loading"));
        imp.stack.add_named(&stopped, Some("stopped"));
        imp.stack.add_named(&empty, Some("empty"));
        imp.stack.add_named(&imp.failed, Some("failed"));
        imp.stack.add_named(&table.scrolled(), Some("volumes"));
        let _ = imp.table.set(table);

        let part = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .hexpand(true)
            .build();
        part.append(&header);
        part.append(&imp.stack);
        part
    }

    fn new_table(&self) -> Table<Row> {
        // Images are below the one that they are based on.
        let table: Table<Row> = Table::new_tree(
            &gettext("Volumes"),
            |row| row.volume.name(),
            |row| row.volume.base.as_deref(),
        );
        table.view.add_css_class("dense");
        let name = table.column(
            "name",
            &gettext("Name"),
            |cell, row| {
                let icon = gtk::Image::from_icon_name(role_icon(row.volume.role));
                icon.add_css_class("dimmed");
                cell.append(&icon);
                let name = text(row.volume.name());
                name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                name.set_width_chars(12);
                name.set_tooltip_text(row.volume.definition.path());
                cell.append(&name);
            },
            |a, b| {
                let name = |row: &Row| row.volume.name().to_lowercase();
                name(a).cmp(&name(b))
            },
        );
        name.set_expand(true);
        table.column(
            "type",
            &gettext("Type"),
            |cell, row| cell.append(&short_text(&role_name(row.volume.role))),
            |a, b| role_name(a.volume.role).cmp(&role_name(b.volume.role)),
        );
        table.column(
            "format",
            &gettext("Format"),
            |cell, row| {
                let format = row.volume.definition.format();
                cell.append(&code(format.as_ref().map_or("—", DiskFormat::as_str)));
            },
            |a, b| {
                let format = |row: &Row| row.volume.definition.format();
                let name = |row: &Row| format(row).map(|it| it.as_str().to_owned());
                name(a).cmp(&name(b))
            },
        );
        let size = |bytes: Option<u64>| {
            let label = short_text(&bytes.map_or_else(|| "—".into(), format::bytes));
            label.add_css_class("numeric");
            label
        };
        table.column(
            "capacity",
            &gettext("Capacity"),
            move |cell, row| cell.append(&size(row.volume.definition.capacity())),
            |a, b| {
                let capacity = |row: &Row| row.volume.definition.capacity();
                capacity(a).cmp(&capacity(b))
            },
        );
        table.column(
            "on-disk",
            &gettext("On Disk"),
            move |cell, row| cell.append(&size(row.volume.definition.allocation())),
            |a, b| {
                let allocation = |row: &Row| row.volume.definition.allocation();
                allocation(a).cmp(&allocation(b))
            },
        );
        table.column("used-by", &gettext("Used By"), fill_users, |a, b| {
            users_order(a).cmp(&users_order(b))
        });
        table.menu_column(
            |_, _| {},
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                #[upgrade_or_default]
                move |row| page.volume_menu(&row.volume)
            ),
        );
        table.keep_columns("volume-columns");
        table
    }

    fn volume_menu(&self, volume: &VolumeState) -> gio::Menu {
        let menu = gio::Menu::new();
        let is_file = volume.is_file();
        let can_move = is_file
            && is_local(self.connection())
            && self.pool().as_ref().is_some_and(can_make_volumes)
            && !matches!(volume.role, VolumeRole::SavedState | VolumeRole::TpmState);
        let sections = [
            vec![
                (gettext("_Resize…"), "volume.resize", is_file),
                (gettext("_Clone…"), "volume.clone", is_file),
                (gettext("_Move to Another Pool…"), "volume.move", can_move),
            ],
            vec![(gettext("Show _XML"), "volume.xml", true)],
            vec![
                (gettext("_Wipe…"), "volume.wipe", is_file),
                (gettext("_Delete…"), "volume.delete", is_file),
            ],
        ];
        for items in sections {
            let section = gio::Menu::new();
            for (label, action, fits) in items {
                let item = gio::MenuItem::new(Some(&label), None);
                // An action that does not exist is gray.
                let action = if fits { action } else { "volume.none" };
                item.set_action_and_target_value(Some(action), Some(&volume.name().to_variant()));
                section.append_item(&item);
            }
            menu.append_section(None, &section);
        }
        menu
    }

    /// Reads the list of pools again.
    pub fn read(&self) {
        let imp = self.imp();
        if !self.is_mapped() || self.connection().provider().is_none() {
            return;
        }
        if imp.is_reading.replace(true) {
            imp.read_again.set(true);
            return;
        }
        let pools = call(self.connection(), |libvirt| libvirt.storage_pools());
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                let pools = pools.await;
                let imp = page.imp();
                imp.is_reading.set(false);
                let count = pools.as_ref().map(Vec::len).map_err(Clone::clone);
                if let Ok(pools) = pools {
                    page.show_pools(pools);
                }
                let frame = imp.frame.get().expect("set by new()");
                frame.show(&gettext("Could Not Read the Storage Pools"), &count);
                if imp.read_again.take() {
                    page.read();
                }
            }
        ));
    }

    fn show_pools(&self, new: Vec<PoolState>) {
        let imp = self.imp();
        let selected = self.pool();
        let old = imp.pools.replace(new.clone());
        let is_same_list =
            old.len() == new.len() && old.iter().zip(&new).all(|(old, new)| old.uuid == new.uuid);
        let wanted = imp
            .wanted
            .borrow_mut()
            .take_if(|uuid| new.iter().any(|pool| pool.uuid == *uuid));
        if is_same_list {
            for ((index, old), new) in (0..).zip(&old).zip(&new) {
                if let Some(row) = imp.list.row_at_index(index).filter(|_| old != new) {
                    row.set_child(Some(&pool_card(new)));
                }
            }
        } else {
            imp.is_showing.set(true);
            imp.list.remove_all();
            for pool in &new {
                let row = gtk::ListBoxRow::builder().child(&pool_card(pool)).build();
                imp.list.append(&row);
            }
            imp.is_showing.set(false);
        }
        if !is_same_list || wanted.is_some() {
            let uuid = wanted.or(selected.as_ref().map(|pool| pool.uuid.clone()));
            let index = uuid.and_then(|uuid| new.iter().position(|pool| pool.uuid == uuid));
            let index = i32::try_from(index.unwrap_or(0)).unwrap_or(0);
            imp.is_showing.set(true);
            imp.list.select_row(imp.list.row_at_index(index).as_ref());
            imp.is_showing.set(false);
        }
        let now = self.pool();
        let state = |pool: &Option<PoolState>| {
            let pool = pool.as_ref();
            pool.map(|pool| (pool.uuid.clone(), pool.active))
        };
        if state(&now) == state(&selected) {
            self.update_actions();
        } else {
            self.pool_selected();
        }
    }

    fn pool_selected(&self) {
        let imp = self.imp();
        self.update_actions();
        imp.next.set(None);
        let Some(pool) = self.pool() else { return };
        let is_other = |(uuid, _): &(String, _)| *uuid != pool.uuid;
        if imp.volumes.borrow().as_ref().is_none_or(is_other) || !pool.active {
            imp.volumes.take();
        }
        let title = gettext("Volumes in “{name}”").replace("{name}", &pool.name);
        imp.title.get().expect("set by new()").set_label(&title);
        if pool.active {
            if imp.volumes.borrow().is_none() {
                imp.summary.set_label("");
                imp.stack.set_visible_child_name("loading");
            }
            self.read_volumes();
        } else {
            imp.summary.set_label("");
            imp.stack.set_visible_child_name("stopped");
        }
    }

    /// Reads the volumes of the selected pool again.
    pub fn read_volumes(&self) {
        let imp = self.imp();
        let Some(pool) = self.pool().filter(|pool| pool.active && self.is_mapped()) else {
            return;
        };
        if imp.is_reading_volumes.replace(true) {
            // The answer can be for another pool, or too old.
            imp.read_volumes_again.set(true);
            return;
        }
        let start = Instant::now();
        let volumes = call(self.connection(), |it| it.pool_volumes(&pool.uuid));
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                let volumes = volumes.await;
                let imp = page.imp();
                imp.is_reading_volumes.set(false);
                imp.next.set(Some(Instant::now() + start.elapsed() * SHARE));
                let is_shown = |now: PoolState| now.uuid == pool.uuid && now.active;
                if page.pool().is_some_and(is_shown) {
                    page.show_volumes(pool.uuid, volumes);
                }
                if imp.read_volumes_again.take() {
                    page.read_volumes();
                }
            }
        ));
    }

    fn show_volumes(&self, uuid: String, volumes: Result<Vec<VolumeState>, VcError>) {
        let imp = self.imp();
        let volumes = match volumes {
            Ok(volumes) => volumes,
            Err(error) => {
                // The call has logged it.
                let text = glib::markup_escape_text(error.summary());
                imp.failed.set_description(Some(&text));
                imp.summary.set_label("");
                imp.stack.set_visible_child_name("failed");
                return;
            }
        };
        let count = u32::try_from(volumes.len()).unwrap_or(u32::MAX);
        let text = ngettext("{n} volume", "{n} volumes", count);
        let mut summary = text.replace("{n}", &count.to_string());
        let unused = volumes.iter().filter(|volume| is_unused(volume)).count();
        if unused > 0 {
            let text = gettext("{n} not used by any VM");
            summary = format!("{summary} · {}", text.replace("{n}", &unused.to_string()));
        }
        imp.summary.set_label(&summary);
        let rows: Vec<_> = volumes
            .iter()
            .map(|volume| Row {
                vms: find_vms(self.connection(), &volume.vms),
                volume: volume.clone(),
            })
            .collect();
        self.table().update(&rows);
        let name = if rows.is_empty() { "empty" } else { "volumes" };
        imp.stack.set_visible_child_name(name);
        imp.volumes.replace(Some((uuid, volumes)));
    }

    /// Selects a new pool as soon as the page knows it.
    pub fn show_next(&self, uuid: String) {
        self.imp().wanted.replace(Some(uuid));
        self.read();
    }

    pub fn add_job(&self, job: virtual_commando_core::job::JobHandle) {
        let library = self.imp().library.get().expect("set by new()");
        library.jobs().add(job, None);
    }

    /// Waits for `work` on a pool, and shows its error under `heading`. The
    /// result says whether it worked.
    fn run(
        &self,
        pool: &PoolState,
        heading: &str,
        work: impl Future<Output = Result<(), VcError>> + 'static,
    ) -> glib::JoinHandle<bool> {
        let uuid = pool.uuid.clone();
        let heading = heading.replace("{name}", &pool.name);
        self.imp().busy.borrow_mut().insert(uuid.clone());
        self.update_actions();
        steps::spawn(glib::clone!(
            #[strong(rename_to = page)]
            self,
            async move {
                let result = work.await;
                page.imp().busy.borrow_mut().remove(&uuid);
                page.update_actions();
                page.read();
                page.read_volumes();
                if let Err(error) = &result {
                    errors::show_with_heading(&page, &heading, error);
                }
                result.is_ok()
            }
        ))
    }

    fn start(&self, pool: &PoolState) {
        let step = Step::new("pool.start", N_("Start a storage pool"));
        step.target(&pool.name).run(|| {
            let work = call(self.connection(), |it| it.start_pool(&pool.uuid));
            self.run(pool, &gettext("Could Not Start “{name}”"), work);
        });
    }

    fn refresh(&self, pool: &PoolState) {
        let step = Step::new("pool.refresh", N_("Refresh a storage pool"));
        step.target(&pool.name).run(|| {
            let work = call(self.connection(), |it| it.refresh_pool(&pool.uuid));
            self.run(pool, &gettext("Could Not Refresh “{name}”"), work);
        });
    }

    fn toggle_autostart(&self, pool: &PoolState) {
        let is_on = !pool.autostart;
        let step = Step::new("pool.autostart", N_("Change a storage pool's autostart"));
        let step = step.target(&pool.name);
        step.answer(if is_on { "on" } else { "off" }).run(|| {
            let work = call(self.connection(), |it| {
                it.set_pool_autostart(&pool.uuid, is_on)
            });
            self.run(pool, &gettext("Could Not Change the Automatic Start"), work);
        });
    }

    fn stop(&self, pool: &PoolState) {
        let mut body = gettext(
            "Its files stay, and running virtual machines keep working. The app can't show or use its volumes until it starts again.",
        );
        if !pool.persistent {
            let more = gettext("It is a temporary storage pool, so it will be gone after that.");
            body = format!("{body} {more}");
        }
        let step = Step::new("pool.stop", N_("Stop a storage pool"));
        confirm(
            self,
            step.target(&pool.name),
            &gettext("Stop “{name}”?").replace("{name}", &pool.name),
            &body,
            &gettext("_Stop"),
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                #[strong]
                pool,
                move || {
                    let work = call(page.connection(), |it| it.stop_pool(&pool.uuid));
                    page.run(&pool, &gettext("Could Not Stop “{name}”"), work);
                }
            ),
        );
    }

    fn delete(&self, pool: &PoolState) {
        let body = match pool.definition.path() {
            Some(path) => {
                gettext("The files in {path} stay where they are.").replace("{path}", path)
            }
            None => gettext("Its volumes stay where they are."),
        };
        let step = Step::new("pool.delete", N_("Delete a storage pool"));
        confirm(
            self,
            step.target(&pool.name),
            &gettext("Delete the Storage Pool “{name}”?").replace("{name}", &pool.name),
            &body,
            &gettext("_Delete"),
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                #[strong]
                pool,
                move || {
                    let work = call(page.connection(), |it| it.delete_pool(&pool.uuid));
                    let is_done = page.run(&pool, &gettext("Could Not Delete “{name}”"), work);
                    let name = pool.name.clone();
                    let page = page.clone();
                    glib::spawn_future_local(async move {
                        if is_done.await.unwrap_or(false) {
                            let text = gettext("The storage pool “{name}” was deleted");
                            toast(&page, &text.replace("{name}", &name));
                        }
                    });
                }
            ),
        );
    }
}

/// Others need more than a name and a size.
pub fn can_make_volumes(pool: &PoolState) -> bool {
    matches!(
        pool.definition.kind(),
        Some(PoolType::Directory | PoolType::FileSystem | PoolType::NetworkFileSystem)
    )
}

/// Volumes with a VM come first, by the names of the VMs.
fn users_order(row: &Row) -> (bool, Vec<String>, bool, &[String]) {
    let names = row.vms.iter().map(|vm| vm.display_name().to_lowercase());
    let volume = &row.volume;
    let is_free = volume.vms.is_empty();
    (
        is_free,
        names.collect(),
        !is_unused(volume),
        &volume.overlays,
    )
}

fn fill_users(cell: &gtk::Box, row: &Row) {
    let count = row.volume.vms.len();
    match row.vms.as_slice() {
        [vm] if count == 1 => {
            let tile = VcOsTile::default();
            tile.set_vm(vm);
            cell.append(&tile);
            let name = text(&vm.display_name());
            name.set_width_chars(8);
            name.set_max_width_chars(20);
            cell.append(&name);
        }
        vms if count > 0 => {
            let label = short_text(&format::vms(u32::try_from(count).unwrap_or(u32::MAX)));
            let names: Vec<_> = vms.iter().map(VcVm::display_name).collect();
            label.set_tooltip_text(Some(&names.join("\n")));
            cell.append(&label);
        }
        _ if is_unused(&row.volume) => {
            let pill = pill(&gettext("Not used by any VM"));
            pill.add_css_class("unused");
            cell.append(&pill);
        }
        _ => {
            let label = if let Some(overlay) = row.volume.overlays.first() {
                let label = text(&gettext("Needed by {file}").replace("{file}", overlay));
                label.set_max_width_chars(24);
                label.set_tooltip_text(Some(&row.volume.overlays.join("\n")));
                label
            } else {
                short_text(&gettext("No VM"))
            };
            label.add_css_class("dimmed");
            cell.append(&label);
        }
    }
}

fn pool_card(pool: &PoolState) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    title.append(&gtk::Image::from_icon_name("drive-harddisk-symbolic"));
    let name = heading(&pool.name);
    name.set_hexpand(true);
    title.append(&name);
    title.append(&dot(pool.active));
    card.append(&title);
    let definition = &pool.definition;
    let kind = pool_type(definition.kind().as_ref());
    let place = definition.path().map(|path| format!("{kind} · {path}"));
    let place = text(place.as_ref().unwrap_or(&kind));
    place.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    place.set_tooltip_text(definition.path());
    place.add_css_class("dimmed");
    place.add_css_class("caption");
    card.append(&place);
    let used = definition.capacity().filter(|all| pool.active && *all > 0);
    if let Some(all) = used {
        // What else is on that file system takes up space too.
        let used = definition
            .available()
            .map_or(definition.allocation().unwrap_or(0), |free| {
                all.saturating_sub(free)
            });
        let fraction = used as f64 / all as f64;
        let meter: VcMeter = glib::Object::builder()
            .property("title", gettext("Used"))
            .build();
        meter.add_css_class("caption");
        meter.show(Some((fraction, format::usage(used, all))));
        meter.warn_when_full(fraction);
        card.append(&meter);
    }
    card
}
