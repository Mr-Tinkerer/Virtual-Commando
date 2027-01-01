// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The rows of the sidebar. They are built from the connections with the
//! search applied, so that folders and connections without a match go away.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};

use gtk::subclass::prelude::*;
use gtk::{gio, glib, prelude::*};

use super::{ConnectionState, Library, Query, VcConnection, VcVm, items, replace_items};

#[derive(Clone, Debug)]
pub enum Node {
    Home,
    Connection(VcConnection),
    Folder(VcConnection, String),
    Vm(VcVm),
    Networks(VcConnection),
    Storage(VcConnection),
    /// Has no row.
    Logs,
    /// "No virtual machines"
    Empty(VcConnection),
}

impl Node {
    /// Stays the same as long as the row is about the same thing.
    pub fn key(&self) -> String {
        match self {
            Self::Home => "home".into(),
            Self::Logs => "logs".into(),
            Self::Connection(connection) => format!("connection {}", connection.uri()),
            Self::Folder(connection, name) => format!("folder {} {name}", connection.uri()),
            Self::Vm(vm) => {
                let connection = vm.connection();
                let uri = connection
                    .as_ref()
                    .map_or("", |connection| connection.uri());
                format!("vm {uri} {}", vm.id())
            }
            Self::Networks(connection) => format!("networks {}", connection.uri()),
            Self::Storage(connection) => format!("storage {}", connection.uri()),
            Self::Empty(connection) => format!("empty {}", connection.uri()),
        }
    }

