// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The library: every connection with its folders and VMs, and the search.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use adw::subclass::prelude::*;
use gtk::{CompositeTemplate, gdk, glib, prelude::*};

use crate::library::{JobStore, LibraryTree, Node, Query, VcTreeItem, VcVm};
use crate::sidebar_row::VcSidebarRow;
use crate::widgets::VcJobsCard;

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/sidebar.ui")]
    pub struct VcSidebar {
        #[template_child]
        pub header: TemplateChild<adw::HeaderBar>,
        #[template_child]
        pub hide_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub search: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub list: TemplateChild<gtk::ListView>,
        #[template_child]
        pub jobs: TemplateChild<VcJobsCard>,
        pub tree: OnceCell<Rc<LibraryTree>>,
        pub selection: OnceCell<gtk::MultiSelection>,
        /// While the selection follows the current tab and not the user.
        pub is_syncing: Cell<bool>,
        /// The key of the current tab. Its row can appear later than the tab.
        pub current: RefCell<String>,
        pub select_queued: Cell<bool>,
        pub restore_queued: Cell<bool>,
        /// The list had the focus when its last row went.
        pub lost_focus: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcSidebar {
        const NAME: &'static str = "VcSidebar";
        type Type = super::VcSidebar;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            VcJobsCard::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcSidebar {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("open")
                        .param_types([VcTreeItem::static_type(), bool::static_type()])
                        .build(),
                ]
            })
        }
    }

    impl WidgetImpl for VcSidebar {}
    impl BinImpl for VcSidebar {}
}

