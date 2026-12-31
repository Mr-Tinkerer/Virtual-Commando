// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Tabs in windows of their own. Such a window shows a `VcMainView` without a
//! sidebar and without Home. A tab moves between windows as it is, so the
//! console in it stays connected.
//!
//! The view of the main window knows all others. It closes them when it closes.

use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};

use crate::library::{VcVm, items};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;
use crate::tab::VcTab;
use crate::{vm_actions, window};

/// The header bar needs less room without a sidebar next to it.
const NARROW: f64 = 700.0;
/// How long a drop on the desktop may take.
const DROP_TIME: Duration = Duration::from_secs(1);

/// Where to talk to the user about something that takes a while. The window that
/// it was started in can be gone by then, and this does not keep its view.
#[derive(Clone)]
pub struct Place {
    view: glib::WeakRef<VcMainView>,
    main: glib::WeakRef<VcMainView>,
}

impl Place {
    pub fn new(view: &VcMainView) -> Self {
        Self {
            view: view.downgrade(),
            main: view.main().downgrade(),
        }
    }

    /// The same view as long as its window is open, then the one with the tab
    /// of `vm`, or else the main one. There is none when the app closes.
    pub fn view(&self, vm: &VcVm) -> Option<VcMainView> {
        let main = self.main.upgrade()?;
        let views = main.views();
        let started_in = self.view.upgrade().filter(|view| views.contains(view));
        let has_tab = |view: &VcMainView| {
            let tabs = view.tabs();
            tabs.iter().any(|(_, tab)| tab.vm().as_ref() == Some(vm))
        };
        started_in
            .or_else(|| views.into_iter().find(has_tab))
            .or(Some(main))
    }
}

