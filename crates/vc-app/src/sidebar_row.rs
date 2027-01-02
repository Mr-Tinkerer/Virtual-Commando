// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! One line of the library tree.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{CompositeTemplate, gdk, glib, gsk};

use crate::group_actions::VmGroup;
use crate::library::{ConnectionState, LibraryTree, Node, VcConnection, VcTreeItem, VcVm, items};
use crate::logging::steps::{N_, Step};
use crate::main_view::VcMainView;
use crate::sidebar::VcSidebar;
use crate::widgets::{VcOsTile, set_dot_class, set_status_class};
use crate::{folders, labels, vm_actions};

/// The width of one level, as set in `style.css`.
const INDENT: f32 = 16.0;

/// What a drag carries.
#[derive(Clone, Debug, glib::Boxed)]
#[boxed_type(name = "VcDraggedVms")]
struct DraggedVms(Vec<VcVm>);

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/sidebar-row.ui")]
    pub struct VcSidebarRow {
        #[template_child]
        pub expander: TemplateChild<gtk::TreeExpander>,
        #[template_child]
        pub icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub tile: TemplateChild<VcOsTile>,
        #[template_child]
        pub title: TemplateChild<gtk::Label>,
        #[template_child]
        pub subtitle: TemplateChild<gtk::Label>,
        #[template_child]
        pub detail: TemplateChild<gtk::Label>,
        #[template_child]
        pub spinner: TemplateChild<adw::Spinner>,
        #[template_child]
        pub reconnect: TemplateChild<gtk::Button>,
        #[template_child]
        pub dot: TemplateChild<gtk::Box>,
        #[template_child]
        pub new_vm: TemplateChild<gtk::Button>,

        pub item: RefCell<Option<VcTreeItem>>,
        pub vm_signals: OnceCell<glib::SignalGroup>,
        pub connection_signals: OnceCell<glib::SignalGroup>,
        pub expanded_handler: RefCell<Option<(gtk::TreeListRow, glib::SignalHandlerId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcSidebarRow {
        const NAME: &'static str = "VcSidebarRow";
        type Type = super::VcSidebarRow;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("sidebar-row");
            VcOsTile::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcSidebarRow {
        fn constructed(&self) {
            self.parent_constructed();
            let row = self.obj();
            let vm_signals = glib::SignalGroup::new::<VcVm>();
            vm_signals.connect_closure(
                "changed",
                false,
                glib::closure_local!(
                    #[watch]
                    row,
                    move |_: VcVm| row.update()
                ),
            );
            let _ = self.vm_signals.set(vm_signals);
            let connection_signals = glib::SignalGroup::new::<VcConnection>();
            for signal in ["changed", "host-changed"] {
                connection_signals.connect_closure(
                    signal,
                    false,
                    glib::closure_local!(
                        #[watch]
                        row,
                        move |_: VcConnection| row.update()
                    ),
                );
            }
            let _ = self.connection_signals.set(connection_signals);
            row.set_up_dragging();

            self.reconnect.connect_clicked(glib::clone!(
                #[weak]
                row,
                move |_| {
                    if let Some(Node::Connection(connection)) = row.node() {
                        let step = Step::new("connection.open", N_("Connect again"));
                        step.target(connection.uri()).run(|| connection.open());
                    }
                }
            ));
        }
    }

    impl WidgetImpl for VcSidebarRow {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.obj().draw_guides(snapshot);
            self.parent_snapshot(snapshot);
        }
    }

    impl BinImpl for VcSidebarRow {}
}

glib::wrapper! {
    pub struct VcSidebarRow(ObjectSubclass<imp::VcSidebarRow>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for VcSidebarRow {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl VcSidebarRow {
    pub fn bind(&self, row: &gtk::TreeListRow, tree: &Rc<LibraryTree>) {
        let imp = self.imp();
        let item = row.item().and_downcast::<VcTreeItem>().expect("our item");
        imp.expander.set_list_row(Some(row));
        imp.expander
            .set_indent_for_icon(!matches!(item.node(), Node::Home));

        let (vm, connection) = match item.node() {
            Node::Vm(vm) => (Some(vm), None),
            Node::Connection(connection)
            | Node::Networks(connection)
            | Node::Storage(connection) => (None, Some(connection)),
            Node::Home | Node::Logs | Node::Folder(..) | Node::Empty(_) => (None, None),
        };
        imp.vm_signals.get().expect("constructed").set_target(vm);
        let connection_signals = imp.connection_signals.get().expect("constructed");
        connection_signals.set_target(connection);

        let handler = row.connect_expanded_notify(glib::clone!(
            #[weak]
            tree,
            #[weak]
            item,
            move |row| {
                // The search expands everything. GTK also says that a
                // row is not expanded any more when it leaves the list. It
                // can't expand then either.
                if !tree.is_searching() && row.is_expandable() {
                    item.set_collapsed(!row.is_expanded());
                }
            }
        ));
        imp.expanded_handler.replace(Some((row.clone(), handler)));
        imp.item.replace(Some(item));
        self.update();
    }

    pub fn unbind(&self) {
        let imp = self.imp();
        if let Some((row, handler)) = imp.expanded_handler.take() {
            row.disconnect(handler);
        }
        imp.vm_signals
            .get()
            .expect("constructed")
            .set_target(None::<&VcVm>);
        imp.connection_signals
            .get()
            .expect("constructed")
            .set_target(None::<&VcConnection>);
        imp.expander.set_list_row(None);
        imp.item.take();
    }

    /// Whether it is only text, which cannot be selected.
    pub fn is_note(&self) -> bool {
        matches!(self.node(), Some(Node::Empty(_)))
    }

    /// The VMs that a menu of this row is about, if that is not only one: those
    /// that show in this folder, or the selected ones if this is one of them.
    pub fn group(&self) -> Option<VmGroup> {
        let item = self.imp().item.borrow();
        let item = item.as_ref()?;
        match item.node() {
            Node::Folder(connection, name) => {
                let vms = items::<VcTreeItem>(item.children()?).into_iter();
                let vms = vms.filter_map(|item| match item.node() {
                    Node::Vm(vm) => Some(vm.clone()),
                    _ => None,
                });
                Some(VmGroup {
                    folder: Some((connection.clone(), name.clone())),
                    vms: vms.collect(),
                })
            }
            Node::Vm(vm) => {
                let vms = self.selected_with(vm);
                (vms.len() > 1).then_some(VmGroup { folder: None, vms })
            }
            _ => None,
        }
    }

    /// `vm` of this row, and all other selected ones if it is selected too.
    fn selected_with(&self, vm: &VcVm) -> Vec<VcVm> {
        let sidebar = self.ancestor(VcSidebar::static_type());
        let sidebar = sidebar.and_downcast::<VcSidebar>();
        let vms = sidebar.map(|sidebar| sidebar.selected_vms());
        vms.filter(|vms| vms.contains(vm))
            .unwrap_or_else(|| vec![vm.clone()])
    }

    /// What a drag that starts here carries.
    fn dragged(&self) -> Vec<VcVm> {
        let Some(Node::Vm(vm)) = self.node() else {
            return Vec::new();
        };
        let mut vms = self.selected_with(&vm);
        if !vms.iter().all(vm_actions::is_ready) {
            vms.clear();
        }
        vms
    }

    /// VMs can be dragged into a folder and out of it.
    fn set_up_dragging(&self) {
        let source = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        source.connect_prepare(glib::clone!(
            #[weak(rename_to = row)]
            self,
            #[upgrade_or]
            None,
            move |_, _, _| {
                let vms = row.dragged();
                if vms.is_empty() {
                    return None;
                }
                let value = DraggedVms(vms).to_value();
                Some(gdk::ContentProvider::for_value(&value))
            }
        ));
        source.connect_drag_begin(glib::clone!(
            #[weak(rename_to = row)]
            self,
            move |_, drag| {
                let vms = row.dragged();
                if !vms.is_empty()
                    && let Ok(icon) = gtk::DragIcon::for_drag(drag).downcast::<gtk::DragIcon>()
                {
                    icon.set_child(Some(&drag_icon(&vms)));
                }
            }
        ));
        self.add_controller(source);

        let target = gtk::DropTarget::new(DraggedVms::static_type(), gdk::DragAction::MOVE);
        target.connect_accept(glib::clone!(
            #[weak(rename_to = row)]
            self,
            #[upgrade_or]
            false,
            move |_, drop| {
                let content = drop.drag().map(|drag| drag.content());
                let vms = content.and_then(|it| it.value(DraggedVms::static_type()).ok());
                let vms = vms.and_then(|vms| vms.get::<DraggedVms>().ok());
                vms.is_some_and(|vms| row.folder_for(&vms.0).is_some())
            }
        ));
        target.connect_drop(glib::clone!(
            #[weak(rename_to = row)]
            self,
            #[upgrade_or]
            false,
            move |_, vms, _, _| {
                let vms = vms.get::<DraggedVms>();
                vms.is_ok_and(|vms| row.take(&vms.0))
            }
        ));
        self.add_controller(target);
    }

    /// The folder that `vms` move to when they are dropped here, which is empty
    /// for none. A VM stands for the folder that it is in.
    fn folder_for(&self, vms: &[VcVm]) -> Option<String> {
        let (connection, folder) = match self.node()? {
            Node::Folder(connection, name) => (connection, name),
            Node::Vm(other) => {
                let folder = other.with(|vm| vm.folder.clone());
                (other.connection()?, folder.unwrap_or_default())
            }
            Node::Connection(connection) => (connection, String::new()),
            _ => return None,
        };
        let is_new = |vm: &VcVm| vm.with(|vm| vm.folder.clone().unwrap_or_default()) != folder;
        let is_new = vms.iter().any(is_new);
        let mut vms = vms.iter();
        let fits =
            vms.all(|vm| vm.connection().as_ref() == Some(&connection) && vm_actions::is_ready(vm));
        (is_new && fits).then_some(folder)
    }

    /// `vms` were dropped here. Returns whether they move.
    pub fn take(&self, vms: &[VcVm]) -> bool {
        let view = self.ancestor(VcMainView::static_type());
        let view = view.and_downcast::<VcMainView>();
        let (Some(folder), Some(view)) = (self.folder_for(vms), view) else {
            return false;
        };
        folders::choose(&view, vms, &folder);
        true
    }

    fn node(&self) -> Option<Node> {
        let item = self.imp().item.borrow();
        item.as_ref().map(|item| item.node().clone())
    }

    fn update(&self) {
        let Some(node) = self.node() else { return };
        let imp = self.imp();
        // Start from an empty row, because rows are used again.
        imp.tile.set_visible(false);
        imp.spinner.set_visible(false);
        imp.reconnect.set_visible(false);
        imp.dot.set_visible(false);
        imp.new_vm.set_visible(false);
        imp.title.remove_css_class("heading");
        imp.title.remove_css_class("dimmed");
        self.set_tooltip_text(None);

        let count = |count: Option<u32>| count.map(|count| count.to_string());
        let mut icon = None;
        let mut subtitle = None;
        let mut detail = None;
        let title = match &node {
            Node::Home => {
                icon = Some("go-home-symbolic");
                gettext("Home")
            }
            Node::Connection(connection) => {
                icon = Some(connection.icon());
                // The button to reconnect needs the room.
                let failed = matches!(
                    connection.state(),
                    ConnectionState::Lost | ConnectionState::Failed
                );
                detail = (!failed).then(|| connection.short_uri());
                imp.title.add_css_class("heading");
                self.update_connection(connection);
                connection.label()
            }
            Node::Folder(_, name) => {
                icon = Some("folder-symbolic");
                name.clone()
            }
            Node::Vm(vm) => {
                imp.tile.set_visible(true);
                imp.tile.set_vm(vm);
                let is_busy = vm.busy().is_some();
                imp.spinner.set_visible(is_busy);
                imp.dot.set_visible(!is_busy);
                set_status_class(&*imp.dot, vm.status());
                subtitle = Some(vm.status_text());
                vm.display_name()
            }
            Node::Networks(connection) => {
                icon = Some("network-wired-symbolic");
                detail = count(connection.host().network_count);
                labels::networks()
            }
            Node::Storage(connection) => {
                icon = Some("drive-harddisk-symbolic");
                detail = count(connection.host().storage_pool_count);
                labels::storage()
            }
            Node::Logs => gettext("Logs"),
            Node::Empty(_) => {
                imp.title.add_css_class("dimmed");
                gettext("No virtual machines")
            }
        };
        imp.title.set_label(&title);
        imp.icon.set_visible(icon.is_some());
        imp.icon.set_icon_name(icon);
        imp.subtitle.set_visible(subtitle.is_some());
        imp.subtitle.set_label(&subtitle.unwrap_or_default());
        imp.detail.set_visible(detail.is_some());
        imp.detail.set_label(&detail.unwrap_or_default());
    }

    fn update_connection(&self, connection: &VcConnection) {
        let imp = self.imp();
        let class = match connection.state() {
            ConnectionState::Connecting => {
                imp.spinner.set_visible(true);
                None
            }
            ConnectionState::Connected => {
                imp.new_vm.set_visible(connection.capabilities().create);
                // The target first, because GTK warns about an action without.
                let uri = connection.uri().to_variant();
                imp.new_vm.set_action_target_value(Some(&uri));
                imp.new_vm.set_action_name(Some("win.new-vm-on"));
                Some("running")
            }
            ConnectionState::Closed => Some("off"),
            ConnectionState::Lost | ConnectionState::Failed => {
                imp.reconnect.set_visible(true);
                Some("crashed")
            }
        };
        if let Some(class) = class {
            imp.dot.set_visible(true);
            set_dot_class(&*imp.dot, class);
        }
        // The dot alone would tell it by color only.
        let mut tooltip = format!("{} · {}", connection.uri(), connection.state_text());
        if let Some(error) = connection.error() {
            tooltip = format!("{tooltip}\n{}", error.summary());
        }
        self.set_tooltip_text(Some(&tooltip));
    }

    /// Dotted lines from each row to its parent, which end at the last child.
    fn draw_guides(&self, snapshot: &gtk::Snapshot) {
        let Some(row) = self.imp().expander.list_row() else {
            return;
        };
        let depth = row.depth();
        if depth == 0 {
            return;
        }
        let (width, height) = (self.width() as f32, self.height() as f32);
        let is_rtl = self.direction() == gtk::TextDirection::Rtl;
        let x_of = |level: u32| {
            let x = (level as f32 + 0.5) * INDENT;
            if is_rtl { width - x } else { x }
        };
        let line = |from: (f32, f32), to: (f32, f32)| {
            let path = gsk::PathBuilder::new();
            path.move_to(from.0.floor() + 0.5, from.1.floor() + 0.5);
            path.line_to(to.0.floor() + 0.5, to.1.floor() + 0.5);
            let stroke = gsk::Stroke::new(1.0);
            stroke.set_dash(&[1.0, 2.0]);
            let mut color = self.color();
            color.set_alpha(0.4);
            snapshot.append_stroke(&path.to_path(), &stroke, &color);
        };

        // From this row up to the top, one line for each level.
        let mut current = row.clone();
        for level in (0..depth).rev() {
            let Some(parent) = current.parent() else {
                return;
            };
            let is_last = is_last_child(&parent, &current);
            let x = x_of(level);
            if level == depth - 1 {
                let middle = height / 2.0;
                line((x, 0.0), (x, if is_last { middle } else { height }));
                let end = if is_rtl { x - INDENT } else { x + INDENT };
                // Up to the arrow of rows that have one.
                let end = if row.is_expandable() {
                    (x + end) / 2.0
                } else {
                    end
                };
                line((x, middle), (end, middle));
            } else if !is_last {
                line((x, 0.0), (x, height));
            }
            current = parent;
        }
    }
}

/// What hangs on the pointer while `vms` are dragged.
fn drag_icon(vms: &[VcVm]) -> gtk::Box {
    let content = gtk::Box::builder()
        .spacing(8)
        .css_classes(["dragged-vm"])
        .build();
    let text = match vms {
        [vm] => {
            let tile = VcOsTile::default();
            tile.set_vm(vm);
            content.append(&tile);
            vm.display_name()
        }
        _ => ngettext("{n} VM", "{n} VMs", vms.len() as u32).replace("{n}", &vms.len().to_string()),
    };
    content.append(&gtk::Label::new(Some(&text)));
    content
}

fn is_last_child(parent: &gtk::TreeListRow, child: &gtk::TreeListRow) -> bool {
    let count = parent.children().map_or(0, |children| children.n_items());
    count > 0 && parent.child_row(count - 1).as_ref() == Some(child)
}
