// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the app did, and what went wrong (planning/07-logging.md, section 5).

mod row;
mod unlock;

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};
use virtual_commando_core::{ErrorDetail, ErrorKind, VcError};

use crate::library::Library;
use crate::logging::steps::{self, N_, Step};
use crate::logging::view::{self, Filter, Mode, Row};
use crate::logging::{self, Record, Run};
use crate::report_dialog::VcReportDialog;
use crate::widgets::let_text_shrink;
use crate::{errors, settings};

pub use row::step_text;
pub use unlock::{locked, unlock_all};

/// How long to wait after new lines, because they come in groups.
const PAUSE: Duration = Duration::from_millis(250);
/// How long the log thread can take to write what is waiting.
const PATIENCE: Duration = Duration::from_secs(2);

/// How long the list can move on after the wheel or a key.
const TOUCH: Duration = Duration::from_millis(500);

/// Where to open the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Show {
    /// This session.
    All,
    /// The name of a VM.
    Vm(String),
    /// The number of a step in this session.
    Step(u64),
    /// The file of an earlier session.
    Run(PathBuf),
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcLogsPage {
        pub library: OnceCell<Rc<Library>>,
        pub start: gtk::DropDown,
        pub end: gtk::Box,
        pub report: gtk::Button,
        /// Has Save Report when there is no room for the button.
        pub report_menu: gio::Menu,
        pub modes: adw::ToggleGroup,
        pub vms: gtk::DropDown,
        pub search: gtk::SearchEntry,
        pub banner: adw::Banner,
        pub problem: adw::Banner,
        pub stack: gtk::Stack,
        pub empty: adw::StatusPage,
        pub list: gtk::ListView,
        pub scrolled: gtk::ScrolledWindow,

        pub rows: OnceCell<gio::ListStore>,
        pub records: RefCell<Vec<Arc<Record>>>,
        /// The number of the first record that is not in `records`.
        pub next: Cell<u64>,
        pub edition: Cell<u64>,
        pub filter: RefCell<Filter>,
        /// The choices of `start`, newest first. The first is this session.
        pub runs: RefCell<Vec<Option<PathBuf>>>,
        /// Goes up with each time it loads, so that a slow one is not shown.
        pub loading: Cell<u32>,
        pub is_loading: Cell<bool>,
        /// Whether the end stays in view when lines are added.
        pub follows: Cell<bool>,
        /// When the user last did something that can scroll.
        pub touched: Cell<Option<Instant>>,
        pub wanted_step: Cell<Option<u64>>,
        /// While code changes the filters.
        pub is_updating: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcLogsPage {
        const NAME: &'static str = "VcLogsPage";
        type Type = super::VcLogsPage;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for VcLogsPage {}
    impl WidgetImpl for VcLogsPage {}
    impl BinImpl for VcLogsPage {}
}

glib::wrapper! {
    pub struct VcLogsPage(ObjectSubclass<imp::VcLogsPage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcLogsPage {
    pub fn new(library: &Rc<Library>) -> Self {
        let page: Self = glib::Object::new();
        let _ = page.imp().library.set(Rc::clone(library));
        page.set_up_header();
        page.set_up_list();
        page.set_up_toolbar();
        page.lay_out();
        page.follow_log();
        page.find_runs();
        page.load();
        page
    }

    pub fn show(&self, show: Show) {
        let imp = self.imp();
        let mut filter = Filter::default();
        let mut run = None;
        imp.wanted_step.set(None);
        imp.follows.set(true);
        match show {
            Show::All => {}
            Show::Vm(name) => filter.vm = Some(name),
            Show::Step(step) => {
                filter.open.insert(step, true);
                imp.wanted_step.set(Some(step));
            }
            Show::Run(path) => run = Some(path),
        }
        imp.is_updating.set(true);
        imp.modes.set_active_name(Some(mode_name(filter.mode)));
        imp.search.set_text("");
        imp.filter.replace(filter);
        imp.is_updating.set(false);
        if self.run() == run {
            self.update_vms();
            self.refresh();
        } else {
            let position = imp.runs.borrow().iter().position(|other| *other == run);
            let position = position.unwrap_or_else(|| {
                // It is not known yet.
                let path = run.clone().unwrap_or_default();
                self.add_run(&path);
                imp.runs.borrow().len() - 1
            });
            imp.start.set_selected(u32::try_from(position).unwrap_or(0));
        }
    }

    /// The choice of the session.
    pub fn start_widget(&self) -> gtk::Widget {
        self.imp().start.clone().upcast()
    }

    /// Save Report and the menu.
    pub fn end_widget(&self) -> gtk::Widget {
        self.imp().end.clone().upcast()
    }

    /// The file of the earlier session on the page.
    fn run(&self) -> Option<PathBuf> {
        let imp = self.imp();
        let runs = imp.runs.borrow();
        runs.get(imp.start.selected() as usize).cloned().flatten()
    }

    fn set_up_header(&self) {
        let imp = self.imp();
        imp.start
            .set_model(Some(&gtk::StringList::new(&[&gettext("This session")])));
        imp.start
            .set_tooltip_text(Some(&gettext("Choose the session")));
        let_text_shrink(&imp.start);
        imp.runs.replace(vec![None]);
        imp.start.connect_selected_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.load()
        ));

        let content = adw::ButtonContent::builder()
            .icon_name("document-save-symbolic")
            .label(gettext("Save _Report…"))
            .use_underline(true)
            .can_shrink(true)
            .build();
        imp.report.set_child(Some(&content));
        imp.report.set_action_name(Some("logs.report"));

        let menu = gio::Menu::new();
        menu.append_section(None, &imp.report_menu);
        let first = gio::Menu::new();
        first.append(
            Some(&gettext("_Detailed Logging")),
            Some("logs.detailed-logging"),
        );
        first.append(Some(&gettext("_Open Log Folder")), Some("logs.open-folder"));
        menu.append_section(None, &first);
        let second = gio::Menu::new();
        second.append(Some(&gettext("De_lete Logs…")), Some("logs.delete"));
        menu.append_section(None, &second);
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(gettext("More"))
            .menu_model(&menu)
            .build();

        imp.end.set_spacing(6);
        imp.end.append(&imp.report);
        imp.end.append(&more);

        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&settings::app().create_action("detailed-logging"));
        let add = |name: &str, react: fn(&Self)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, _| react(&page)
            ));
            actions.add_action(&action);
        };
        add("report", |page| {
            Step::new("logs.report", N_("Open Save Report")).run(|| {
                let library = page.imp().library.get().expect("set by new()");
                VcReportDialog::new(library, page.run()).present(Some(page));
            });
        });
        add("open-folder", |page| {
            Step::new("logs.open-folder", N_("Open the log folder")).run(|| page.open_folder());
        });
        add("delete", |page| {
            steps::spawn(glib::clone!(
                #[strong]
                page,
                async move { page.ask_to_delete().await }
            ));
        });
        // The buttons are in the header bar, which is not inside this page.
        imp.end.insert_action_group("logs", Some(&actions));
        self.insert_action_group("logs", Some(&actions));
    }

    /// In a very narrow window, Save Report moves into the menu.
    pub fn set_tight(&self, is_tight: bool) {
        let imp = self.imp();
        if imp.report.is_visible() != is_tight {
            return;
        }
        imp.report.set_visible(!is_tight);
        if is_tight {
            let text = gettext("Save _Report…");
            imp.report_menu.append(Some(&text), Some("logs.report"));
        } else {
            imp.report_menu.remove_all();
        }
    }

    fn set_up_toolbar(&self) {
        let imp = self.imp();
        for (mode, label) in [
            (Mode::Steps, gettext("Steps")),
            (Mode::Problems, gettext("Problems")),
            (Mode::Everything, gettext("Everything")),
        ] {
            let toggle = adw::Toggle::builder().name(mode_name(mode)).label(label);
            imp.modes.add(toggle.build());
        }
        imp.modes.set_active_name(Some(mode_name(Mode::default())));
        imp.modes.connect_active_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |modes| {
                let mode = match modes.active_name().as_deref() {
                    Some("problems") => Mode::Problems,
                    Some("everything") => Mode::Everything,
                    _ => Mode::Steps,
                };
                page.change_filter(|filter| filter.mode = mode);
            }
        ));

        let_text_shrink(&imp.vms);
        imp.vms.set_tooltip_text(Some(&gettext("Only show one VM")));
        imp.vms.connect_selected_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |vms| {
                let name = vms.selected_item().and_downcast::<gtk::StringObject>();
                let name = name.filter(|_| vms.selected() > 0);
                let name = name.map(|name| name.string().into());
                page.change_filter(|filter| filter.vm = name);
            }
        ));

        imp.search
            .set_placeholder_text(Some(&gettext("Search the log")));
        imp.search.connect_search_changed(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |search| {
                let text = search.text().into();
                page.change_filter(|filter| filter.text = text);
            }
        ));
    }

    fn change_filter(&self, change: impl FnOnce(&mut Filter)) {
        let imp = self.imp();
        if imp.is_updating.get() {
            return;
        }
        change(&mut imp.filter.borrow_mut());
        self.refresh();
    }

    fn set_up_list(&self) {
        let imp = self.imp();
        let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
        imp.list
            .set_model(Some(&gtk::MultiSelection::new(Some(rows.clone()))));
        let _ = imp.rows.set(rows);
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_bind(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
                let Some(row) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
                    return;
                };
                item.set_child(Some(&row::widget(&page, &row.borrow::<Row>())));
            }
        ));
        factory.connect_unbind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            item.set_child(gtk::Widget::NONE);
        });
        imp.list.set_factory(Some(&factory));
        imp.list.add_css_class("log");
        imp.list
            .update_property(&[gtk::accessible::Property::Label(&gettext("Log"))]);
        imp.list.connect_activate(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_, position| {
                let row = page.imp().rows.get().and_then(|rows| rows.item(position));
                let Some(row) = row.and_downcast::<glib::BoxedAnyObject>() else {
                    return;
                };
                let row = row.borrow::<Row>().clone();
                page.toggle(&row);
            }
        ));

        let copy = gio::SimpleAction::new("copy", None);
        copy.connect_activate(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_, _| page.copy()
        ));
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&copy);
        imp.list.insert_action_group("log", Some(&actions));
        let shortcuts = gtk::ShortcutController::new();
        shortcuts.add_shortcut(
            gtk::Shortcut::builder()
                .trigger(&gtk::ShortcutTrigger::parse_string("<Control>c").expect("valid"))
                .action(&gtk::NamedAction::new("log.copy"))
                .build(),
        );
        imp.list.add_controller(shortcuts);

        let menu = gio::Menu::new();
        menu.append(Some(&gettext("_Copy")), Some("log.copy"));
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_parent(&imp.list);
        imp.list.connect_destroy(glib::clone!(
            #[weak]
            popover,
            move |_| popover.unparent()
        ));
        let click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = page)]
            self,
            #[weak]
            popover,
            move |_, _, x, y| {
                if page.selected().is_empty() {
                    return;
                }
                #[expect(clippy::cast_possible_truncation)]
                let place = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
                popover.set_pointing_to(Some(&place));
                popover.popup();
            }
        ));
        imp.list.add_controller(click);
    }

    fn lay_out(&self) {
        let imp = self.imp();
        imp.follows.set(true);
        self.watch_the_user();
        imp.scrolled
            .vadjustment()
            .connect_value_changed(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |place| page.note_scrolling(place)
            ));
        imp.search.set_hexpand(true);
        imp.search.set_max_width_chars(28);
        imp.search.set_halign(gtk::Align::End);
        let tools = adw::WrapBox::builder()
            .child_spacing(12)
            .line_spacing(6)
            .margin_top(18)
            .margin_bottom(12)
            .margin_start(18)
            .margin_end(18)
            .build();
        tools.append(&imp.modes);
        tools.append(&imp.vms);
        tools.append(&imp.search);

        imp.scrolled.set_child(Some(&imp.list));
        imp.scrolled.set_vexpand(true);
        imp.scrolled.set_propagate_natural_height(true);
        imp.scrolled.set_overflow(gtk::Overflow::Hidden);
        imp.scrolled.add_css_class("card");
        imp.scrolled.set_valign(gtk::Align::Start);
        let note = gtk::Label::builder()
            .label(gettext(
                "Logs stay on this computer. Passwords and what you type into a VM are never logged.",
            ))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(9)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .build();
        content.append(&imp.scrolled);
        content.append(&note);

        imp.stack.add_named(&adw::Spinner::new(), Some("loading"));
        imp.stack.add_named(&content, Some("list"));
        imp.empty.set_icon_name(Some("edit-find-symbolic"));
        imp.stack.add_named(&imp.empty, Some("empty"));
        imp.stack.set_vexpand(true);

        imp.banner.set_title(&gettext(
            "Detailed logging is on, so the log fills up faster",
        ));
        imp.banner.set_button_label(Some(&gettext("_Turn Off")));
        imp.banner.connect_button_clicked(|_| {
            settings::effect("detailed-logging", "turned off", || {
                let _ = settings::app().set_boolean("detailed-logging", false);
            });
        });
        settings::app()
            .bind("detailed-logging", &imp.banner, "revealed")
            .get_only()
            .build();

        let all = gtk::Box::new(gtk::Orientation::Vertical, 0);
        all.append(&imp.banner);
        all.append(&imp.problem);
        all.append(&tools);
        all.append(&imp.stack);
        self.set_child(Some(&all));
    }

    /// Shows new lines of this session.
    fn follow_log(&self) {
        let news = logging::log().listen();
        // Not a step of the user, even if one opened the page.
        let page = self.downgrade();
        glib::spawn_future_local(async move {
            while news.recv().await.is_ok() {
                let Some(page) = page.upgrade() else { return };
                page.add_new();
                drop(page);
                glib::timeout_future(PAUSE).await;
            }
        });
    }

    fn add_new(&self) {
        let imp = self.imp();
        self.update_problem();
        if self.run().is_some() || imp.is_loading.get() {
            return;
        }
        let log = logging::log();
        if log.edition() != imp.edition.get() {
            self.load_again();
            return;
        }
        let new = log.since(imp.next.get());
        let Some((last, _)) = new.last() else { return };
        imp.next.set(last + 1);
        let new = new.into_iter().map(|(_, record)| record);
        imp.records.borrow_mut().extend(new);
        self.update_vms();
        self.refresh();
    }

    fn update_problem(&self) {
        let imp = self.imp();
        let log = logging::log();
        let text = if let Some(problem) = log.problem() {
            // Translators: {} is a reason in the language of the system.
            gettext("The log cannot be saved: {}").replace("{}", &problem)
        } else if log.is_full() && self.run().is_none() {
            gettext("This session is very long, so details are left out from now on")
        } else {
            String::new()
        };
        if !text.is_empty() {
            imp.problem.set_title(&glib::markup_escape_text(&text));
        }
        imp.problem.set_revealed(!text.is_empty());
    }

    /// Reads the session that is chosen.
    fn load(&self) {
        self.imp().stack.set_visible_child_name("loading");
        self.load_again();
    }

    /// Keeps the place in the list if it is the same session.
    fn load_again(&self) {
        let imp = self.imp();
        let loading = imp.loading.get() + 1;
        imp.loading.set(loading);
        imp.is_loading.set(true);
        let run = self.run();
        let page = self.downgrade();
        glib::spawn_future_local(async move {
            let loaded = gio::spawn_blocking(move || match run {
                Some(path) => read(&path).map(|records| Loaded {
                    records,
                    ..Loaded::default()
                }),
                None => Ok(read_this()),
            })
            .await;
            let Some(page) = page.upgrade() else { return };
            let imp = page.imp();
            if imp.loading.get() != loading {
                return;
            }
            let loaded = match loaded {
                Ok(Ok(loaded)) => loaded,
                Ok(Err(error)) => {
                    errors::show(&page, &unreadable(&error));
                    Loaded::default()
                }
                Err(_) => Loaded::default(),
            };
            imp.is_loading.set(false);
            imp.next.set(loaded.next);
            imp.edition.set(loaded.edition);
            imp.records.replace(loaded.records);
            page.update_problem();
            page.update_vms();
            page.refresh();
        });
    }

    fn update_vms(&self) {
        let imp = self.imp();
        let mut names = view::vms(&imp.records.borrow());
        let chosen = imp.filter.borrow().vm.clone();
        if let Some(chosen) = &chosen
            && !names.contains(chosen)
        {
            names.push(chosen.clone());
        }
        names.insert(0, gettext("All VMs"));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let position = names
            .iter()
            .skip(1)
            .position(|name| Some(*name) == chosen.as_deref());
        let model = imp.vms.model().and_downcast::<gtk::StringList>();
        let old: Vec<_> = model
            .iter()
            .flat_map(|model| (0..model.n_items()).filter_map(|at| model.string(at)))
            .collect();
        imp.is_updating.set(true);
        if old != names {
            imp.vms.set_model(Some(&gtk::StringList::new(&names)));
        }
        let position = position.map_or(0, |position| position + 1);
        imp.vms.set_selected(u32::try_from(position).unwrap_or(0));
        imp.is_updating.set(false);
    }

    /// Shows the rows that fit the filter, and changes only what is new.
    fn refresh(&self) {
        let imp = self.imp();
        if imp.is_loading.get() {
            return;
        }
        let new = view::rows(&imp.records.borrow(), &imp.filter.borrow());
        let rows = imp.rows.get().expect("set up");
        let old: Vec<Row> = rows
            .iter::<glib::BoxedAnyObject>()
            .flatten()
            .map(|row| row.borrow::<Row>().clone())
            .collect();
        let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let end = old[start..].iter().rev().zip(new[start..].iter().rev());
        let end = end.take_while(|(a, b)| a == b).count();
        let place_of = |at: usize| u32::try_from(at).unwrap_or(u32::MAX);
        let object = |row: &Row| glib::BoxedAnyObject::new(row.clone());
        if old.len() == new.len() {
            // For example unlocked ones. The others keep the list where it is.
            for at in (start..new.len() - end).filter(|at| old[*at] != new[*at]) {
                rows.splice(place_of(at), 1, &[object(&new[at])]);
            }
        } else {
            let removed = old.len() - end - start;
            let added: Vec<_> = new[start..new.len() - end].iter().map(object).collect();
            rows.splice(place_of(start), place_of(removed), &added);
        }

        if new.is_empty() {
            let filter = imp.filter.borrow();
            let is_filtered = filter.vm.is_some() || !filter.text.trim().is_empty();
            imp.empty.set_title(&if is_filtered {
                gettext("Nothing Found")
            } else if filter.mode == Mode::Problems {
                gettext("No Problems")
            } else {
                gettext("Nothing Logged Yet")
            });
        }
        let name = if new.is_empty() { "empty" } else { "list" };
        imp.stack.set_visible_child_name(name);

        let count = rows.n_items();
        if let Some(step) = imp.wanted_step.take() {
            let row = new.iter().position(|row| {
                view::is_step(&row.record)
                    && row.record.step.is_some_and(|other| other.step == step)
            });
            if let Some(row) = row.and_then(|row| u32::try_from(row).ok()) {
                imp.follows.set(false);
                self.scroll_to(row, gtk::ListScrollFlags::SELECT);
                return;
            }
        }
        if imp.follows.get() && count > 0 {
            self.scroll_to(count - 1, gtk::ListScrollFlags::NONE);
        }
    }

    /// The list also moves by itself when it learns the height of its rows, so
    /// only what comes from the user counts.
    fn note_scrolling(&self, place: &gtk::Adjustment) {
        let imp = self.imp();
        let touched = imp.touched.get();
        if touched.is_some_and(|touched| touched.elapsed() < TOUCH) {
            let is_at_end = place.value() + place.page_size() >= place.upper() - 10.0;
            imp.follows.set(is_at_end);
        }
    }

    fn watch_the_user(&self) {
        let imp = self.imp();
        let page = self.downgrade();
        let touch = move || {
            if let Some(page) = page.upgrade() {
                page.imp().touched.set(Some(Instant::now()));
            }
        };
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let react = touch.clone();
        wheel.connect_scroll(move |_, _, _| {
            react();
            glib::Propagation::Proceed
        });
        imp.scrolled.add_controller(wheel);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let react = touch.clone();
        keys.connect_key_pressed(move |_, _, _, _| {
            react();
            glib::Propagation::Proceed
        });
        imp.scrolled.add_controller(keys);
        let bar = gtk::EventControllerLegacy::new();
        bar.set_propagation_phase(gtk::PropagationPhase::Capture);
        bar.connect_event(move |_, event| {
            if event
                .modifier_state()
                .contains(gdk::ModifierType::BUTTON1_MASK)
            {
                touch();
            }
            glib::Propagation::Proceed
        });
        imp.scrolled.vscrollbar().add_controller(bar);
    }

    fn scroll_to(&self, row: u32, flags: gtk::ListScrollFlags) {
        let imp = self.imp();
        // It has no size yet right after the page opened.
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = list)]
            imp.list,
            move || {
                if list.model().is_some_and(|model| row < model.n_items()) {
                    list.scroll_to(row, flags, None);
                }
            }
        ));
    }

    /// Opens or closes a step.
    fn toggle(&self, row: &Row) {
        if let (view::Kind::Step { is_open, .. }, Some(step)) = (&row.kind, row.record.step) {
            self.change_filter(|filter| {
                filter.open.insert(step.step, !is_open);
            });
        }
    }

    fn selected(&self) -> Vec<Row> {
        let imp = self.imp();
        let Some(model) = imp.list.model() else {
            return Vec::new();
        };
        let chosen = model.selection();
        let rows = (0..chosen.size()).filter_map(|at| {
            #[expect(clippy::cast_possible_truncation)]
            let row = model.item(chosen.nth(at as u32));
            let row = row.and_downcast::<glib::BoxedAnyObject>()?;
            let row = row.borrow::<Row>().clone();
            Some(row)
        });
        rows.collect()
    }

    /// Copies the chosen lines as they are in the file.
    fn copy(&self) {
        let rows = self.selected();
        let text: String = rows.iter().map(|row| row.record.to_string()).collect();
        if !text.is_empty() {
            self.clipboard().set_text(&text);
        }
    }

    /// Fills the choice of the session.
    fn find_runs(&self) {
        let page = self.downgrade();
        glib::spawn_future_local(async move {
            let Some(runs) = earlier_runs().await else {
                return;
            };
            if let Some(page) = page.upgrade() {
                page.show_runs(&runs);
            }
        });
    }

    fn show_runs(&self, runs: &[Run]) {
        let imp = self.imp();
        let chosen = self.run();
        let mut labels = vec![this_session()];
        let mut paths = vec![None];
        for run in runs {
            labels.push(run_label(run));
            paths.push(Some(run.path.clone()));
        }
        let position = paths.iter().position(|path| *path == chosen);
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        // The model has no choice for a moment, and would load again.
        imp.runs.replace(paths);
        if let Some(model) = imp.start.model().and_downcast::<gtk::StringList>() {
            model.splice(0, model.n_items(), &labels);
        }
        let position = position.and_then(|position| u32::try_from(position).ok());
        imp.start.set_selected(position.unwrap_or(0));
    }

    fn add_run(&self, path: &Path) {
        let imp = self.imp();
        imp.runs.borrow_mut().push(Some(path.into()));
        if let Some(model) = imp.start.model().and_downcast::<gtk::StringList>() {
            model.append(&gettext("Last session"));
        }
    }

    fn open_folder(&self) {
        let folder = gio::File::for_path(logging::folder());
        let page = self.clone();
        steps::spawn(async move {
            let window = page.root().and_downcast::<gtk::Window>();
            let launcher = gtk::FileLauncher::new(Some(&folder));
            if let Err(error) = launcher.launch_future(window.as_ref()).await {
                let text = gettext("The folder could not be opened.");
                let detail = ErrorDetail {
                    message: format!("{error}\n{}", logging::folder().display()),
                    source: "GTK".into(),
                    code: String::new(),
                };
                let error = VcError::new(ErrorKind::Failed, text).with_detail(detail);
                errors::show(&page, &error);
            }
        });
    }

    async fn ask_to_delete(&self) {
        let dialog = adw::AlertDialog::new(
            Some(&gettext("Delete All Logs?")),
            Some(&gettext(
                "This deletes the logs of all sessions, and what was logged so far in this one. Only a description of this session stays, such as the versions and the names of virtual machines. Reports need it to hide those names.",
            )),
        );
        dialog.add_responses(&[
            ("cancel", &gettext("_Cancel")),
            ("delete", &gettext("_Delete")),
        ]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        if dialog.choose_future(Some(self)).await != "delete" {
            return;
        }
        let deleted = gio::spawn_blocking(|| logging::log().delete_all()).await;
        // It is the first line of the new log.
        let step = Step::new("logs.delete", N_("Delete all logs")).start();
        let _step = step.enter();
        if let Ok(Err(error)) = deleted {
            let text = gettext("The logs could not be deleted.");
            let detail = ErrorDetail {
                message: error.to_string(),
                source: "file".into(),
                code: String::new(),
            };
            let error = VcError::new(ErrorKind::Failed, text).with_detail(detail);
            errors::show(self, &error);
        }
        self.imp().start.set_selected(0);
        self.find_runs();
    }

    /// Asks for the password, and puts QEMU's logs in place of the locks.
    pub fn unlock(&self) {
        let page = self.clone();
        let step = Step::new("logs.unlock", N_("Unlock QEMU's logs"));
        step.run(|| {
            steps::spawn(async move {
                // This session loads again by itself.
                if unlock_all(page.upcast_ref()).await && page.run().is_some() {
                    page.load_again();
                }
            })
        });
    }
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Steps => "steps",
        Mode::Problems => "problems",
        Mode::Everything => "everything",
    }
}

