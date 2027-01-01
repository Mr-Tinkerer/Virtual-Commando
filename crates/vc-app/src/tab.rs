// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What is inside a tab. A tab can switch to another VM, so that looking
//! through the sidebar does not open one tab after another.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;

use crate::labels;
use crate::library::{ConnectionState, Library, Node, VcConnection, VcVm};
use crate::library_page::VcLibraryPage;
use crate::logs_page::VcLogsPage;
use crate::providers::{self, ObjectPage};
use crate::vm_page::VcVmPage;
use crate::widgets::{VcNotesGroup, status_icon};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcTab {
        pub(super) node: RefCell<Option<Node>>,
        pub(super) is_kept: Cell<bool>,
        pub(super) object_page: RefCell<Option<ObjectPage>>,
        pub(super) title: adw::WindowTitle,
        pub(super) vm_signals: std::cell::OnceCell<glib::SignalGroup>,
        pub(super) connection_signals: std::cell::OnceCell<glib::SignalGroup>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcTab {
        const NAME: &'static str = "VcTab";
        type Type = super::VcTab;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for VcTab {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("changed").build(),
                    glib::subclass::Signal::builder("vm-removed").build(),
                    glib::subclass::Signal::builder("open-vm")
                        .param_types([VcVm::static_type()])
                        .build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            let tab = self.obj();
            let vm_signals = glib::SignalGroup::new::<VcVm>();
            for (signal, forward) in [("changed", "changed"), ("removed", "vm-removed")] {
                vm_signals.connect_closure(
                    signal,
                    false,
                    glib::closure_local!(
                        #[watch]
                        tab,
                        move |_: VcVm| tab.emit_by_name::<()>(forward, &[])
                    ),
                );
            }
            let _ = self.vm_signals.set(vm_signals);
            let connection_signals = glib::SignalGroup::new::<VcConnection>();
            connection_signals.connect_closure(
                "changed",
                false,
                glib::closure_local!(
                    #[watch]
                    tab,
                    move |_: VcConnection| tab.emit_by_name::<()>("changed", &[])
                ),
            );
            let _ = self.connection_signals.set(connection_signals);
        }
    }

    impl WidgetImpl for VcTab {}
    impl BinImpl for VcTab {}
}

