// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The settings of a virtual network (doc 03, section 3.8), in a dialog that
//! works like the one of a VM. Everything changes a draft, and nothing happens
//! to the network until Apply.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{CompositeTemplate, glib};
use tracing::Instrument;
use virtual_commando_core::{ErrorKind, VcError};
use virtual_commando_libvirt::NetworkState;
use virtual_commando_xml::{AddressFamily, Element, NetworkAddress, NetworkDef};

use super::super::devices::Description;
use super::super::editor::{Mark, fill_list_row, list_row};
use super::super::review;
use super::network_changes::{
    self, Change, Section, Setting, changes, restore, subnet_text, waiting,
};
use super::network_form::{Form, Leases};
use super::networks::{VcNetworksPage, mode_name};
use super::{call, toast};
use crate::errors;
use crate::logging::steps::{self, N_, Step};
use crate::widgets::{VcXmlView, XmlStatus, check_schema};

/// So that each key does not start another check.
const CHECK_PAUSE: Duration = Duration::from_millis(300);

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/network-editor.ui")]
    pub struct VcNetworkEditor {
        #[template_child]
        pub toasts: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub split_view: TemplateChild<adw::NavigationSplitView>,
        #[template_child]
        pub sidebar_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub content_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub network_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub page_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub mode: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub apply_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub restart_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub revert_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub waiting: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub waiting_text: TemplateChild<gtk::Label>,
        #[template_child]
        pub review_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub restart_now_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub form_bin: TemplateChild<adw::Bin>,
        #[template_child]
        pub xml_view: TemplateChild<VcXmlView>,

        pub page: OnceCell<VcNetworksPage>,
        /// What libvirt has. Its definition is what the draft started from.
        pub state: RefCell<Option<NetworkState>>,
        pub draft: RefCell<Option<NetworkDef>>,
        pub section: Cell<Section>,
        pub form: RefCell<Option<Rc<Form>>>,
        pub leases: OnceCell<Rc<Leases>>,
        /// What is different from the stored settings.
        pub unsaved: RefCell<Vec<Change>>,
        /// What the network gets after a restart.
        pub waits: RefCell<Vec<Change>>,
        /// What the list behind "Review" shows.
        pub reviewed: RefCell<Vec<Change>>,
        pub filling_list: Cell<bool>,
        pub rebuild_planned: Cell<bool>,
        /// The text of a row cannot be used.
        pub has_errors: Cell<bool>,
        pub xml_is_broken: Cell<bool>,
        /// Counts up, so that an old answer about the schema is ignored.
        pub xml_check: Cell<u32>,
        pub is_applying: Cell<bool>,
        /// The network does not exist yet.
        pub is_new: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcNetworkEditor {
        const NAME: &'static str = "VcNetworkEditor";
        type Type = super::VcNetworkEditor;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            VcXmlView::ensure_type();
            klass.bind_template();
            klass.bind_template_instance_callbacks();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcNetworkEditor {}
    impl WidgetImpl for VcNetworkEditor {}
    impl AdwDialogImpl for VcNetworkEditor {
        /// Only called while there are changes that would get lost.
        fn close_attempt(&self) {
            self.obj().ask_before_closing();
        }
    }
}

glib::wrapper! {
    pub struct VcNetworkEditor(ObjectSubclass<imp::VcNetworkEditor>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget,
            gtk::ShortcutManager;
}

fn icon(section: Section) -> &'static str {
    match section {
        Section::Overview => "network-wired-symbolic",
        Section::Ipv4 | Section::Ipv6 => "network-workgroup-symbolic",
        Section::Dhcp => "network-server-symbolic",
    }
}

fn summary(section: Section, network: &NetworkDef) -> String {
    match section {
        Section::Overview => mode_name(network.forward_mode().as_ref()),
        Section::Ipv4 => subnet_text(network, &AddressFamily::Ipv4),
        Section::Ipv6 => subnet_text(network, &AddressFamily::Ipv6),
        Section::Dhcp => {
            let mut addresses = network.addresses();
            if addresses.any(|address| !address.dhcp_ranges().is_empty()) {
                gettext("On")
            } else {
                gettext("Off")
            }
        }
    }
}

#[gtk::template_callbacks]
impl VcNetworkEditor {
    pub fn open(page: &VcNetworksPage, network: &NetworkState) -> Self {
        Self::show(page, network, false)
    }

    /// For a network that only exists after Create.
    pub fn open_new(page: &VcNetworksPage, network: NetworkState) -> Self {
        Self::show(page, &network, true)
    }

    fn show(page: &VcNetworksPage, network: &NetworkState, is_new: bool) -> Self {
        let editor: Self = glib::Object::new();
        let imp = editor.imp();
        imp.is_new.set(is_new);
        if is_new {
            imp.apply_button.set_label(&gettext("_Create"));
        }
        let _ = imp.page.set(page.clone());
        let provider = page.connection().provider_name();
        imp.network_title.set_title(&network.name);
        imp.network_title.set_subtitle(&provider);
        imp.sidebar_page.set_title(&network.name);
        let title = gettext("{network} settings").replace("{network}", &network.name);
        editor.set_title(&format!("{title} · {provider}"));
        let _ = imp.leases.set(Leases::new(&editor));
        editor.set_up();
        editor.start_with(network.clone());
        editor.present(Some(page));
        editor
    }

    fn set_up(&self) {
        let imp = self.imp();
        for section in Section::ALL {
            imp.list.append(&list_row(icon(section)));
        }
        let on_click = |button: &gtk::Button, react: fn(&Self)| {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = editor)]
                self,
                move |_| react(&editor)
            ));
        };
        on_click(&imp.revert_button, Self::revert_clicked);
        on_click(&imp.apply_button, |editor| {
            let step = Step::new("network.apply", N_("Apply changes to a network"));
            let step = step.target(&editor.state().name);
            step.count(editor.imp().unsaved.borrow().len()).run(|| {
                editor.spawn(|editor| async move {
                    if editor.apply().await && editor.is_new() {
                        editor.force_close();
                    }
                });
            });
        });
        on_click(&imp.restart_button, Self::restart_clicked);
        on_click(&imp.restart_now_button, Self::restart_clicked);
        imp.list.connect_row_selected(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |_, row| {
                let index = row.and_then(|row| usize::try_from(row.index()).ok());
                let section = index.and_then(|index| Section::ALL.get(index));
                if let Some(section) = section.filter(|_| !editor.imp().filling_list.get())
                    && *section != editor.imp().section.get()
                {
                    editor.show_section(*section);
                }
            }
        ));
        // On a narrow window, also when it was selected before.
        imp.list.connect_row_activated(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |_, _| editor.imp().split_view.set_show_content(true)
        ));
        imp.mode.connect_active_name_notify(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |_| {
                // The XML can have changed anything that a form offers.
                editor.show_section(editor.imp().section.get());
            }
        ));
        imp.xml_view.set_note(&gettext(
            "The app keeps everything here that it has no form for.",
        ));
        imp.xml_view.connect_edited(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |text| editor.xml_edited(text)
        ));
        imp.xml_view.connect_mode(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move || editor.update_xml_diff()
        ));
    }

    #[template_callback]
    fn revert_clicked(&self) {
        let step = Step::new("network.revert", N_("Take back the changes to a network"));
        step.target(&self.state().name).run(|| {
            if self.is_new() {
                self.start_with(self.state());
                return;
            }
            self.spawn(|editor| async move {
                if let Err(error) = editor.read_again().await {
                    errors::show(&editor, &error);
                }
            });
        });
    }

    /// Applies what is not applied yet first, because it is part of what the
    /// user sees.
    #[template_callback]
    fn restart_clicked(&self) {
        let step = Step::new("network.apply-and-restart", N_("Apply and restart"));
        step.target(&self.state().name).run(|| {
            self.spawn(|editor| async move {
                if !editor.has_changes() || editor.apply().await {
                    editor.page().restart(&editor.state());
                }
            });
        });
    }

    fn spawn<F: Future<Output = ()> + 'static>(&self, work: impl FnOnce(Self) -> F) {
        steps::spawn(work(self.clone()));
    }

    pub fn is_new(&self) -> bool {
        self.imp().is_new.get()
    }

    pub fn page(&self) -> &VcNetworksPage {
        self.imp().page.get().expect("set by open()")
    }

    pub fn state(&self) -> NetworkState {
        let state = self.imp().state.borrow();
        state.clone().expect("set by open()")
    }

    /// What the draft started from.
    pub fn stored(&self) -> NetworkDef {
        self.state().definition
    }

    pub fn draft(&self) -> NetworkDef {
        let draft = self.imp().draft.borrow();
        draft.clone().expect("set by open()")
    }

    pub fn leases(&self) -> Rc<Leases> {
        Rc::clone(self.imp().leases.get().expect("set by open()"))
    }

    // Reading

    /// Forgets all changes.
    fn start_with(&self, state: NetworkState) {
        let imp = self.imp();
        imp.draft.replace(Some(state.definition.clone()));
        imp.state.replace(Some(state));
        imp.xml_is_broken.set(false);
        self.show_section(imp.section.get());
    }

    async fn read_again(&self) -> Result<(), VcError> {
        let networks = call(self.page().connection(), |it| it.networks()).await?;
        let uuid = self.state().uuid;
        let state = networks.into_iter().find(|network| network.uuid == uuid);
        let gone = || {
            let text = gettext("This virtual network does not exist any more");
            VcError::new(ErrorKind::NotFound, text)
        };
        self.start_with(state.ok_or_else(gone)?);
        Ok(())
    }

    /// Takes over what the page has read. `None` if the network is gone.
    pub fn network_changed(&self, new: Option<&NetworkState>) {
        let imp = self.imp();
        if imp.is_applying.get() || self.is_new() {
            // That reads it again itself.
            return;
        }
        let Some(new) = new else {
            self.force_close();
            return;
        };
        let old = self.state();
        if old == *new {
            return;
        }
        if old.definition == new.definition || self.has_changes() {
            // Applying says so if something else changed it too.
            let definition = old.definition;
            imp.state.replace(Some(NetworkState {
                definition,
                ..new.clone()
            }));
            self.edited();
        } else {
            self.start_with(new.clone());
        }
    }

    // Changing

    /// Changes the draft, and shows what is different now.
    pub fn change(&self, change: impl FnOnce(&mut NetworkDef)) {
        if let Some(draft) = &mut *self.imp().draft.borrow_mut() {
            change(draft);
        }
        self.edited();
    }

    /// Changes the first address of a family in the draft. `edited` has to
    /// follow.
    pub fn set_address(
        &self,
        family: &AddressFamily,
        change: impl FnOnce(&mut NetworkAddress<&mut Element>),
    ) {
        if let Some(draft) = &mut *self.imp().draft.borrow_mut() {
            let mut addresses = draft.addresses_mut();
            let address = addresses.find(|address| address.family_or_default() == *family);
            if let Some(mut address) = address {
                change(&mut address);
            }
        }
    }

    /// For a new one, because libvirt can't change it later. `edited` has to
    /// follow.
    pub fn set_name(&self, name: &str) {
        if let Some(draft) = &mut *self.imp().draft.borrow_mut() {
            draft.set_name(Some(name));
        }
    }

    /// Reads the texts of all rows.
    pub fn try_rows(&self) {
        let form = self.imp().form.borrow().clone();
        // While the rows are made, there is none.
        if let Some(form) = form {
            self.imp().has_errors.set(!form.try_all(self));
            self.edited();
        }
    }

    pub fn has_changes(&self) -> bool {
        let imp = self.imp();
        imp.xml_is_broken.get() || self.draft() != self.stored()
    }

    /// Shows what the settings are now, after they changed in any way.
    pub fn edited(&self) {
        let imp = self.imp();
        let (state, draft) = (self.state(), self.draft());
        if self.is_new() {
            imp.network_title
                .set_title(draft.name().unwrap_or_default());
        } else {
            imp.unsaved.replace(changes(&state.definition, &draft));
        }
        imp.waits.replace(waiting(&state, &draft));
        self.update_list(&draft);
        self.update_waiting();
        self.update_buttons();
        let form = imp.form.borrow().clone();
        if let Some(form) = form {
            form.update(&draft, |setting| self.mark(|other| other == setting));
        }
        self.update_xml_diff();
    }

    fn mark(&self, is_it: impl Fn(&Setting) -> bool) -> Mark {
        let has = |changes: &[Change]| changes.iter().any(|change| is_it(&change.setting));
        if has(&self.imp().waits.borrow()) {
            Mark::NeedsRestart
        } else if has(&self.imp().unsaved.borrow()) {
            Mark::Changed
        } else {
            Mark::None
        }
    }

    fn update_buttons(&self) {
        let imp = self.imp();
        let has_errors = imp.xml_is_broken.get() || imp.has_errors.get();
        let (changed, idle) = (self.has_changes(), !imp.is_applying.get());
        imp.apply_button
            .set_sensitive((changed || self.is_new()) && !has_errors && idle);
        imp.revert_button
            .set_sensitive((changed || has_errors) && idle);
        imp.restart_button.set_visible(self.state().live.is_some());
        let waits = !imp.waits.borrow().is_empty();
        imp.restart_button
            .set_sensitive((changed || waits) && !has_errors && idle);
        imp.restart_now_button.set_sensitive(!has_errors && idle);
        // Another page would lose what is wrong here.
        imp.list.set_sensitive(!has_errors && idle);
        imp.mode.set_sensitive(!has_errors && idle);
        imp.stack.set_sensitive(idle);
        self.set_can_close(!changed && !has_errors);
    }

    fn update_list(&self, draft: &NetworkDef) {
        let imp = self.imp();
        for (index, section) in (0..).zip(Section::ALL) {
            let Some(row) = imp.list.row_at_index(index) else {
                continue;
            };
            let description = Description {
                icon: icon(section),
                title: section.title(),
                summary: summary(section, draft),
            };
            let mark = self.mark(|setting| setting.section() == Some(section));
            fill_list_row(&row, &description, mark);
            if section == imp.section.get() {
                imp.filling_list.set(true);
                imp.list.select_row(Some(&row));
                imp.filling_list.set(false);
            }
        }
    }

    fn update_waiting(&self) {
        let imp = self.imp();
        let waits = imp.waits.borrow().clone();
        if let [change] = waits.as_slice() {
            let text = gettext("{change} will change after the network restarts");
            let text = text.replace("{change}", &change.label);
            imp.waiting_text.set_label(&text);
        } else if !waits.is_empty() {
            let count = u32::try_from(waits.len()).unwrap_or(u32::MAX);
            let text = ngettext(
                "{n} change will apply after the network restarts",
                "{n} changes will apply after the network restarts",
                count,
            );
            imp.waiting_text
                .set_label(&text.replace("{n}", &count.to_string()));
        }
        imp.waiting.set_reveal_child(!waits.is_empty());
        if *imp.reviewed.borrow() != waits {
            let popover = (!waits.is_empty()).then(|| self.new_review(&waits));
            imp.review_button.set_popover(popover.as_ref());
            imp.reviewed.replace(waits);
        }
    }

    fn new_review(&self, waits: &[Change]) -> gtk::Popover {
        let sections = Section::ALL.into_iter().map(Some).chain([None]);
        let parts = sections.filter_map(|section| {
            let changes = waits.iter().filter(|it| it.setting.section() == section);
            let lines: Vec<_> = changes.map(|change| self.review_line(change)).collect();
            let editor = self.downgrade();
            (!lines.is_empty()).then(|| review::Part {
                title: section.map_or_else(|| "XML".into(), Section::title),
                go: Some(Box::new(move || {
                    if let Some(editor) = editor.upgrade() {
                        editor.go_to(section);
                    }
                })),
                lines,
            })
        });
        let title =
            gettext("Applied after “{name}” restarts").replace("{name}", &self.state().name);
        let editor = self.downgrade();
        review::popover(&title, parts.collect(), move || {
            if let Some(editor) = editor.upgrade() {
                editor.undo_all();
            }
        })
    }

    fn review_line(&self, change: &Change) -> review::Line {
        let (editor, setting) = (self.downgrade(), change.setting.clone());
        review::Line {
            label: change.label.clone(),
            values: review::values(&change.old, &change.new),
            undo: Box::new(move || {
                if let Some(editor) = editor.upgrade() {
                    editor.undo(&setting);
                }
            }),
        }
    }

    /// `None` is the XML.
    fn go_to(&self, section: Option<Section>) {
        let name = if section.is_some() { "settings" } else { "xml" };
        self.imp().mode.set_active_name(Some(name));
        if let Some(section) = section {
            self.show_section(section);
        }
    }

    fn undo(&self, setting: &Setting) {
        let step = Step::new("network.undo-change", N_("Undo a waiting change"));
        step.target(&self.state().name).run(|| {
            if let Some(live) = self.state().live {
                self.change(|network| restore(&live, network, setting));
                self.show_section(self.imp().section.get());
            }
        });
    }

    fn undo_all(&self) {
        let step = Step::new("network.undo-change", N_("Undo all waiting changes"));
        step.target(&self.state().name).run(|| {
            let Some(live) = self.state().live else {
                return;
            };
            let waits = self.imp().waits.borrow().clone();
            self.change(|network| {
                for change in &waits {
                    restore(&live, network, &change.setting);
                }
            });
            self.show_section(self.imp().section.get());
        });
    }

    // The page

    fn shows_xml(&self) -> bool {
        self.imp().mode.active_name().as_deref() == Some("xml")
    }

    pub fn show_section(&self, section: Section) {
        let imp = self.imp();
        imp.section.set(section);
        // The old rows must not react any more.
        imp.form.take();
        imp.has_errors.set(false);
        if self.shows_xml() {
            imp.page_title.set_title("XML");
            imp.content_page.set_title("XML");
            if !imp.xml_is_broken.get() {
                let text = self.draft().xml();
                imp.xml_view.set_text(&text);
                self.check_xml(text);
            }
            imp.stack.set_visible_child_name("xml");
        } else {
            let title = section.title();
            imp.page_title.set_title(&title);
            imp.content_page.set_title(&title);
            // It can only be in one page at a time.
            let leases = self.leases().group.clone();
            let old = leases.ancestor(adw::PreferencesPage::static_type());
            if let Some(old) = old.and_downcast::<adw::PreferencesPage>() {
                old.remove(&leases);
            }
            let form = Rc::new(Form::new(self, section));
            imp.form_bin.set_child(Some(&form.page));
            imp.form.replace(Some(form));
            imp.stack.set_visible_child_name("settings");
        }
        self.edited();
    }

    /// Makes the page again, once the current event is over.
    pub fn rebuild(&self) {
        if self.imp().rebuild_planned.replace(true) {
            return;
        }
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move || {
                editor.imp().rebuild_planned.set(false);
                editor.show_section(editor.imp().section.get());
            }
        ));
    }

    // XML

    fn xml_edited(&self, text: &str) {
        let imp = self.imp();
        match NetworkDef::parse(text) {
            Ok(new) => {
                imp.xml_is_broken.set(false);
                self.change(|network| *network = new);
                self.check_xml(text.to_owned());
            }
            Err(error) => {
                imp.xml_is_broken.set(true);
                // A check that still runs is about older text.
                imp.xml_check.set(imp.xml_check.get() + 1);
                imp.xml_view
                    .set_status(&XmlStatus::Broken(error.to_string()));
                self.update_buttons();
            }
        }
    }

    fn check_xml(&self, text: String) {
        let imp = self.imp();
        let check = imp.xml_check.get() + 1;
        imp.xml_check.set(check);
        imp.xml_view.set_status(&XmlStatus::Checking);
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            async move {
                let imp = editor.imp();
                glib::timeout_future(CHECK_PAUSE).await;
                if imp.xml_check.get() == check {
                    let status = check_schema("network.rng", text).await;
                    if imp.xml_check.get() == check {
                        imp.xml_view.set_status(&status);
                    }
                }
            }
        ));
    }

    fn update_xml_diff(&self) {
        let view = &self.imp().xml_view;
        if view.shows_diff() {
            let state = self.state();
            let old = state.live.as_ref().unwrap_or(&state.definition);
            view.set_diff(&old.xml(), &view.text());
        }
    }

    // Applying

    /// Returns whether it worked. If not, the user sees the error here, so the
    /// dialog should stay.
    async fn apply(&self) -> bool {
        if self.is_new() {
            return self.create().await;
        }
        let imp = self.imp();
        let (state, draft) = (self.state(), self.draft());
        for change in &*imp.unsaved.borrow() {
            let part = steps::part("change");
            let network_changes::Change {
                label, old, new, ..
            } = change;
            tracing::info!(parent: &part, setting = label, old, new, "change");
        }
        imp.is_applying.set(true);
        self.update_buttons();
        let connection = self.page().connection();
        let work = call(connection, |it| {
            it.change_network(&state.uuid, state.definition, draft)
        });
        let result = work.await;
        let result = match result {
            Ok(()) => self.read_again().await,
            Err(error) => Err(error),
        };
        imp.is_applying.set(false);
        self.update_buttons();
        self.page().read();
        if let Err(error) = &result {
            let heading = gettext("Could Not Change “{name}”").replace("{name}", &state.name);
            errors::show_with_heading(self, &heading, error);
        } else {
            let text = gettext("Settings applied");
            let toast = adw::Toast::builder().title(text).use_markup(false).build();
            imp.toasts.add_toast(toast);
        }
        result.is_ok()
    }

    async fn create(&self) -> bool {
        let (imp, draft) = (self.imp(), self.draft());
        let name = draft.name().unwrap_or_default().to_owned();
        tracing::info!(name, "new network");
        imp.is_applying.set(true);
        self.update_buttons();
        let work = call(self.page().connection(), |it| {
            it.create_network(draft, false, false)
        });
        let result = work.await;
        imp.is_applying.set(false);
        self.update_buttons();
        match &result {
            Ok(uuid) => {
                self.page().show_next(uuid.clone());
                let text = gettext("The network “{name}” was added");
                toast(self.page(), &text.replace("{name}", &name));
            }
            Err(error) => {
                errors::show_with_heading(self, &gettext("Could Not Add the Network"), error);
            }
        }
        result.is_ok()
    }

    fn ask_before_closing(&self) {
        let is_new = self.is_new();
        let (heading, body, apply) = if is_new {
            (
                gettext("Create the Network?"),
                gettext("Without that, your settings will be lost."),
                gettext("_Create"),
            )
        } else {
            (
                gettext("Apply Changes?"),
                gettext("Changes that are not applied will be lost."),
                gettext("_Apply"),
            )
        };
        let can_apply = self.imp().apply_button.is_sensitive();
        self.spawn(|editor| async move {
            let dialog = adw::AlertDialog::builder()
                .heading(heading)
                .body(body)
                .close_response("cancel")
                .default_response("apply")
                .build();
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("discard", &gettext("_Discard"));
            dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
            dialog.add_response("apply", &apply);
            dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
            dialog.set_response_enabled("apply", can_apply);
            let answer = dialog.choose_future(Some(&editor)).await;
            let step = Step::new("network.apply", N_("Question: apply the changes?"));
            let step = step.target(&editor.state().name).answer(&answer).start();
            match answer.as_str() {
                "discard" => {
                    editor.force_close();
                }
                "apply" if editor.apply().instrument(step).await => {
                    editor.force_close();
                }
                _ => {}
            }
        });
    }
}