#[derive(Default)]
struct Loaded {
    records: Vec<Arc<Record>>,
    next: u64,
    edition: u64,
}

/// Every record of a file. Blocks.
pub fn read(path: &Path) -> std::io::Result<Vec<Arc<Record>>> {
    let text = std::fs::read(path)?;
    let records = Record::parse_all(&String::from_utf8_lossy(&text));
    Ok(records.into_iter().map(Arc::new).collect())
}

fn read_this() -> Loaded {
    let log = logging::log();
    let edition = log.edition();
    let from_file = || {
        let next = log.flush(PATIENCE)?;
        let records = read(&log.path()?).ok()?;
        Some((records, next))
    };
    let (mut records, from) = from_file()
        .filter(|_| log.problem().is_none())
        .unwrap_or_default();
    let newer = log.since(from);
    let next = newer.last().map_or(from, |(last, _)| last + 1);
    let newer: Vec<_> = newer.into_iter().map(|(_, record)| record).collect();
    // Some may have reached the file before it was read.
    let twice = (0..=newer.len().min(records.len()))
        .rev()
        .find(|count| records[records.len() - count..] == newer[..*count])
        .unwrap_or(0);
    records.extend(newer.into_iter().skip(twice));
    Loaded {
        records,
        next,
        edition,
    }
}