glib::wrapper! {
    /// Emits `changed` when its title or state changed, `vm-removed`, and
    /// `open-vm` when the user picked a VM on it.
    pub struct VcTab(ObjectSubclass<imp::VcTab>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcTab {
    pub fn new(library: &Rc<Library>, node: Node) -> Self {
        let tab: Self = glib::Object::new();
        tab.show(library, node);
        tab
    }

    pub fn show(&self, library: &Rc<Library>, node: Node) {
        let imp = self.imp();
        let connection = node.connection();
        let vm = match &node {
            Node::Vm(vm) => Some(vm.clone()),
            _ => None,
        };
        let ui = connection
            .as_ref()
            .and_then(|connection| providers::ui(connection.provider_id()?));
        let object_page = ui.and_then(|ui| match &node {
            Node::Networks(connection) => Some(ui.networks_page(connection)),
            Node::Storage(connection) => Some(ui.storage_page(connection, library)),
            _ => None,
        });
        let content = object_page.as_ref().map(|page| page.content.clone());
        imp.object_page.replace(object_page);
        let child: gtk::Widget = content.unwrap_or_else(|| match &node {
            Node::Vm(vm) => VcVmPage::new(vm).upcast(),
            Node::Networks(connection) => no_page(
                connection,
                "network-wired-symbolic",
                &gettext("This version can't show virtual networks yet."),
            ),
            Node::Storage(connection) => no_page(
                connection,
                "drive-harddisk-symbolic",
                &gettext("This version can't show storage pools yet."),
            ),
            Node::Logs => VcLogsPage::new(library).upcast(),
            Node::Home | Node::Connection(_) | Node::Folder(..) | Node::Empty(_) => {
                let page = VcLibraryPage::new(library, connection.as_ref());
                page.connect_open_vm(glib::clone!(
                    #[weak(rename_to = tab)]
                    self,
                    move |vm| tab.emit_by_name::<()>("open-vm", &[vm])
                ));
                page.upcast()
            }
        });
        self.set_child(Some(&child));
        imp.node.replace(Some(node));
        let signals = imp.vm_signals.get().expect("constructed");
        signals.set_target(vm.as_ref());
        let signals = imp.connection_signals.get().expect("constructed");
        signals.set_target(connection.as_ref());
        self.emit_by_name::<()>("changed", &[]);
    }

    pub fn node(&self) -> Node {
        self.imp().node.borrow().clone().expect("set by new()")
    }

    pub fn key(&self) -> String {
        self.node().key()
    }

    /// Whether it stays when the user looks at another VM.
    pub fn is_kept(&self) -> bool {
        self.imp().is_kept.get()
    }

    pub fn keep(&self) {
        self.imp().is_kept.set(true);
    }

    pub fn vm_page(&self) -> Option<VcVmPage> {
        self.child().and_downcast()
    }

    /// The notes that the user is writing here, if they are not saved yet.
    pub fn unsaved_notes(&self) -> Option<VcNotesGroup> {
        let notes = self.vm_page()?.notes();
        notes.has_changes().then_some(notes)
    }

    pub fn vm(&self) -> Option<VcVm> {
        match self.node() {
            Node::Vm(vm) => Some(vm),
            _ => None,
        }
    }

    pub fn title(&self) -> String {
        match self.node() {
            Node::Home => gettext("Home"),
            Node::Logs => gettext("Logs"),
            Node::Connection(connection)
            | Node::Folder(connection, _)
            | Node::Empty(connection) => connection.label(),
            Node::Vm(vm) => vm.display_name(),
            Node::Networks(connection) => {
                format!("{} · {}", labels::networks(), connection.label())
            }
            Node::Storage(connection) => {
                format!("{} · {}", labels::storage(), connection.label())
            }
        }
    }

    /// For the middle of the header bar.
    pub fn title_widget(&self, is_narrow: bool) -> gtk::Widget {
        if let Some(page) = self.vm_page() {
            return page.title_widget(is_narrow);
        }
        if let Some(page) = self.library_page() {
            return page.title_widget();
        }
        let title = &self.imp().title;
        match self.node() {
            Node::Networks(connection) => {
                title.set_title(&labels::networks());
                title.set_subtitle(&connection.provider_name());
            }
            Node::Storage(connection) => {
                title.set_title(&labels::storage());
                title.set_subtitle(&connection.provider_name());
            }
            _ => {
                title.set_title(&self.title());
                title.set_subtitle("");
            }
        }
        title.clone().upcast()
    }

    /// For the start of the header bar.
    pub fn start_widget(&self) -> Option<gtk::Widget> {
        let object_page = self.imp().object_page.borrow();
        let objects = object_page.as_ref().and_then(|page| page.start.clone());
        let logs = self.logs_page().map(|page| page.start_widget());
        objects
            .or(logs)
            .or_else(|| Some(self.vm_page()?.start_widget()))
    }

    /// For the end of the header bar.
    pub fn end_widget(&self) -> Option<gtk::Widget> {
        let object_page = self.imp().object_page.borrow();
        let objects = object_page.as_ref().and_then(|page| page.end.clone());
        let logs = self.logs_page().map(|page| page.end_widget());
        let vm = self.vm_page().and_then(|page| page.end_widget());
        objects
            .or(logs)
            .or(vm)
            .or_else(|| Some(self.library_page()?.end_widget()))
    }

    /// Opens the dialog for another network or storage pool on their page.
    pub fn add_object(&self) {
        let add = self
            .imp()
            .object_page
            .borrow()
            .as_ref()
            .map(|page| Rc::clone(&page.add));
        if let Some(add) = add {
            add();
        }
    }

    pub fn logs_page(&self) -> Option<VcLogsPage> {
        self.child().and_downcast()
    }

    pub fn library_page(&self) -> Option<VcLibraryPage> {
        self.child().and_downcast()
    }

    /// Makes the tab in the tab bar look like its content.
    pub fn decorate(&self, page: &adw::TabPage) {
        page.set_title(&self.title());
        page.set_loading(match self.node() {
            Node::Connection(connection) => connection.state() == ConnectionState::Connecting,
            Node::Vm(vm) => vm.busy().is_some(),
            _ => false,
        });
        let icon = |name| Some(gtk::gio::ThemedIcon::new(name));
        page.set_icon(
            match self.node() {
                Node::Home => icon("go-home-symbolic"),
                Node::Logs => icon("text-x-generic-symbolic"),
                Node::Vm(_) => icon("video-display-symbolic"),
                Node::Networks(_) => icon("network-wired-symbolic"),
                Node::Storage(_) => icon("drive-harddisk-symbolic"),
                Node::Connection(connection)
                | Node::Folder(connection, _)
                | Node::Empty(connection) => icon(connection.icon()),
            }
            .as_ref(),
        );
        if let Node::Vm(vm) = self.node() {
            let status = vm.status();
            page.set_indicator_icon(Some(&status_icon(status)));
            page.set_indicator_tooltip(&vm.status_text());
        } else {
            page.set_indicator_icon(gtk::gio::Icon::NONE);
        }
    }
}

/// For providers without a page for it.
fn no_page(connection: &VcConnection, icon: &str, text: &str) -> gtk::Widget {
    adw::StatusPage::builder()
        .icon_name(icon)
        .title(connection.label())
        .description(text)
        .build()
        .upcast()
}