impl VcMainView {
    /// For the window of a tab. It has no tabs yet.
    fn new_detached(main: &Self) -> Self {
        let view: Self = glib::Object::new();
        let imp = view.imp();
        let _ = imp.library.set(main.library().clone());
        imp.main.set(Some(main));
        imp.split_view.set_sidebar(gtk::Widget::NONE);
        imp.split_view.set_enable_show_gesture(false);
        imp.header.remove(&*imp.sidebar_button);
        imp.narrow
            .set_condition(Some(&adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                NARROW,
                adw::LengthUnit::Sp,
            )));
        imp.tab_bar.set_autohide(true);
        view.set_up();
        for property in ["n-pages", "is-transferring-page"] {
            imp.tab_view.connect_notify_local(
                Some(property),
                glib::clone!(
                    #[weak]
                    view,
                    move |_, _| view.close_if_empty()
                ),
            );
        }
        view
    }

    pub fn is_detached(&self) -> bool {
        self.imp().main.upgrade().is_some()
    }

    /// The view of the main window.
    pub fn main(&self) -> Self {
        let main = self.imp().main.upgrade();
        main.unwrap_or_else(|| self.clone())
    }

    /// Those of all windows, the main one first.
    pub fn views(&self) -> Vec<Self> {
        let main = self.main();
        let detached = main.imp().detached.borrow().clone();
        [main].into_iter().chain(detached).collect()
    }

    /// The view that `tab` is in. While the user drags it, there is none.
    pub fn of_tab(tab: &VcTab) -> Option<Self> {
        tab.ancestor(Self::static_type()).and_downcast()
    }

    pub fn window(&self) -> Option<gtk::Window> {
        self.root().and_downcast()
    }

    /// Brings its window to the front.
    pub fn present(&self) {
        if let Some(window) = self.window() {
            window.present();
        }
    }

    /// Opens a window for a tab, about as large as the tab is here.
    fn open_window(&self) -> Option<Self> {
        let window = self.window()?;
        let app = window.application()?;
        let main = self.main();
        let view = Self::new_detached(&main);
        main.imp().detached.borrow_mut().push(view.clone());
        // Also right for a maximized window, which this doesn't count.
        let (width, height) = window.default_size();
        let around = window.width() - self.imp().content.width();
        window::new_detached(&app, &view, (width - around, height)).present();
        Some(view)
    }

    /// Gives the tab of `page` a window of its own.
    pub fn detach(&self, page: &adw::TabPage) {
        if page.is_pinned() {
            return;
        }
        detach_step(page.child().downcast_ref()).run(|| {
            if let Some(view) = self.open_window() {
                let tab_view = &self.imp().tab_view;
                tab_view.transfer_page(page, &view.imp().tab_view, 0);
            }
        });
    }

    /// Puts the tab of `page` back into the main window.
    pub fn attach(&self, page: &adw::TabPage) {
        let main = self.main();
        if main == *self {
            return;
        }
        let step = Step::new("app.attach-tab", N_("Move a tab back to the main window"));
        about(step, page.child().downcast_ref()).run(|| {
            let tab_view = &main.imp().tab_view;
            let end = tab_view.n_pages();
            self.imp().tab_view.transfer_page(page, tab_view, end);
            main.present();
        });
    }

    /// Whether closing the main window, and all others with it, would lose
    /// changes that are not applied, such as in the VM settings. Then their
    /// dialog asks about them. For a single window, libadwaita does that.
    pub fn asks_about_changes(&self) -> bool {
        let views = self.views();
        views.iter().any(Self::asks_about_own_changes)
            || views
                .iter()
                .any(|view| view.asks_about_notes(self.window()))
    }

    /// Whether a tab here has notes that are not saved. Asks about them, and
    /// closes `window` after that.
    pub fn asks_about_notes(&self, window: Option<gtk::Window>) -> bool {
        let tabs = self.tabs();
        let mut unsaved = tabs
            .iter()
            .filter_map(|(page, tab)| Some((page, tab.unsaved_notes()?)));
        let Some((page, notes)) = unsaved.next() else {
            return false;
        };
        tracing::info!("the window stays open, because of notes that are not saved");
        self.imp().tab_view.set_selected_page(page);
        self.present();
        let window = window.map(|window| window.downgrade());
        steps::spawn(async move {
            if notes.may_leave().await
                && let Some(window) = window.and_then(|window| window.upgrade())
            {
                window.close();
            }
        });
        true
    }

    fn asks_about_own_changes(&self) -> bool {
        let Some(window) = self.window().and_downcast::<adw::ApplicationWindow>() else {
            return false;
        };
        let dialogs = items::<adw::Dialog>(&window.dialogs());
        let Some(dialog) = dialogs.iter().find(|dialog| !dialog.can_close()) else {
            return false;
        };
        tracing::info!("the window stays open, because of changes that are not applied");
        // It can be asking already.
        let is_asking = |dialog: adw::Dialog| dialog.is::<adw::AlertDialog>();
        if !window.visible_dialog().is_some_and(is_asking) {
            dialog.close();
        }
        // The user can be in another window.
        window.present();
        true
    }

    /// Its tabs close with it. Their VMs keep running.
    pub fn window_closed(&self) {
        let main = self.main();
        if main == *self {
            // They come back next time.
            self.imp().may_save_tabs.set(false);
            for view in self.imp().detached.take() {
                if let Some(window) = view.window() {
                    window.destroy();
                }
            }
            return;
        }
        for (_, tab) in self.tabs() {
            tracing::info!(tab = tab.key(), "tab closed with its window");
        }
        main.imp().detached.borrow_mut().retain(|view| view != self);
        main.save_tabs();
    }

    fn close_if_empty(&self) {
        let is_empty = |view: &Self| {
            let tab_view = &view.imp().tab_view;
            tab_view.n_pages() == 0 && !tab_view.is_transferring_page()
        };
        if is_empty(self) {
            // The tab view is still at work.
            glib::idle_add_local_once(glib::clone!(
                #[weak(rename_to = view)]
                self,
                move || {
                    if is_empty(&view)
                        && let Some(window) = view.window()
                    {
                        window.destroy();
                    }
                }
            ));
        }
    }

    // The menu of a tab

    pub fn set_up_tab_menu(&self) {
        let imp = self.imp();
        let menu = gio::Menu::new();
        // Filled for each tab.
        let about_vm = gio::Menu::new();
        menu.append_section(None, &about_vm);
        let windows = gio::Menu::new();
        if self.is_detached() {
            let text = gettext("Move _Back to Main Window");
            windows.append(Some(&text), Some("tab.attach"));
        }
        windows.append(Some(&gettext("_Detach Tab")), Some("tab.detach"));
        menu.append_section(None, &windows);
        let close = gio::Menu::new();
        close.append(Some(&gettext("_Close Tab")), Some("tab.close"));
        close.append(Some(&gettext("Close _Others")), Some("tab.close-others"));
        close.append(Some(&gettext("Close _All")), Some("tab.close-all"));
        menu.append_section(None, &close);
        imp.tab_view.set_menu_model(Some(&menu));

        let actions = imp.tab_actions.clone();
        let add = |name: &str, react: fn(&Self, &adw::TabPage)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(glib::clone!(
                #[weak(rename_to = view)]
                self,
                move |_, _| {
                    if let Some(page) = view.imp().menu_page.upgrade() {
                        react(&view, &page);
                    }
                }
            ));
            actions.add_action(&action);
            action
        };
        let attach = add("attach", Self::attach);
        let detach = add("detach", Self::detach);
        let close = add("close", Self::close_tab);
        let close_others = add("close-others", |view, page| view.close_tabs(Some(page)));
        let close_all = add("close-all", |view, _| view.close_tabs(None));
        self.insert_action_group("tab", Some(&actions));
        imp.tab_view.connect_setup_menu(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_, page| {
                view.imp().menu_page.set(page);
                let vm = page
                    .and_then(|page| page.child().downcast::<VcTab>().ok())
                    .and_then(|tab| tab.vm());
                if page.is_some() {
                    about_vm.remove_all();
                }
                if let Some(vm) = &vm {
                    // Not in a section of its own, because GTK would keep the
                    // old submenu when that goes.
                    vm_actions::fill_tab_menu(&about_vm, vm);
                }
                let actions = vm.map(|vm| vm_actions::group(&vm, &view));
                view.insert_action_group(vm_actions::TAB_VM, actions.as_ref());
                // Without one, the menu has closed.
                let can_move = page.is_some_and(|page| !page.is_pinned());
                let is_alone = view.is_alone();
                attach.set_enabled(can_move);
                detach.set_enabled(can_move && !is_alone);
                close.set_enabled(can_move);
                let count = view.closable_tabs().len();
                close_others.set_enabled(count > usize::from(can_move));
                close_all.set_enabled(count > 0);
            }
        ));
    }

    // Dragging

    /// libadwaita asks for a window when a tab was dropped on the desktop. It
    /// only learns of that on X11 and GNOME. Other Wayland desktops say no more
    /// than that nothing took the tab, and then it puts the tab back.
    pub fn set_up_dragging(&self) {
        let imp = self.imp();
        imp.tab_view.connect_create_window(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[upgrade_or]
            None,
            move |_| {
                let moving = view.main().imp().moving_tab.borrow().clone();
                let tab = moving.map(|(tab, _)| tab);
                let window = detach_step(tab.as_ref()).run(|| view.open_window());
                window.map(|view| view.imp().tab_view.get())
            }
        ));

        let pointer = gtk::DropControllerMotion::new();
        pointer.connect_enter(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |pointer, _, _| {
                view.imp().has_dragging_pointer.set(true);
                if let Some(drag) = pointer.drop().and_then(|drop| drop.drag()) {
                    view.follow_drag(&drag);
                }
            }
        ));
        pointer.connect_leave(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| view.imp().has_dragging_pointer.set(false)
        ));
        self.add_controller(pointer);

        // A window can fill the screen, so that there is no outside. Accepting
        // the tab here, but not taking it, makes libadwaita ask for a window.
        let content = gtk::DropTarget::new(adw::TabPage::static_type(), gdk::DragAction::MOVE);
        content.connect_accept(glib::clone!(
            #[weak(rename_to = view)]
            self,
            #[upgrade_or]
            false,
            move |_, drop| {
                let moving = view.main().imp().moving_tab.borrow().clone();
                let is_from_here =
                    moving.is_some_and(|(_, from)| from.upgrade().as_ref() == Some(&view));
                is_from_here && drop.formats().contains_type(adw::TabPage::static_type())
            }
        ));
        content.connect_drop(|_, _, _, _| true);
        imp.tab_view.add_controller(content);
    }

    /// Opens a window for the dragged tab if nothing outside took it.
    fn follow_drag(&self, drag: &gdk::Drag) {
        let main = self.main();
        let Some((tab, _)) = main.imp().moving_tab.borrow().clone() else {
            return;
        };
        if main.imp().drag.upgrade().as_ref() == Some(drag) {
            return;
        }
        main.imp().drag.set(Some(drag));
        let tab = tab.downgrade();
        // On X11 without a desktop window, GTK never ends a drop on the desktop.
        drag.connect_drop_performed(glib::clone!(
            #[strong]
            tab,
            move |drag| {
                let (drag, tab) = (drag.clone(), tab.clone());
                glib::timeout_add_local_once(DROP_TIME, move || {
                    if tab
                        .upgrade()
                        .is_some_and(|tab| Self::of_tab(&tab).is_none())
                    {
                        drag.emit_by_name::<()>("dnd-finished", &[]);
                    }
                });
            }
        ));
        drag.connect_cancel(move |_, reason| {
            if reason != gdk::DragCancelReason::Error {
                return;
            }
            let is_outside = |view: &Self| {
                let views = view.views();
                !views
                    .iter()
                    .any(|view| view.imp().has_dragging_pointer.get())
            };
            // libadwaita is still putting it back.
            let tab = tab.clone();
            glib::idle_add_local_once(move || {
                if let Some(tab) = tab.upgrade()
                    && let Some(view) = Self::of_tab(&tab)
                    && is_outside(&view)
                    && !view.is_alone()
                {
                    view.detach(&view.imp().tab_view.page(&tab));
                }
            });
        });
    }

    /// Whether this is the window of a single tab already.
    fn is_alone(&self) -> bool {
        self.is_detached() && self.imp().tab_view.n_pages() == 1
    }

    pub fn tab_detached(&self, page: &adw::TabPage) {
        if self.imp().tab_view.is_transferring_page()
            && let Ok(tab) = page.child().downcast()
        {
            let moving = (tab, self.downgrade());
            self.main().imp().moving_tab.replace(Some(moving));
        }
    }

    pub fn tab_attached(&self, page: &adw::TabPage) {
        let Some((tab, from)) = self.main().imp().moving_tab.take() else {
            return;
        };
        if from.upgrade().as_ref() != Some(self) {
            let is_detached = self.is_detached();
            tracing::info!(tab = tab.key(), is_detached, "tab moved to another window");
            tab.keep();
        }
        // It can have changed on the way.
        tab.decorate(page);
    }
}

fn detach_step(tab: Option<&VcTab>) -> Step {
    let step = Step::new("app.detach-tab", N_("Move a tab to its own window"));
    about(step, tab)
}

/// Says in the log which tab it was.
pub fn about(step: Step, tab: Option<&VcTab>) -> Step {
    match tab.map(|tab| (tab.vm(), tab)) {
        Some((Some(vm), _)) => step.vm(&vm),
        Some((None, tab)) => step.target(tab.key()),
        None => step,
    }
}
