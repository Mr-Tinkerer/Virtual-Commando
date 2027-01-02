// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Everything inside the window: the sidebar, the tabs, and the header bar
//! that follows the current tab.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{CompositeTemplate, gdk, gio, glib};
use virtual_commando_core::{Capabilities, ErrorKind, VcError};

use crate::credits::VcCredits;
use crate::first_run::VcFirstRun;
use crate::library::{
    ConnectionState, Library, LibraryTree, Node, VcConnection, VcJob, VcVm, items, watch,
};
use crate::logging::steps::{self, N_, Step};
use crate::logs_page::Show;
use crate::preferences::VcPreferences;
use crate::providers::{self, ProviderUi};
use crate::recent_tabs::Walk;
use crate::sidebar::VcSidebar;
use crate::tab::VcTab;
use crate::{config, errors, settings, shortcuts, vm_actions};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/main-view.ui")]
    pub struct VcMainView {
        #[template_child]
        pub breakpoints: TemplateChild<adw::BreakpointBin>,
        #[template_child]
        pub toasts: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub root: TemplateChild<gtk::Stack>,
        #[template_child]
        pub split_view: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub sidebar: TemplateChild<VcSidebar>,
        #[template_child]
        pub content: TemplateChild<adw::ToolbarView>,
        #[template_child]
        pub header: TemplateChild<adw::HeaderBar>,
        #[template_child]
        pub sidebar_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub header_start: TemplateChild<adw::Bin>,
        #[template_child]
        pub attach_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub settings_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub vm_menu: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub header_end: TemplateChild<adw::Bin>,
        #[template_child]
        pub tab_bar: TemplateChild<adw::TabBar>,
        #[template_child]
        pub settings_banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub tab_view: TemplateChild<adw::TabView>,
        #[template_child]
        pub first_run: TemplateChild<VcFirstRun>,
        #[template_child]
        pub narrow: TemplateChild<adw::Breakpoint>,
        #[template_child]
        pub tight: TemplateChild<adw::Breakpoint>,

        /// Without any title, the header bar shows that of the window.
        pub no_title: adw::Bin,
        /// The tab whose console fills the screen.
        pub fullscreen: RefCell<Option<VcTab>>,
        pub library: OnceCell<Rc<Library>>,
        pub actions: gio::SimpleActionGroup,
        /// Those of the VM in the current tab.
        pub vm_actions: RefCell<Option<(VcVm, gio::SimpleActionGroup)>>,
        /// Tabs from last time whose VM or connection is not there yet.
        pub waiting_tabs: RefCell<Vec<String>>,
        /// All tabs from last time, for their order.
        pub old_tabs: RefCell<Vec<String>>,
        /// The tab to go to once it is there.
        pub waiting_selection: RefCell<Option<String>>,
        /// Until the tabs from last time are read, saving would lose them.
        pub may_save_tabs: Cell<bool>,

        // See `recent_tabs.rs`.
        /// The tab that was used last comes first.
        pub recent_tabs: RefCell<Vec<glib::WeakRef<VcTab>>>,
        pub walk: RefCell<Option<Walk>>,
        /// While it selects a tab.
        pub is_walk_step: Cell<bool>,

        // See `detached.rs`.
        /// Only set in a window for detached tabs.
        pub main: glib::WeakRef<super::VcMainView>,
        /// The rest is only used in the main window, except the last two.
        pub detached: RefCell<Vec<super::VcMainView>>,
        /// The tab between two windows, and where it was.
        pub moving_tab: RefCell<Option<(VcTab, glib::WeakRef<super::VcMainView>)>>,
        /// The last one that carried a tab.
        pub drag: glib::WeakRef<gdk::Drag>,
        /// Whether something is dragged over this view.
        pub has_dragging_pointer: Cell<bool>,
        /// The page of the tab whose menu is open.
        pub menu_page: glib::WeakRef<adw::TabPage>,
        /// What that menu does with the tab.
        pub tab_actions: gio::SimpleActionGroup,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcMainView {
        const NAME: &'static str = "VcMainView";
        type Type = super::VcMainView;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            VcFirstRun::ensure_type();
            VcSidebar::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcMainView {}
    impl WidgetImpl for VcMainView {}
    impl BinImpl for VcMainView {}
}

glib::wrapper! {
    pub struct VcMainView(ObjectSubclass<imp::VcMainView>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcMainView {
    pub fn new(library: Rc<Library>) -> Self {
        let view: Self = glib::Object::new();
        let imp = view.imp();
        let _ = imp.library.set(Rc::clone(&library));
        imp.sidebar.set_tree(LibraryTree::new(Rc::clone(&library)));
        imp.sidebar.set_jobs(Rc::clone(library.jobs()));
        library.jobs().connect_finished(glib::clone!(
            #[weak]
            view,
            move |job, result| view.job_finished(job, result)
        ));
        imp.sidebar.connect_open(glib::clone!(
            #[weak]
            view,
            move |item, own_tab| {
                let node = item.node().clone();
                open_step(&node).run(|| view.open(node, own_tab));
            }
        ));
        imp.settings_banner
            .set_revealed(settings::settings_will_be_lost());
        view.set_up();
        imp.first_run.connect_closure(
            "continue",
            false,
            glib::closure_local!(
                #[watch]
                view,
                move |_: VcFirstRun| view.leave_first_run()
            ),
        );
        for connection in library.iter() {
            for signal in ["changed", "vms-changed"] {
                watch(&connection, signal, &view, Self::restore_tabs);
            }
        }
        view.open(Node::Home, true);
        view
    }

    /// What all windows need.
    pub fn set_up(&self) {
        self.set_up_tabs();
        self.set_up_tab_menu();
        self.set_up_dragging();
        self.set_up_actions();
        for connection in self.library().iter() {
            watch(&connection, "changed", self, Self::update_new_actions);
        }
        self.update_new_actions();
        vm_actions::add_context_menus(self);
    }

    pub fn library(&self) -> &Rc<Library> {
        self.imp().library.get().expect("set by new()")
    }

    /// Opens the connections, after the first-run page if it is needed.
    pub fn start(&self) {
        let settings = settings::app();
        if settings.boolean("reopen-tabs") {
            let tabs = settings.strv("open-tabs");
            let tabs: Vec<String> = tabs.iter().map(|tab| tab.as_str().into()).collect();
            self.imp().old_tabs.replace(tabs.clone());
            let selected = settings.string("selected-tab").to_string();
            // Home is in front already, and never one of the open tabs.
            if tabs.contains(&selected) {
                self.imp().waiting_selection.replace(Some(selected));
            }
            self.imp().waiting_tabs.replace(tabs);
        }
        self.imp().may_save_tabs.set(true);
        let uses_this_computer = self
            .library()
            .iter()
            .any(|connection| connection.uri().starts_with("qemu:///"));
        if !uses_this_computer {
            self.connect();
        } else if settings.boolean("first-run-done") && settings.boolean("os-logos-asked") {
            self.connect();
            glib::spawn_future_local(glib::clone!(
                #[weak(rename_to = view)]
                self,
                async move {
                    if !view.imp().first_run.check().await {
                        view.imp().root.set_visible_child_name("first-run");
                    }
                }
            ));
        } else {
            self.show_first_run();
        }
    }

    fn show_first_run(&self) {
        self.imp().root.set_visible_child_name("first-run");
        steps::spawn(glib::clone!(
            #[weak(rename_to = view)]
            self,
            async move {
                view.imp().first_run.check().await;
            }
        ));
    }

    fn leave_first_run(&self) {
        // The second one is newer, so that those who were done before it existed
        // are asked too.
        for key in ["first-run-done", "os-logos-asked"] {
            if let Err(error) = settings::app().set_boolean(key, true) {
                tracing::warn!(key, "could not save that the first run is done: {error}");
            }
        }
        self.imp().root.set_visible_child_name("library");
        self.connect();
    }

    fn connect(&self) {
        if settings::app().boolean("auto-connect") {
            for connection in self.library().iter() {
                connection.open();
            }
        }
        self.restore_tabs();
    }

    pub fn show_toast(&self, text: &str) {
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        self.imp().toasts.add_toast(toast);
    }

    /// Tells how a job ended, on the desktop if the user is in another app
    /// and wants that.
    fn job_finished(&self, job: &VcJob, result: &Result<(), VcError>) {
        let is_active = |view: &Self| view.window().is_some_and(|window| window.is_active());
        let active = self.views().into_iter().find(is_active);
        let view = active.as_ref().unwrap_or(self);
        let text = match result {
            Ok(()) => job.done_text().to_owned(),
            // The user knows.
            Err(error) if error.kind() == ErrorKind::Cancelled => return,
            Err(error) => {
                errors::show_with_heading(
                    view,
                    &gettext("“{job}” Failed").replace("{job}", job.title()),
                    error,
                );
                error.summary().to_owned()
            }
        };
        if result.is_ok() {
            view.show_toast(&text);
        }
        if active.is_none()
            && settings::app().boolean("notifications")
            && let Some(app) = self.window().and_then(|window| window.application())
        {
            let notification = gio::Notification::new(&match result {
                Ok(()) => gettext("Job Finished"),
                Err(_) => gettext("“{job}” Failed").replace("{job}", job.title()),
            });
            notification.set_body(Some(&text));
            // Clicking it brings the window to the front.
            app.send_notification(None, &notification);
        }
    }

    /// Asks before closing the window while jobs run, because they would stop
    /// halfway. Returns whether it asked.
    pub fn ask_before_closing(&self, window: &gtk::Window) -> bool {
        let jobs = self.library().jobs().jobs().n_items();
        if jobs == 0 || !settings::app().boolean("ask-close-with-jobs") {
            return false;
        }
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Quit While Jobs Are Running?"))
            .body(
                ngettext(
                    "{n} job is still running, and would stop halfway.",
                    "{n} jobs are still running, and would stop halfway.",
                    jobs,
                )
                .replace("{n}", &jobs.to_string()),
            )
            .close_response("stay")
            .default_response("stay")
            .build();
        dialog.add_response("stay", &gettext("_Keep Running"));
        dialog.add_response("quit", &gettext("_Quit Anyway"));
        dialog.set_response_appearance("quit", adw::ResponseAppearance::Destructive);
        steps::on_answer(
            &dialog,
            Step::new("app.quit", N_("Question: quit while jobs are running?")),
            glib::clone!(
                #[weak(rename_to = view)]
                self,
                #[weak]
                window,
                move |answer| {
                    // Other windows could be used meanwhile.
                    if answer == "quit" && !view.asks_about_changes() {
                        window.destroy();
                    }
                }
            ),
        );
        dialog.present(Some(self));
        // The user can be in another window.
        window.present();
        true
    }

    /// A system title bar has its own.
    pub fn set_window_buttons(&self, visible: bool) {
        let imp = self.imp();
        for header in [
            imp.header.get(),
            imp.sidebar.header(),
            imp.first_run.header(),
        ] {
            header.set_show_start_title_buttons(visible);
            header.set_show_end_title_buttons(visible);
        }
    }

    // Tabs

    fn set_up_tabs(&self) {
        let imp = self.imp();
        imp.root.connect_visible_child_notify(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| view.update_header()
        ));
        imp.tab_view.connect_selected_page_notify(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| view.current_tab_changed()
        ));
        imp.tab_view.connect_close_page(|tab_view, page| {
            let tab = page.child().downcast::<VcTab>().ok();
            if let Some(tab) = tab
                && let Some(notes) = tab.unsaved_notes()
            {
                tab_view.set_selected_page(page);
                let (tab_view, page) = (tab_view.clone(), page.clone());
                steps::spawn(async move {
                    let may_close = notes.may_leave().await;
                    if may_close {
                        tracing::info!(tab = tab.key(), "tab closed");
                    }
                    tab_view.close_page_finish(&page, may_close);
                });
                return glib::Propagation::Stop;
            }
            if let Some(tab) = page.child().downcast_ref::<VcTab>() {
                tracing::info!(tab = tab.key(), "tab closed");
            }
            // Home stays.
            tab_view.close_page_finish(page, !page.is_pinned());
            glib::Propagation::Stop
        });
        for signal in ["page-attached", "page-detached", "page-reordered"] {
            watch(&*imp.tab_view, signal, self, Self::save_tabs);
        }
        imp.tab_view.connect_n_pages_notify(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| {
                view.imp().walk.take();
            }
        ));
        imp.tab_view.connect_page_detached(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, page, _| view.tab_detached(page)
        ));
        imp.tab_view.connect_page_attached(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, page, _| view.tab_attached(page)
        ));
        if !self.wants_sidebar() {
            // libadwaita can't animate it before it has a size, and only leaves
            // the animation out when the window becomes narrow.
            imp.split_view.set_collapsed(true);
            imp.split_view.set_pin_sidebar(true);
            imp.split_view.set_collapsed(false);
            imp.split_view.set_pin_sidebar(false);
        }
        imp.split_view.connect_collapsed_notify(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |split_view| {
                split_view.set_show_sidebar(view.wants_sidebar());
                // From now on it has a size, and only the line above decides.
                split_view.set_pin_sidebar(true);
                view.update_header();
            }
        ));
        imp.breakpoints
            .connect_current_breakpoint_notify(glib::clone!(
                #[weak(rename_to = view)]
                self,
                move |_| view.update_header()
            ));
        imp.split_view.connect_show_sidebar_notify(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |split_view| {
                // Here it only comes and goes for a moment.
                if split_view.is_collapsed() || view.is_fullscreen() || view.is_detached() {
                    return;
                }
                let is_shown = split_view.shows_sidebar();
                if let Err(error) = settings::app().set_boolean("show-sidebar", is_shown) {
                    tracing::warn!("could not save whether the sidebar is there: {error}");
                }
            }
        ));
    }

    /// Whether the sidebar has its place next to the content.
    fn wants_sidebar(&self) -> bool {
        !self.imp().split_view.is_collapsed()
            && !self.is_detached()
            && !self.is_fullscreen()
            && settings::app().boolean("show-sidebar")
    }

    /// Whether the window is so narrow that the header bar has no room for
    /// everything, even without the view switcher.
    fn is_tight(&self) -> bool {
        let imp = self.imp();
        imp.breakpoints.current_breakpoint().as_ref() == Some(&*imp.tight)
    }

    /// Whether the window of a VM's tab leaves some buttons to the menu.
    pub fn has_buttons_in_menu(&self) -> bool {
        self.is_tight() && self.is_detached()
    }

    pub fn tabs(&self) -> Vec<(adw::TabPage, VcTab)> {
        items::<adw::TabPage>(&self.imp().tab_view.pages())
            .into_iter()
            .filter_map(|page| Some((page.clone(), page.child().downcast().ok()?)))
            .collect()
    }

    pub fn current_tab(&self) -> Option<VcTab> {
        self.imp()
            .tab_view
            .selected_page()
            .and_then(|page| page.child().downcast().ok())
    }

    /// Goes to the tab of `node`, in whichever window it is. If there is none,
    /// `own_tab` decides between a new tab in the main window and the one that
    /// is there for looking around. Returns the view that has the tab.
    pub fn open(&self, node: Node, own_tab: bool) -> Self {
        let key = node.key();
        let has_it = |view: &Self| view.tabs().iter().any(|(_, tab)| tab.key() == key);
        let main = self.main();
        let view = self.views().into_iter().find(has_it).unwrap_or(main);
        view.open_here(node, own_tab);
        if view != *self {
            view.present();
            // The tab in front is still the same here.
            self.imp().sidebar.queue_select();
        }
        view
    }

    fn open_here(&self, node: Node, own_tab: bool) {
        let imp = self.imp();
        if let Node::Connection(connection) = &node
            && connection.state() == ConnectionState::Closed
        {
            connection.open();
        }
        let key = node.key();
        let tabs = self.tabs();
        // The text would get lost with another VM in the tab.
        for (_, tab) in &tabs {
            if tab.unsaved_notes().is_some() {
                tab.keep();
            }
        }
        let existing = tabs.iter().find(|(_, tab)| tab.key() == key);
        let reusable = tabs.iter().find(|(_, tab)| !tab.is_kept());
        let page = if let Some((page, _)) = existing {
            page.clone()
        } else if let Some((page, tab)) = reusable
            && !own_tab
        {
            tab.show(self.library(), node);
            self.save_tabs();
            page.clone()
        } else {
            self.add_tab(node, None)
        };
        if own_tab && let Ok(tab) = page.child().downcast::<VcTab>() {
            tab.keep();
        }
        imp.tab_view.set_selected_page(&page);
        self.current_tab_changed();
        if imp.split_view.is_collapsed() {
            imp.split_view.set_show_sidebar(false);
        }
    }

    /// Without a `position`, the tab goes to the end.
    fn add_tab(&self, node: Node, position: Option<i32>) -> adw::TabPage {
        let imp = self.imp();
        let is_home = matches!(node, Node::Home);
        let tab = VcTab::new(self.library(), node);
        let page = if is_home {
            imp.tab_view.append_pinned(&tab)
        } else if let Some(position) = position {
            imp.tab_view.insert(&tab, position)
        } else {
            imp.tab_view.append(&tab)
        };
        tab.decorate(&page);
        // It can move to another window.
        let react = |signal: &str, react: fn(&Self, &VcTab)| {
            tab.connect_closure(
                signal,
                false,
                glib::closure_local!(move |tab: VcTab| {
                    if let Some(view) = Self::of_tab(&tab) {
                        react(&view, &tab);
                    }
                }),
            );
        };
        react("changed", |view, tab| {
            tab.decorate(&view.imp().tab_view.page(tab));
            if view.current_tab().as_ref() == Some(tab) {
                view.update_header();
            }
        });
        react("vm-removed", |view, tab| {
            // A job that deletes it tells that itself.
            let is_ours = matches!(tab.node(), Node::Vm(vm) if vm.busy().is_some());
            if !is_ours {
                let text = gettext("{vm} no longer exists").replace("{vm}", &tab.title());
                // A window with only this tab is about to close.
                view.main().show_toast(&text);
            }
            // There is nothing left to save them in.
            if let Some(notes) = tab.unsaved_notes() {
                notes.discard();
            }
            let tab_view = &view.imp().tab_view;
            tab_view.close_page(&tab_view.page(tab));
        });
        tab.connect_closure(
            "open-vm",
            false,
            glib::closure_local!(move |tab: VcTab, vm: VcVm| {
                if let Some(view) = Self::of_tab(&tab) {
                    let node = Node::Vm(vm);
                    open_step(&node).run(|| view.open(node, true));
                }
            }),
        );
        page
    }

    fn current_tab_changed(&self) {
        // Tabs that are added never get in front by themselves. So the user
        // went somewhere, and must not be pulled away later.
        self.imp().waiting_selection.take();
        self.tab_used();
        let fullscreen = self.imp().fullscreen.borrow().clone();
        if fullscreen.is_some_and(|tab| self.current_tab() != Some(tab)) {
            self.leave_fullscreen();
        }
        self.update_header();
        if let Some(tab) = self.current_tab() {
            self.imp().sidebar.select(&tab.key());
        }
        self.save_tabs();
    }

    /// Also sets the title of the window.
    pub fn update_header(&self) {
        let imp = self.imp();
        self.update_new_actions();
        let Some(tab) = self.current_tab() else {
            // The last one takes its widgets along to another window.
            imp.header.set_title_widget(gtk::Widget::NONE);
            imp.header_start.set_child(gtk::Widget::NONE);
            imp.header_end.set_child(gtk::Widget::NONE);
            self.use_vm(None);
            return;
        };
        let is_narrow = imp.split_view.is_collapsed();
        let is_tight = self.is_tight();
        let logs = tab.logs_page();
        if let Some(page) = &logs {
            page.set_tight(is_tight);
        }
        let mut title = tab.title_widget(is_narrow);
        // The tab bar has the name of a VM too, but it hides in the window of a
        // single tab. The Logs page needs the room to choose the session.
        let is_named_below = tab.vm().is_some() && !self.is_detached();
        if is_tight && (is_named_below || logs.is_some()) {
            title = imp.no_title.clone().upcast();
        }
        imp.header.set_title_widget(Some(&title));
        imp.header_start.set_child(tab.start_widget().as_ref());
        imp.header_end.set_child(tab.end_widget().as_ref());
        // The shortcuts must not reach a VM behind the welcome page.
        let is_shown = imp.root.visible_child_name().as_deref() == Some("library");
        let vm = match tab.node() {
            Node::Vm(vm) if is_shown => Some(vm),
            _ => None,
        };
        imp.vm_menu.set_visible(vm.is_some());
        // The menu of the VM has both then.
        let in_menu = self.has_buttons_in_menu() && vm.is_some();
        imp.attach_button
            .set_visible(self.is_detached() && !in_menu);
        imp.settings_button
            .set_visible(vm.is_some() && !in_menu && self.has_window_action("vm-settings"));
        self.use_vm(vm);

        let vm_page = tab.vm_page();
        for name in ["console", "details", "snapshots"] {
            let has_view = vm_page.as_ref().is_some_and(|page| page.has_view(name));
            self.enable(&format!("show-{name}"), has_view);
        }
        let has_settings = is_shown && tab.vm().is_some_and(|vm| settings_ui(&vm).is_some());
        self.enable("vm-settings", has_settings);
        let has_console = vm_page.is_some_and(|page| page.has_view("console"));
        self.enable("fullscreen", is_shown && has_console);
        self.enable("close-tab", !matches!(tab.node(), Node::Home));
        self.enable("attach-tab", self.is_detached());
        self.enable("toggle-sidebar", !self.is_detached());

        // Tells the tabs apart in task bars and window switchers.
        if let Some(window) = self.root().and_downcast::<gtk::Window>() {
            window.set_title(Some(&match tab.node() {
                Node::Home => "Virtual Commando".into(),
                _ => format!("{} – Virtual Commando", tab.title()),
            }));
        }
    }

    /// Points the `vm.…` actions of the window at the VM of the current tab.
    fn use_vm(&self, vm: Option<VcVm>) {
        let imp = self.imp();
        let Some(window) = self.root() else { return };
        let is_same = match (&*imp.vm_actions.borrow(), &vm) {
            (Some((old, _)), Some(new)) => old == new,
            (None, None) => true,
            _ => false,
        };
        if is_same {
            return;
        }
        let actions = vm.map(|vm| (vm.clone(), vm_actions::group(&vm, self)));
        window.insert_action_group("vm", actions.as_ref().map(|(_, group)| group));
        imp.vm_actions.replace(actions);
    }

    /// Whether the action `win.name` exists.
    pub fn has_window_action(&self, name: &str) -> bool {
        self.imp().actions.lookup_action(name).is_some()
    }

    // Tabs from last time

    pub fn save_tabs(&self) {
        if self.is_detached() {
            return self.main().save_tabs();
        }
        if !self.imp().may_save_tabs.get() {
            return;
        }
        let views = self.views();
        let mut keys: Vec<String> = views
            .iter()
            .flat_map(Self::tabs)
            .filter(|(page, _)| !page.is_pinned())
            .map(|(_, tab)| tab.key())
            .collect();
        // Those of a connection that does not work today are not lost.
        keys.extend(self.imp().waiting_tabs.borrow().iter().cloned());
        let selected = self.imp().waiting_selection.borrow().clone();
        let selected = selected.or_else(|| Some(self.current_tab()?.key()));
        let settings = settings::app();
        let saved = settings
            .set_strv("open-tabs", keys)
            .and_then(|()| settings.set_string("selected-tab", &selected.unwrap_or_default()));
        if let Err(error) = saved {
            tracing::warn!("could not save the open tabs: {error}");
        }
    }

    /// Opens the tabs from last time whose connection is ready.
    fn restore_tabs(&self) {
        let imp = self.imp();
        let waiting = imp.waiting_tabs.take();
        if waiting.is_empty() {
            return;
        }
        let mut still_waiting = Vec::new();
        let mut found = Vec::new();
        for key in waiting {
            match self.find(&key) {
                Found::Yes(node) => found.push(node),
                Found::NotYet => still_waiting.push(key),
                Found::Never => {}
            }
        }
        imp.waiting_tabs.replace(still_waiting);
        for node in found {
            let key = node.key();
            let mut tabs = self.views().into_iter().flat_map(|view| view.tabs());
            if tabs.any(|(_, tab)| tab.key() == key) {
                continue;
            }
            let page = self.add_tab(node, Some(self.old_position(&key)));
            if let Ok(tab) = page.child().downcast::<VcTab>() {
                tab.keep();
            }
            if imp.waiting_selection.borrow().as_ref() == Some(&key) {
                imp.tab_view.set_selected_page(&page);
            }
        }
        // It will not come any more, such as the tab of a deleted VM.
        let waiting = imp.waiting_tabs.borrow();
        imp.waiting_selection
            .borrow_mut()
            .take_if(|key| !waiting.contains(key));
        drop(waiting);
        self.save_tabs();
    }

    /// Where a tab from last time goes among those that are there already.
    fn old_position(&self, key: &str) -> i32 {
        let old = self.imp().old_tabs.borrow();
        let index = |key: &str| old.iter().position(|old| old == key);
        let before = |tab: &VcTab| {
            matches!(tab.node(), Node::Home)
                || index(&tab.key()).is_some_and(|other| Some(other) < index(key))
        };
        let tabs = self.tabs();
        let after = tabs.iter().rposition(|(_, tab)| before(tab));
        after.map_or(0, |position| position as i32 + 1)
    }

    fn find(&self, key: &str) -> Found {
        if key == Node::Logs.key() {
            return Found::Yes(Node::Logs);
        }
        // See `Node::key`.
        let uri = key.split(' ').nth(1).unwrap_or_default();
        let Some(connection) = self.library().connection(uri) else {
            return Found::Never;
        };
        let capabilities = connection.capabilities();
        let vms = items(connection.vms()).into_iter().map(Node::Vm);
        let networks = capabilities
            .networks
            .then(|| Node::Networks(connection.clone()));
        let storage = capabilities
            .storage_pools
            .then(|| Node::Storage(connection.clone()));
        let node = [Node::Connection(connection.clone())]
            .into_iter()
            .chain(networks)
            .chain(storage)
            .chain(vms)
            .find(|node| node.key() == key);
        match node {
            Some(node) => Found::Yes(node),
            None if connection.state() == ConnectionState::Connected => Found::Never,
            None => Found::NotYet,
        }
    }

    // Actions

    fn set_up_actions(&self) {
        self.imp().vm_menu.set_create_popup_func(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |button| {
                let vm_actions = view.imp().vm_actions.borrow();
                let vm = vm_actions.as_ref().map(|(vm, _)| vm);
                let menu = vm.map(|vm| vm_actions::menu(vm, &view, true));
                button.set_menu_model(menu.as_ref());
            }
        ));
        let add = |name: &str, react: fn(&Self)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(glib::clone!(
                #[weak(rename_to = view)]
                self,
                move |_, _| react(&view)
            ));
            self.imp().actions.add_action(&action);
        };
        add("new-vm", |view| {
            let Some(connection) = view.target(|has| has.create) else {
                return;
            };
            view.new_vm(&connection);
        });
        let new_vm_on = gio::SimpleAction::new("new-vm-on", Some(glib::VariantTy::STRING));
        new_vm_on.connect_activate(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, uri| {
                let uri = uri.and_then(glib::Variant::str).unwrap_or_default();
                if let Some(connection) = view.library().connection(uri) {
                    view.new_vm(&connection);
                }
            }
        ));
        self.imp().actions.add_action(&new_vm_on);
        add("new-network", |view| {
            if let Some(connection) = view.target(|has| has.networks) {
                let step = Step::new("network.add", N_("Open Add Network"));
                step.run(|| view.add_object(Node::Networks(connection)));
            }
        });
        add("new-pool", |view| {
            if let Some(connection) = view.target(|has| has.storage_pools) {
                let step = Step::new("pool.add", N_("Open Add Pool"));
                step.run(|| view.add_object(Node::Storage(connection)));
            }
        });
        add("search", |view| {
            let main = view.main();
            main.present();
            main.imp().split_view.set_show_sidebar(true);
            main.imp().sidebar.focus_search();
        });
        add("home", |view| {
            view.open(Node::Home, true);
        });
        add("logs", |view| {
            Step::new("app.logs", N_("Show the logs")).run(|| view.show_logs(Show::All));
        });
        add("toggle-sidebar", |view| {
            let split_view = &view.imp().split_view;
            split_view.set_show_sidebar(!split_view.shows_sidebar());
        });
        add("previous-tab", |view| {
            view.imp().tab_view.select_previous_page();
        });
        add("next-tab", |view| {
            view.imp().tab_view.select_next_page();
        });
        add("close-tab", |view| {
            if let Some(page) = view.imp().tab_view.selected_page() {
                view.close_tab(&page);
            }
        });
        add("attach-tab", |view| {
            if let Some(page) = view.imp().tab_view.selected_page() {
                view.attach(&page);
            }
        });
        add("show-console", |view| view.show_vm_view("console"));
        add("show-details", |view| view.show_vm_view("details"));
        add("show-snapshots", |view| view.show_vm_view("snapshots"));
        add("fullscreen", |view| {
            let step = match view.is_fullscreen() {
                true => Step::new("console.leave-fullscreen", N_("Leave fullscreen")),
                false => Step::new("console.fullscreen", N_("Show the console in fullscreen")),
            };
            let vm = view.current_tab().and_then(|tab| tab.vm());
            let step = vm.iter().fold(step, Step::vm);
            step.run(|| view.toggle_fullscreen());
        });
        add("vm-settings", |view| {
            if let Some(vm) = view.current_tab().and_then(|tab| tab.vm()) {
                let step = Step::new("vm.settings", N_("Open the settings"));
                step.vm(&vm).run(|| view.edit_settings());
            }
        });
        add("check-computer", |view| {
            let step = Step::new("app.check-computer", N_("Check this computer"));
            step.run(|| {
                let main = view.main();
                main.present();
                main.show_first_run();
            });
        });
        add("preferences", |view| {
            Step::new("app.preferences", N_("Open the preferences")).run(|| {
                VcPreferences::new(view.library()).present(Some(view));
            });
        });
        add("shortcuts", |view| shortcuts::dialog().present(Some(view)));
        add("credits", |view| {
            Step::new("app.credits", N_("Open the credits")).run(|| {
                tracing::debug!("credits opened");
                VcCredits::default().present(Some(view));
            });
        });
        add("about", |view| about().present(Some(view)));

        // For dialogs, which cannot reach this view themselves. 0 is no step.
        let step = gio::SimpleAction::new("show-step", Some(glib::VariantTy::UINT64));
        step.connect_activate(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, step| {
                let show = match step.and_then(glib::Variant::get::<u64>) {
                    None | Some(0) => Show::All,
                    Some(step) => Show::Step(step),
                };
                let step = Step::new("app.logs", N_("Show the logs"));
                step.run(|| view.show_logs(show));
            }
        ));
        self.imp().actions.add_action(&step);

        let toast = gio::SimpleAction::new("toast", Some(glib::VariantTy::STRING));
        toast.connect_activate(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, text| {
                if let Some(text) = text.and_then(glib::Variant::str) {
                    view.show_toast(text);
                }
            }
        ));
        self.imp().actions.add_action(&toast);
    }

    /// The connection for something new: that of the current page if it is
    /// about one, or else the one from the preferences, or the first one that
    /// works.
    fn target(&self, can: fn(&Capabilities) -> bool) -> Option<VcConnection> {
        // Nothing behind the welcome page reacts.
        if self.imp().root.visible_child_name().as_deref() != Some("library") {
            return None;
        }
        let works = |connection: &VcConnection| {
            connection.state() == ConnectionState::Connected && can(&connection.capabilities())
        };
        let node = self.current_tab().map(|tab| tab.node());
        let here = node
            .filter(|node| !matches!(node, Node::Vm(_)))
            .and_then(|node| node.connection());
        let preferred = settings::app().string("new-vm-connection");
        here.into_iter()
            .chain(self.library().connection(&preferred))
            .chain(self.library().iter())
            .find(works)
    }

    /// Opens the wizard.
    fn new_vm(&self, connection: &VcConnection) {
        let step = Step::new("vm.new", N_("Open the wizard for new VMs"));
        step.target(connection.uri()).run(|| {
            if let Some(ui) = connection.provider_id().and_then(providers::ui) {
                ui.new_vm(self, connection);
            }
        });
    }

    /// Greys out what no connection can do now.
    fn update_new_actions(&self) {
        let has = |can| self.target(can).is_some();
        self.enable("new-vm", has(|has| has.create));
        self.enable("new-network", has(|has| has.networks));
        self.enable("new-pool", has(|has| has.storage_pools));
    }

    fn add_object(&self, node: Node) {
        let view = self.open(node, true);
        if let Some(tab) = view.current_tab() {
            tab.add_object();
        }
    }

    pub fn close_tab(&self, page: &adw::TabPage) {
        let step = Step::new("app.close-tab", N_("Close a tab"));
        step.run(|| self.imp().tab_view.close_page(page));
    }

    /// All tabs of this window but Home, which stays.
    pub fn closable_tabs(&self) -> Vec<(adw::TabPage, VcTab)> {
        let mut tabs = self.tabs();
        tabs.retain(|(page, _)| !page.is_pinned());
        tabs
    }

    /// Closes all tabs but `keep`. Those with notes that are not saved ask one
    /// after the other, and Cancel keeps the rest of them.
    pub fn close_tabs(&self, keep: Option<&adw::TabPage>) {
        let mut tabs = self.closable_tabs();
        tabs.retain(|(page, _)| Some(page) != keep);
        let step = match keep {
            Some(_) => Step::new("app.close-other-tabs", N_("Close the other tabs")),
            None => Step::new("app.close-all-tabs", N_("Close all tabs")),
        };
        step.run(|| {
            let tab_view = &self.imp().tab_view;
            if let Some(keep) = keep {
                tab_view.set_selected_page(keep);
            }
            let (asking, others): (Vec<_>, Vec<_>) = tabs
                .into_iter()
                .partition(|(_, tab)| tab.unsaved_notes().is_some());
            for (page, _) in others {
                tab_view.close_page(&page);
            }
            steps::spawn(async move {
                for (_, tab) in asking {
                    // It can close or move while another one asks.
                    let Some(view) = Self::of_tab(&tab) else {
                        continue;
                    };
                    let tab_view = &view.imp().tab_view;
                    tab_view.set_selected_page(&tab_view.page(&tab));
                    if let Some(notes) = tab.unsaved_notes()
                        && !notes.may_leave().await
                    {
                        return;
                    }
                    if let Some(view) = Self::of_tab(&tab) {
                        let tab_view = &view.imp().tab_view;
                        tab_view.close_page(&tab_view.page(&tab));
                    }
                }
            });
        });
    }

    pub fn add_actions_to(&self, window: &impl IsA<gio::ActionMap>) {
        let actions = &self.imp().actions;
        for name in actions.list_actions() {
            if let Some(action) = actions.lookup_action(&name) {
                window.add_action(&action);
            }
        }
    }

    fn enable(&self, name: &str, enabled: bool) {
        let action = self.imp().actions.lookup_action(name);
        if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
            action.set_enabled(enabled);
        }
    }

    /// The settings of the VM in the current tab.
    pub fn edit_settings(&self) {
        if let Some(vm) = self.current_tab().and_then(|tab| tab.vm())
            && let Some(ui) = settings_ui(&vm)
        {
            ui.edit_settings(self.upcast_ref(), &vm, None);
        }
    }

    /// Opens the Logs page, at what `show` says.
    pub fn show_logs(&self, show: Show) {
        let view = self.open(Node::Logs, true);
        if let Some(page) = view.current_tab().and_then(|tab| tab.logs_page()) {
            page.show(show);
        }
    }

    /// The app crashed last time, or the computer did. `path` is the log.
    pub fn tell_of_unclean_end(&self, path: PathBuf) {
        let toast = adw::Toast::builder()
            .title(gettext("Virtual Commando did not close properly last time"))
            .button_label(gettext("Show _Log"))
            .timeout(0)
            .build();
        toast.connect_button_clicked(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| {
                let step = Step::new("app.logs", N_("Show the log of the last session"));
                step.run(|| view.show_logs(Show::Run(path.clone())));
            }
        ));
        self.imp().toasts.add_toast(toast);
    }

    // Fullscreen

    pub fn is_fullscreen(&self) -> bool {
        self.imp().fullscreen.borrow().is_some()
    }

    fn toggle_fullscreen(&self) {
        let imp = self.imp();
        if self.is_fullscreen() {
            return self.leave_fullscreen();
        }
        let Some(tab) = self.current_tab() else {
            return;
        };
        let Some(page) = tab.vm_page().filter(|page| page.has_view("console")) else {
            return;
        };
        page.show_view("console");
        imp.fullscreen.replace(Some(tab));
        imp.split_view.set_show_sidebar(false);
        imp.content.set_reveal_top_bars(false);
        page.set_fullscreen(true);
        if let Some(window) = self.root().and_downcast::<gtk::Window>() {
            window.fullscreen();
        }
    }

    /// Also when the desktop ended it.
    pub fn leave_fullscreen(&self) {
        let imp = self.imp();
        let Some(tab) = imp.fullscreen.take() else {
            return;
        };
        if let Some(page) = tab.vm_page() {
            page.set_fullscreen(false);
        }
        imp.content.set_reveal_top_bars(true);
        imp.split_view.set_show_sidebar(self.wants_sidebar());
        if let Some(window) = self.root().and_downcast::<gtk::Window>() {
            window.unfullscreen();
        }
    }

    /// The window calls this for all keys, before it uses them itself.
    pub fn handle_key(
        &self,
        is_pressed: bool,
        key: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
    ) -> glib::Propagation {
        let page = self.current_tab().and_then(|tab| tab.vm_page());
        page.map_or(glib::Propagation::Proceed, |page| {
            page.console().handle_key(is_pressed, key, keycode, state)
        })
    }

    /// Goes to the tab of `vm`, and there to its console, details or snapshots.
    pub fn open_vm_at(&self, vm: &VcVm, name: &str) {
        self.open(Node::Vm(vm.clone()), true).show_vm_view(name);
    }

    fn show_vm_view(&self, name: &str) {
        if let Some(page) = self.current_tab().and_then(|tab| tab.vm_page()) {
            page.show_view(name);
        }
    }
}

/// Opening a tab, for the log.
fn open_step(node: &Node) -> Step {
    let step = Step::new("app.open-tab", N_("Open a tab"));
    match node {
        Node::Vm(vm) => step.vm(vm),
        node => step.target(node.key()),
    }
}

/// `None` when the app cannot change the settings of a VM.
pub fn settings_ui(vm: &VcVm) -> Option<&'static dyn ProviderUi> {
    vm.connection()?.provider_id().and_then(providers::ui)
}

enum Found {
    Yes(Node),
    /// Its connection is not open yet.
    NotYet,
    Never,
}

fn about() -> adw::AboutDialog {
    adw::AboutDialog::builder()
        .application_name("Virtual Commando")
        .application_icon(config::APP_ID)
        .version(config::VERSION)
        .developer_name("Mr-Tinkerer")
        .license_type(gtk::License::Gpl30)
        .website("https://github.com/Mr-Tinkerer/virtual-commando")
        .issue_url("https://github.com/Mr-Tinkerer/virtual-commando/issues")
        .build()
}