/// Every record of a session, or of this one. Blocks.
pub fn read_session(path: Option<&Path>) -> std::io::Result<Vec<Arc<Record>>> {
    match path {
        Some(path) => read(path),
        None => Ok(read_this().records),
    }
}

/// The sessions before this one, newest first.
pub async fn earlier_runs() -> Option<Vec<Run>> {
    let runs = gio::spawn_blocking(|| logging::runs(&logging::folder())).await;
    let this = logging::log().path();
    let runs = runs.ok()?.ok()?.into_iter();
    Some(
        runs.filter(|run| Some(&run.path) != this.as_ref())
            .collect(),
    )
}

pub fn this_session() -> String {
    let start = logging::log().since(0);
    let from_path = logging::log().path().as_deref().and_then(logging::start_of);
    let start = from_path.or_else(|| Some(start.first()?.1.time));
    // Translators: {} is a time such as 21:02.
    start.map_or_else(
        || gettext("This session"),
        |start| gettext("This session · since {}").replace("{}", &view::local_time(start, "%H:%M")),
    )
}

pub fn run_label(run: &Run) -> String {
    let time = view::local_time(run.start, "%x %H:%M");
    let text = if run.is_running {
        // Translators: {} is a date and time. The app runs twice.
        gettext("{} · another window")
    } else if run.has_ended {
        return time;
    } else {
        // Translators: {} is a date and time. The app crashed.
        gettext("{} · did not end properly")
    };
    text.replace("{}", &time)
}

pub fn unreadable(error: &std::io::Error) -> VcError {
    let text = gettext("This log could not be read.");
    VcError::new(ErrorKind::Failed, text).with_detail(ErrorDetail {
        message: error.to_string(),
        source: "file".into(),
        code: String::new(),
    })
}