glib::wrapper! {
    pub struct VcSidebar(ObjectSubclass<imp::VcSidebar>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcSidebar {
    pub fn header(&self) -> adw::HeaderBar {
        self.imp().header.get()
    }

    /// Called once, right after it was created.
    pub fn set_jobs(&self, jobs: Rc<JobStore>) {
        self.imp().jobs.set_store(jobs);
    }

    /// Called once, right after it was created.
    pub fn set_tree(&self, tree: Rc<LibraryTree>) {
        let imp = self.imp();
        let rows = gtk::TreeListModel::new(tree.root().clone(), false, true, |item| {
            let item = item.downcast_ref::<VcTreeItem>().expect("our item");
            item.children().cloned().map(Cast::upcast)
        });
        let selection = gtk::MultiSelection::new(Some(rows.clone()));
        // The lines depend on the rows around them.
        rows.connect_items_changed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, _, _, _| {
                let mut row = this.imp().list.first_child();
                while let Some(widget) = row {
                    if let Some(row) = widget.first_child() {
                        row.queue_draw();
                    }
                    row = widget.next_sibling();
                }
            }
        ));
        selection.connect_selection_changed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |selection, _, _| {
                if this.imp().is_syncing.get() {
                    return;
                }
                // With Ctrl, the user picks several one by one, or takes them
                // out again. Shift selects all in between.
                if this.is_ctrl_pressed() || selection.selection().size() > 1 {
                    this.select_only_vms();
                } else if let Some(item) = only_selected(selection) {
                    this.open(&item, false);
                }
                this.mark_picked();
            }
        ));

        selection.connect_items_changed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |selection, _, _, _| {
                if selection.n_items() == 0 && this.has_focus_in_list() {
                    this.imp().lost_focus.set(true);
                }
                this.queue_restore();
                this.queue_select();
            }
        ));

        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            item.set_child(Some(&VcSidebarRow::default()));
        });
        factory.connect_bind(glib::clone!(
            #[weak]
            tree,
            move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
                let row = item
                    .child()
                    .and_downcast::<VcSidebarRow>()
                    .expect("our row");
                let list_row = item.item().and_downcast().expect("a tree row");
                row.bind(&list_row, &tree);
                let is_note = row.is_note();
                item.set_selectable(!is_note);
                item.set_activatable(!is_note);
            }
        ));
        factory.connect_unbind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            let row = item.child().and_downcast::<VcSidebarRow>();
            row.expect("our row").unbind();
        });
        imp.list.set_factory(Some(&factory));
        imp.list.set_model(Some(&selection));
        imp.list.connect_activate(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            selection,
            move |_, position| {
                let Some(item) = item_at(&selection, position) else {
                    return;
                };
                if matches!(item.node(), Node::Folder(..)) {
                    if let Some(row) = row_at(&selection, position) {
                        row.set_expanded(!row.is_expanded());
                    }
                } else {
                    this.open(&item, true);
                }
            }
        ));

        imp.search.connect_search_changed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |search| this.search(&search.text())
        ));
        imp.search.connect_stop_search(|search| search.set_text(""));
        imp.search.set_key_capture_widget(Some(&*imp.list));
        let _ = imp.tree.set(tree);
        let _ = imp.selection.set(selection);
    }

    /// `react` gets the item, and whether it should get its own tab.
    pub fn connect_open(&self, react: impl Fn(&VcTreeItem, bool) + 'static) {
        self.connect_closure(
            "open",
            false,
            glib::closure_local!(move |_: Self, item: VcTreeItem, own_tab: bool| {
                react(&item, own_tab);
            }),
        );
    }

    fn open(&self, item: &VcTreeItem, own_tab: bool) {
        if !matches!(item.node(), Node::Folder(..) | Node::Empty(_)) {
            self.emit_by_name::<()>("open", &[item, &own_tab]);
        }
    }

    fn is_ctrl_pressed(&self) -> bool {
        let seat = self.display().default_seat();
        let keyboard = seat.and_then(|seat| seat.keyboard());
        keyboard.is_some_and(|keyboard| {
            let state = keyboard.modifier_state();
            state.contains(gdk::ModifierType::CONTROL_MASK)
        })
    }

    /// Several rows can only be VMs, because nothing else can be used together.
    fn select_only_vms(&self) {
        let imp = self.imp();
        let Some(selection) = imp.selection.get() else {
            return;
        };
        let selected = selection.selection();
        let others: Vec<u32> = (0..selected.size() as u32)
            .map(|index| selected.nth(index))
            .filter(|&position| {
                let item = item_at(selection, position);
                !item.is_some_and(|item| matches!(item.node(), Node::Vm(_)))
            })
            .collect();
        if others.is_empty() {
            return;
        }
        imp.is_syncing.set(true);
        for &position in &others {
            selection.unselect_item(position);
        }
        imp.is_syncing.set(false);
        // The bitset follows the selection.
        if selected.is_empty() {
            self.select_current(false);
        }
    }

    /// Gives VMs that were picked with Shift or Ctrl another color than the row
    /// of the current tab.
    fn mark_picked(&self) {
        let imp = self.imp();
        let Some(selection) = imp.selection.get() else {
            return;
        };
        let is_picked = match only_selected(selection).as_ref().map(VcTreeItem::node) {
            Some(node @ Node::Vm(_)) => node.key() != *imp.current.borrow(),
            Some(_) => false,
            None => selection.selection().size() > 1,
        };
        if is_picked {
            imp.list.add_css_class("picked");
        } else {
            imp.list.remove_css_class("picked");
        }
    }

    /// From top to bottom.
    pub fn selected_vms(&self) -> Vec<VcVm> {
        let Some(selection) = self.imp().selection.get() else {
            return Vec::new();
        };
        let selected = selection.selection();
        (0..selected.size() as u32)
            .filter_map(|index| {
                let item = item_at(selection, selected.nth(index))?;
                match item.node() {
                    Node::Vm(vm) => Some(vm.clone()),
                    _ => None,
                }
            })
            .collect()
    }

    pub fn focus_search(&self) {
        self.imp().search.grab_focus();
    }

    fn search(&self, text: &str) {
        let imp = self.imp();
        let Some(tree) = imp.tree.get() else {
            return;
        };
        let had_focus = self.has_focus_in_list();
        // Rows that appear and go must not open tabs.
        imp.is_syncing.set(true);
        tree.search(Query::parse(text));
        self.restore_expanded();
        imp.is_syncing.set(false);
        self.show_results(had_focus);
    }

    fn has_focus_in_list(&self) -> bool {
        let list = &*self.imp().list;
        let focus = self.root().and_then(|root| root.focus());
        focus.is_some_and(|focus| focus == *list || focus.is_ancestor(list))
    }

    /// Shows the list, or that nothing fits the search. `had_focus` is whether
    /// the list had the focus before its rows changed.
    fn show_results(&self, had_focus: bool) {
        let imp = self.imp();
        imp.lost_focus.set(false);
        let (Some(tree), Some(selection)) = (imp.tree.get(), imp.selection.get()) else {
            return;
        };
        let page = if tree.is_searching() && selection.n_items() == 0 {
            // The list goes away, and the focus would go to another part of the
            // window. In the field, the user can go on typing.
            if had_focus && let Some(field) = imp.search.delegate().and_downcast::<gtk::Text>() {
                // `grab_focus` would select the text, and the next key replace it.
                field.grab_focus_without_selecting();
            }
            "no-results"
        } else {
            "tree"
        };
        imp.stack.set_visible_child_name(page);
    }

    /// Closes and opens the rows as the user left them. A search opens all.
    fn restore_expanded(&self) {
        let imp = self.imp();
        let (Some(tree), Some(selection)) = (imp.tree.get(), imp.selection.get()) else {
            return;
        };
        let is_searching = tree.is_searching();
        // The list grows while going through it.
        let mut position = 0;
        while let Some(row) = row_at(selection, position) {
            if row.is_expandable()
                && let Some(item) = row.item().and_downcast::<VcTreeItem>()
            {
                row.set_expanded(is_searching || !item.is_collapsed());
            }
            position += 1;
        }
    }

    /// Selects the row of the current tab, if it is there.
    pub fn select(&self, key: &str) {
        self.imp().current.replace(key.to_owned());
        self.select_current(false);
    }

    #[cfg(test)]
    pub fn selected_key(&self) -> Option<String> {
        let selection = self.imp().selection.get()?;
        Some(only_selected(selection)?.node().key())
    }

    /// Selects the row of the current tab again, but not at once, because the
    /// rows can't be selected while they are changing.
    pub fn queue_select(&self) {
        if self.imp().select_queued.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                this.imp().select_queued.set(false);
                this.select_current(true);
            }
        ));
    }

    /// GTK opens all rows that are new, also when their items were there
    /// before. They can't be closed while the rows are changing.
    fn queue_restore(&self) {
        if self.imp().restore_queued.replace(true) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let imp = this.imp();
                imp.restore_queued.set(false);
                this.show_results(imp.lost_focus.get());
                // What the user closes during a search stays closed.
                if imp.tree.get().is_some_and(|tree| tree.is_searching()) {
                    return;
                }
                // Rows that go must not open tabs.
                imp.is_syncing.set(true);
                this.restore_expanded();
                imp.is_syncing.set(false);
            }
        ));
    }

    /// `keeps_several` is whether it leaves several selected rows alone.
    fn select_current(&self, keeps_several: bool) {
        let imp = self.imp();
        let key = imp.current.borrow();
        let Some(selection) = imp.selection.get() else {
            return;
        };
        if keeps_several && selection.selection().size() > 1 {
            return self.mark_picked();
        }
        let position = (0..selection.n_items()).find(|&position| {
            item_at(selection, position).is_some_and(|item| item.node().key() == *key)
        });
        imp.is_syncing.set(true);
        match position {
            Some(position) => selection.select_item(position, true),
            None => selection.unselect_all(),
        };
        imp.is_syncing.set(false);
        self.mark_picked();
    }
}

fn only_selected(selection: &gtk::MultiSelection) -> Option<VcTreeItem> {
    let selected = selection.selection();
    let is_one = selected.size() == 1;
    is_one.then(|| item_at(selection, selected.nth(0)))?
}

fn row_at(model: &impl IsA<gtk::gio::ListModel>, position: u32) -> Option<gtk::TreeListRow> {
    model.item(position).and_downcast()
}

fn item_at(model: &impl IsA<gtk::gio::ListModel>, position: u32) -> Option<VcTreeItem> {
    row_at(model, position)?.item().and_downcast()
}