    /// The one that it belongs to.
    pub fn connection(&self) -> Option<VcConnection> {
        match self {
            Self::Vm(vm) => vm.connection(),
            Self::Connection(connection)
            | Self::Networks(connection)
            | Self::Storage(connection)
            | Self::Folder(connection, _)
            | Self::Empty(connection) => Some(connection.clone()),
            Self::Home | Self::Logs => None,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcTreeItem {
        pub(super) node: OnceCell<Node>,
        pub(super) children: OnceCell<gio::ListStore>,
        /// Whether the user has it expanded, kept while a search shows
        /// everything.
        pub(super) collapsed: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcTreeItem {
        const NAME: &'static str = "VcTreeItem";
        type Type = super::VcTreeItem;
    }

    impl ObjectImpl for VcTreeItem {}
}

glib::wrapper! {
    /// A row of the sidebar.
    pub struct VcTreeItem(ObjectSubclass<imp::VcTreeItem>);
}

impl VcTreeItem {
    fn new(node: Node) -> Self {
        let item: Self = glib::Object::new();
        if matches!(node, Node::Connection(_) | Node::Folder(..)) {
            let _ = item.imp().children.set(gio::ListStore::new::<Self>());
        }
        let _ = item.imp().node.set(node);
        item
    }

    pub fn node(&self) -> &Node {
        self.imp().node.get().expect("set by new()")
    }

    /// A list of `VcTreeItem`, for rows that can expand.
    pub fn children(&self) -> Option<&gio::ListStore> {
        self.imp().children.get()
    }

    pub fn is_collapsed(&self) -> bool {
        self.imp().collapsed.get()
    }

    pub fn set_collapsed(&self, collapsed: bool) {
        self.imp().collapsed.set(collapsed);
    }
}

pub struct LibraryTree {
    library: Rc<Library>,
    root: gio::ListStore,
    /// Items are used again, so that rows stay selected and expanded.
    items: RefCell<HashMap<String, VcTreeItem>>,
    query: RefCell<Query>,
    refresh_queued: Cell<bool>,
    this: Weak<Self>,
}

impl LibraryTree {
    pub fn new(library: Rc<Library>) -> Rc<Self> {
        let tree = Rc::new_cyclic(|this| Self {
            library,
            root: gio::ListStore::new::<VcTreeItem>(),
            items: RefCell::default(),
            query: RefCell::default(),
            refresh_queued: Cell::default(),
            this: this.clone(),
        });
        for connection in tree.library.iter() {
            tree.follow(&connection);
        }
        let this = tree.this.clone();
        tree.library
            .connections()
            .connect_items_changed(move |connections, position, _, added| {
                let Some(tree) = this.upgrade() else { return };
                for index in position..position + added {
                    if let Some(connection) = connections.item(index).and_downcast() {
                        tree.follow(&connection);
                    }
                }
                tree.queue_refresh();
            });
        tree.refresh();
        tree
    }

    fn follow(&self, connection: &VcConnection) {
        for signal in ["changed", "vms-changed"] {
            let this = self.this.clone();
            let refresh = glib::closure_local!(move |_: VcConnection| {
                if let Some(tree) = this.upgrade() {
                    tree.queue_refresh();
                }
            });
            connection.connect_closure(signal, false, refresh);
        }
    }

    /// The top rows, a list of `VcTreeItem`.
    pub fn root(&self) -> &gio::ListStore {
        &self.root
    }

    pub fn is_searching(&self) -> bool {
        !self.query.borrow().is_empty()
    }

    pub fn search(&self, query: Query) {
        self.query.replace(query);
        self.refresh();
    }

    /// Many VMs can change at once, for example after connecting.
    fn queue_refresh(&self) {
        if self.refresh_queued.replace(true) {
            return;
        }
        let this = self.this.clone();
        glib::spawn_future_local(async move {
            if let Some(tree) = this.upgrade() {
                tree.refresh();
            }
        });
    }

    fn refresh(&self) {
        self.refresh_queued.set(false);
        let query = self.query.borrow().clone();
        let mut used = HashMap::new();
        let mut rows = Vec::new();
        if query.is_empty() {
            rows.push(self.item(&mut used, Node::Home));
        }
        for connection in self.library.iter() {
            let children = self.connection_rows(&mut used, &connection, &query);
            if query.is_empty() || !children.is_empty() || query.matches_text(&connection.label()) {
                let item = self.item(&mut used, Node::Connection(connection));
                replace_items(item.children().expect("has children"), &children);
                rows.push(item);
            }
        }
        // After the children, so that new rows expand at once.
        replace_items(&self.root, &rows);
        if query.is_empty() {
            self.items.replace(used);
        } else {
            // The others come back after the search.
            self.items.borrow_mut().extend(used);
        }
    }

    fn connection_rows(
        &self,
        used: &mut HashMap<String, VcTreeItem>,
        connection: &VcConnection,
        query: &Query,
    ) -> Vec<VcTreeItem> {
        let connection_matches = query.matches_text(&connection.label());
        let all: Vec<VcVm> = items(connection.vms());
        let no_vms = all.is_empty();
        let mut folders: BTreeMap<_, Vec<VcVm>> = BTreeMap::new();
        let mut loose = Vec::new();
        for vm in all {
            let folder = vm.with(|vm| vm.folder.clone());
            let matches = connection_matches || {
                let (name, os) = (vm.with(|vm| vm.name.clone()), vm.os_name());
                let title = vm.display_name();
                let folder = folder.as_deref().unwrap_or_default();
                query.matches_vm(vm.status(), &[&title, &name, &os, folder])
            };
            if !matches {
                continue;
            }
            match folder {
                Some(folder) => folders.entry(folder_key(&folder)).or_default().push(vm),
                None => loose.push(vm),
            }
        }

        let mut rows = Vec::new();
        for ((_, name), mut vms) in folders {
            sort_vms(&mut vms);
            let vms: Vec<_> = vms
                .into_iter()
                .map(|vm| self.item(used, Node::Vm(vm)))
                .collect();
            let folder = self.item(used, Node::Folder(connection.clone(), name));
            replace_items(folder.children().expect("has children"), &vms);
            rows.push(folder);
        }
        sort_vms(&mut loose);
        rows.extend(loose.into_iter().map(|vm| self.item(used, Node::Vm(vm))));

        if connection.state() == ConnectionState::Connected || !no_vms {
            if no_vms && query.is_empty() {
                rows.push(self.item(used, Node::Empty(connection.clone())));
            }
            let capabilities = connection.capabilities();
            let shows = |text: String| connection_matches || query.matches_text(&text);
            if capabilities.networks && shows(crate::labels::networks()) {
                rows.push(self.item(used, Node::Networks(connection.clone())));
            }
            if capabilities.storage_pools && shows(crate::labels::storage()) {
                rows.push(self.item(used, Node::Storage(connection.clone())));
            }
        }
        rows
    }

    fn item(&self, used: &mut HashMap<String, VcTreeItem>, node: Node) -> VcTreeItem {
        let key = node.key();
        let known = self.items.borrow().get(&key).cloned();
        let item = known
            // A VM that was removed and added again is a new object.
            .filter(|item| match (item.node(), &node) {
                (Node::Vm(old), Node::Vm(new)) => old == new,
                _ => true,
            })
            .unwrap_or_else(|| VcTreeItem::new(node));
        used.insert(key, item.clone());
        item
    }
}

/// "vm2" comes before "vm10".
pub fn sort_key(name: &str) -> glib::FilenameCollationKey {
    glib::FilenameCollationKey::from(name.to_lowercase())
}

/// The order of folders. Names that only differ in upper and lower case are
/// different folders.
pub fn folder_key(name: &str) -> (glib::FilenameCollationKey, String) {
    (sort_key(name), name.to_owned())
}

/// By name.
pub fn sort_vms(vms: &mut [VcVm]) {
    vms.sort_by_cached_key(|vm| (sort_key(&vm.display_name()), vm.id()));
}
