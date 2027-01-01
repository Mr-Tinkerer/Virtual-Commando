// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The hardware editor (doc 03, section 3.7). It changes a copy of the VM's
//! definition, which the forms and the XML view share. Nothing happens to the
//! VM until Apply.

mod add;
mod changes;
mod character;
mod controller;
mod cpu_memory;
mod form;
mod help;
mod images;
mod input;
mod machine;
mod monitor;
mod network;
mod other;
mod outside;
mod sound;
mod storage;
#[cfg(test)]
mod tests;
mod video;
mod xml;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{CompositeTemplate, glib};
use tracing::{Instrument, Span};
use virtual_commando_core::{
    Autostart, ErrorKind, GuestAddresses, PowerAction, VcError, VmId, VmState,
};
use virtual_commando_libvirt::{
    ApplyReport, DiskSize, DomainEdit, DomainState, HostOptions, LibvirtConnection, Outcome,
    PoolOption, can_hot_plug,
};
use virtual_commando_xml::{
    Change, Controller, DeviceRef, DiskFormat, DiskSource, DomainDef, Item, VolumeDef, Watchdog,
    WatchdogModel, go_back, match_devices, random_uuid, undo, undo_all,
};

use self::changes::{Group, Undo};
use self::form::Form;
pub use self::form::{dot, grey_out, set_dot};
pub use self::help::firmware_about;
pub use self::images::{
    Choice, Image, Place as ImagePlace, browse_files, choose_at, find_format, users,
};
pub use self::machine::firmware_choices;
pub use self::network::{Preset, network_label};
pub use self::other::usb_label;
use self::outside::Outside;
pub use self::outside::has_outside_changes;
pub use self::storage::free_name as free_file_name;
use super::devices::{self, Description};
use crate::detached::Place;
use crate::guest_wait::{self, GuestWait, PATIENCE};
use crate::library::{VcConnection, VcVm, watch};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;
use crate::widgets::VcXmlView;
use crate::{errors, restart, settings, vm_actions};

/// One line in the list on the left.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Overview,
    Boot,
    Cpu,
    Memory,
    /// A place in the changed definition.
    Device(DeviceRef),
}

impl Page {
    /// Reads the `page` of a `HardwareRow`.
    pub fn from_key(key: &str) -> Self {
        match key {
            "cpu" => Self::Cpu,
            "memory" => Self::Memory,
            _ => key
                .split_once(' ')
                .and_then(|(tag, index)| Some(DeviceRef::new(tag, index.parse().ok()?)))
                .map_or(Self::Overview, Self::Device),
        }
    }

    pub fn device_key(device: &DeviceRef) -> String {
        format!("{} {}", device.tag, device.index)
    }
}

/// What a dot next to something means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    None,
    /// It is not applied yet.
    Changed,
    /// The running VM only gets it after it shuts down.
    Waits,
    /// The running network only gets it after a restart.
    NeedsRestart,
    /// Another program changed the saved settings, and that applies already.
    Outside,
    /// Another program changed it only in the running VM.
    OutsideLive,
    /// Another program changed the saved settings, and the running VM only gets
    /// it after it shuts down.
    OutsideWaits,
}

impl Mark {
    pub fn is_outside(self) -> bool {
        matches!(self, Self::Outside | Self::OutsideLive | Self::OutsideWaits)
    }

    /// `is_new` is the mark for a change by another program that the user has
    /// not seen yet.
    fn of(has_unsaved: bool, is_new: Option<Self>, waits: bool) -> Self {
        match is_new {
            Some(mark) if !has_unsaved => mark,
            _ if waits => Self::Waits,
            _ if has_unsaved => Self::Changed,
            _ => Self::None,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/hardware-editor.ui")]
    pub struct VcHardwareEditor {
        #[template_child]
        pub toasts: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub split_view: TemplateChild<adw::NavigationSplitView>,
        #[template_child]
        pub sidebar_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub content_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub vm_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub page_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub add_button: TemplateChild<gtk::Button>,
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
        pub shut_down_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub form: TemplateChild<adw::Bin>,
        #[template_child]
        pub xml_view: TemplateChild<VcXmlView>,

        pub vm: std::cell::OnceCell<VcVm>,
        /// Only for a VM that does not exist yet.
        pub new_vm: std::cell::OnceCell<NewVm>,
        /// What it was opened over.
        pub opened_from: glib::WeakRef<gtk::Widget>,
        pub state: RefCell<Option<DomainState>>,
        /// `None` while it is read.
        pub edit: RefCell<Option<DomainEdit>>,
        pub options: RefCell<HostOptions>,
        pub disk_sizes: RefCell<Vec<DiskSize>>,
        /// What is in the storage pools, as far as it was needed.
        pub volumes: RefCell<HashMap<String, Vec<VolumeDef>>>,

        pub page: RefCell<Option<Page>>,
        pub items: RefCell<Vec<(Page, Description)>>,
        pub current_form: RefCell<Option<Rc<Form>>>,
        /// What is different from the saved settings.
        pub unsaved: RefCell<Vec<Change>>,
        /// What the VM gets after it shuts down.
        pub waits: RefCell<Vec<Change>>,
        /// What another program changed only in the running VM.
        pub outside: Outside,
        pub groups: RefCell<Vec<Group>>,
        /// For going back to them before they are applied.
        pub old_choices: RefCell<Vec<OldChoice>>,
        pub filling_list: Cell<bool>,
        pub rebuild_planned: Cell<bool>,
        /// The text in the XML view cannot be used.
        pub xml_is_broken: Cell<bool>,
        /// Counts up, so that an old answer about the schema is ignored.
        pub xml_check: Cell<u32>,
        pub is_applying: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcHardwareEditor {
        const NAME: &'static str = "VcHardwareEditor";
        type Type = super::VcHardwareEditor;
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

    impl ObjectImpl for VcHardwareEditor {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_up();
        }
    }
    impl WidgetImpl for VcHardwareEditor {}
    impl AdwDialogImpl for VcHardwareEditor {
        /// Only called while there are changes that would get lost.
        fn close_attempt(&self) {
            self.obj().ask_before_closing();
        }
    }
}

/// What the settings were before another choice was made in a row.
pub struct OldChoice {
    /// The title of the row, and its page in `after`.
    row: (String, Page),
    value: Box<dyn Any>,
    definition: DomainDef,
    /// The settings right after the last other choice.
    after: DomainDef,
}

glib::wrapper! {
    pub struct VcHardwareEditor(ObjectSubclass<imp::VcHardwareEditor>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget,
            gtk::ShortcutManager;
}

/// What the editor shows before the VM exists.
pub struct NewVm {
    options: HostOptions,
    original: DomainEdit,
    create: Create,
}

type Create = Box<dyn Fn(DomainEdit) -> Pin<Box<dyn Future<Output = Result<(), VcError>>>>>;

/// Opens the editor for a VM that does not exist yet. Create passes the
/// settings to `create`, and the editor closes if that works.
pub fn customize(
    parent: &impl IsA<gtk::Widget>,
    connection: &VcConnection,
    edit: DomainEdit,
    options: HostOptions,
    create: impl Fn(DomainEdit) -> Pin<Box<dyn Future<Output = Result<(), VcError>>>> + 'static,
) -> VcHardwareEditor {
    let definition = &edit.definition;
    let state = DomainState {
        id: VmId::new(random_uuid()),
        name: definition.name().unwrap_or_default().into(),
        state: VmState::Off,
        reason: String::new(),
        persistent: true,
        autostart: Autostart::Never,
        has_managed_save: false,
        live: None,
        inactive: Some(definition.clone()),
        running: None,
        pending: Vec::new(),
        outside: Vec::new(),
        known: None,
    };
    let vm = VcVm::unlisted(connection, Arc::new(state).summary());
    let editor: VcHardwareEditor = glib::Object::new();
    let imp = editor.imp();
    let _ = imp.vm.set(vm);
    let _ = imp.new_vm.set(NewVm {
        options: options.clone(),
        original: edit,
        create: Box::new(create),
    });
    imp.opened_from.set(Some(parent.upcast_ref()));
    imp.options.replace(options);
    imp.apply_button.set_label(&gettext("_Create"));
    imp.revert_button
        .set_tooltip_text(Some(&gettext("Go back to the settings from the wizard")));
    editor.update_titles();
    editor.read_state();
    editor.start_over();
    editor.present(Some(parent));
    editor
}

/// Opens the editor over `parent`. `page` is the `page` of a `HardwareRow`.
pub fn open(parent: &gtk::Widget, vm: &VcVm, page: Option<&str>) -> VcHardwareEditor {
    let editor: VcHardwareEditor = glib::Object::new();
    let _ = editor.imp().vm.set(vm.clone());
    editor.imp().opened_from.set(Some(parent));
    editor.update_titles();
    editor.read_state();
    editor.refresh_when_used(parent);
    let page = page.map_or(Page::Overview, Page::from_key);
    editor.imp().page.replace(Some(editor.saved_page(page)));
    watch(vm, "changed", &editor, VcHardwareEditor::vm_changed);
    vm.connect_closure(
        "removed",
        false,
        glib::closure_local!(
            #[watch]
            editor,
            move |_: VcVm| editor.force_close()
        ),
    );
    steps::spawn(glib::clone!(
        #[weak]
        editor,
        async move { editor.load().await }
    ));
    editor.present(Some(parent));
    editor
}

/// Why a device cannot be removed. Mostly because libvirt would add it again.
fn why_it_stays(edit: &DomainEdit, device: &DeviceRef) -> Option<String> {
    let domain = &edit.definition;
    let is_last = || {
        let same = domain.devices().filter(|other| other.name() == device.tag);
        same.count() == 1
    };
    let reason = match device.tag.as_str() {
        "controller" => return controller::why_it_stays(edit, device),
        "video" if is_last() && !domain.graphics_types().is_empty() => gettext(
            "A virtual machine with a display always has a graphics card. To turn it off, choose the model “None”.",
        ),
        "audio" if is_last() => gettext(
            "libvirt always keeps one sound output. To turn the sound off, choose “No sound”.",
        ),
        "memballoon" => gettext(
            "libvirt always adds a memory balloon. To turn it off, choose the model “None”.",
        ),
        "watchdog"
            if domain.is_q35()
                && Watchdog(domain.device(device)?).model() == Some(WatchdogModel::Itco) =>
        {
            gettext("This watchdog is part of the chipset. To turn it off, choose “Do nothing”.")
        }
        "input" if input::is_built_in(edit, device) => {
            gettext("Every PC has a PS/2 mouse and keyboard. You can add others.")
        }
        "console" if character::is_serial_console(edit, device) => {
            gettext("It goes away with the serial port.")
        }
        _ => return None,
    };
    Some(reason)
}

#[gtk::template_callbacks]
impl VcHardwareEditor {
    #[template_callback]
    fn revert_clicked(&self) {
        let step = Step::new("vm.revert-changes", N_("Take back the changes"));
        step.vm(self.vm()).run(|| self.revert());
    }

    #[template_callback]
    fn restart_clicked(&self) {
        let step = Step::new("vm.apply-and-reboot", N_("Apply and reboot"));
        step.vm(self.vm()).run(|| {
            self.spawn(|editor| async move { editor.apply_and_restart().await });
        });
    }

    fn set_up(&self) {
        let imp = self.imp();
        let on_click = |button: &gtk::Button, react: fn(&Self)| {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = editor)]
                self,
                move |_| react(&editor)
            ));
        };
        on_click(&imp.add_button, add::open);
        on_click(&imp.revert_button, Self::revert_clicked);
        on_click(&imp.apply_button, |editor| {
            let step = if editor.is_new_vm() {
                Step::new("vm.create", N_("Create a customized virtual machine"))
            } else {
                Step::new("vm.apply", N_("Apply changes")).vm(editor.vm())
            };
            step.count(editor.imp().unsaved.borrow().len()).run(|| {
                editor.spawn(|editor| async move {
                    editor.apply().await;
                });
            });
        });
        on_click(&imp.restart_button, Self::restart_clicked);
        on_click(&imp.shut_down_button, |editor| {
            let step = Step::new("vm.apply-and-shut-down", N_("Apply and shut down"));
            step.vm(editor.vm()).run(|| {
                editor.spawn(|editor| async move { editor.shut_down().await });
            });
        });
        imp.list.connect_row_selected(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |_, row| {
                let Some(row) = row else { return };
                if editor.imp().filling_list.get() {
                    return;
                }
                let items = editor.imp().items.borrow();
                let page = items
                    .get(row.index() as usize)
                    .map(|(page, _)| page.clone());
                drop(items);
                // The list also selects the row again when it gets the focus.
                if let Some(page) = page.filter(|page| *page != editor.page()) {
                    editor.show_page(page);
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
                if editor.imp().edit.borrow().is_some() {
                    editor.show_page(editor.page());
                }
            }
        ));
        imp.xml_view.connect_edited(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |text| editor.xml_edited(text)
        ));
        imp.xml_view.show_scope(&settings::app(), "xml-scope");
        imp.xml_view.connect_scope(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move || editor.show_mode()
        ));
        imp.xml_view.connect_mode(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move || editor.update_xml_diff()
        ));
        self.update_buttons();
    }

    fn spawn<F: Future<Output = ()> + 'static>(&self, work: impl FnOnce(Self) -> F) {
        steps::spawn(work(self.clone()));
    }

    pub fn vm(&self) -> &VcVm {
        self.imp().vm.get().expect("set by open()")
    }

    fn main_view(&self) -> Option<VcMainView> {
        let widget = self.imp().opened_from.upgrade()?;
        widget.ancestor(VcMainView::static_type()).and_downcast()
    }

    /// Fails when the connection was never open.
    fn libvirt<T>(&self, call: impl FnOnce(&LibvirtConnection) -> T) -> Result<T, VcError> {
        self.vm()
            .connection()
            .and_then(|connection| connection.provider())
            .and_then(|provider| provider.as_any().downcast_ref().map(call))
            .ok_or_else(VcError::connection_lost)
    }

    pub fn options(&self) -> std::cell::Ref<'_, HostOptions> {
        self.imp().options.borrow()
    }

    fn toast(&self, text: &str) -> adw::Toast {
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        self.imp().toasts.add_toast(toast.clone());
        toast
    }

    /// Whether the VM does not exist yet.
    pub fn is_new_vm(&self) -> bool {
        self.imp().new_vm.get().is_some()
    }

    /// Shows a new VM as the wizard made it.
    fn start_over(&self) {
        let imp = self.imp();
        let Some(new) = imp.new_vm.get() else { return };
        imp.options.replace(new.options.clone());
        imp.edit.replace(Some(new.original.clone()));
        imp.old_choices.take();
        imp.xml_is_broken.set(false);
        self.edited();
        self.show_page(self.page());
    }

    // Reading

    fn update_titles(&self) {
        let name = self.vm().display_name();
        let provider = self
            .vm()
            .connection()
            .map(|connection| connection.provider_name())
            .unwrap_or_default();
        self.imp().vm_title.set_title(&name);
        self.imp().vm_title.set_subtitle(&provider);
        self.imp().sidebar_page.set_title(&name);
        let title = gettext("{vm} settings").replace("{vm}", &name);
        self.set_title(&format!("{title} · {provider}"));
    }

    fn read_state(&self) {
        let state = self.vm().with(|vm| vm.data.get::<DomainState>().cloned());
        self.imp().state.replace(state);
    }

    /// The running VM can have its devices in another order.
    fn saved_page(&self, page: Page) -> Page {
        let state = self.imp().state.borrow();
        let Some(state) = &*state else { return page };
        match (page, &state.live, &state.inactive) {
            (Page::Device(device), Some(live), Some(saved)) => {
                follow(&device, live, saved).map_or(Page::Overview, Page::Device)
            }
            (page, ..) => page,
        }
    }

    async fn load(&self) {
        let id = self.vm().id();
        let calls = self.libvirt(|libvirt| (libvirt.host_options(&id), libvirt.disk_sizes(&id)));
        if let Ok((options, sizes)) = calls {
            // Without them, there is less to choose from.
            // The call logs it if it fails.
            if let Ok(options) = options.await {
                self.imp().options.replace(options);
            }
            if let Ok(sizes) = sizes.await {
                self.imp().disk_sizes.replace(sizes);
            }
        }
        if let Err(error) = self.read_edit().await {
            if let Some(parent) = self.parent() {
                errors::show(&parent, &error);
            }
            self.force_close();
        }
    }

    /// Starts over with what libvirt has now.
    async fn read_edit(&self) -> Result<(), VcError> {
        let imp = self.imp();
        if self.is_new_vm() {
            self.start_over();
            return Ok(());
        }
        let id = self.vm().id();
        let mut edit = self.libvirt(|libvirt| libvirt.edit(&id))?.await?;
        if let Some(state) = &*imp.state.borrow() {
            edit.show_outside(state);
        }
        let old = imp.edit.replace(Some(edit));
        imp.old_choices.take();
        let page = imp.page.borrow().clone().unwrap_or(Page::Overview);
        let page = match (page, old) {
            (Page::Device(device), Some(old)) => {
                let new = self.read(|edit| {
                    let (old, new) = (&old.definition, &edit.definition);
                    let count = |domain: &DomainDef| {
                        let devices = domain.devices();
                        devices.filter(|other| other.name() == device.tag).count()
                    };
                    // Without what identifies it, such as the MAC address, it
                    // looks like another device.
                    let same_place = || (count(old) == count(new)).then(|| device.clone());
                    follow(&device, old, new).or_else(same_place)
                });
                new.flatten().map(Page::Device)
            }
            // `saved_page` found it in the saved settings.
            (Page::Device(device), None) => self
                .read(|edit| follow(&device, edit.saved(), &edit.definition))
                .flatten()
                .map(Page::Device),
            (page, _) => Some(page),
        };
        imp.xml_is_broken.set(false);
        self.edited();
        self.show_page(page.unwrap_or(Page::Overview));
        Ok(())
    }

    fn vm_changed(&self) {
        let imp = self.imp();
        self.update_titles();
        let old = imp.state.borrow().clone();
        let was_running = self.is_running();
        self.read_state();
        if self.is_running() != was_running {
            // It can have other images now.
            self.spawn(|editor| async move {
                editor.read_disk_sizes().await;
                let form = editor.imp().current_form.borrow().clone();
                if let Some(form) = form {
                    form.sync(&editor);
                }
            });
        }
        if imp.edit.borrow().is_none() {
            return;
        }
        if old == *imp.state.borrow() {
            // Only its name or what the app does with it.
            self.update_buttons();
            if let Some(form) = imp.current_form.borrow().clone() {
                form.sync(self);
            }
            return;
        }
        let saved = |state: Option<&DomainState>| state.and_then(|state| state.inactive.clone());
        let outside = |state: Option<&DomainState>| state.map(|state| state.outside.clone());
        let is_same = {
            let new = imp.state.borrow();
            let (old, new) = (old.as_ref(), new.as_ref());
            saved(old) == saved(new) && outside(old) == outside(new)
        };
        if is_same || self.has_changes() || imp.is_applying.get() {
            // Applying combines both, or says what does not fit together.
            if !self.follow_rename() {
                self.edited();
            }
            return;
        }
        self.spawn(|editor| async move {
            // The call logs it if it fails.
            let _ = editor.read_edit().await;
        });
    }

    /// Shows the new names of the VM and its files next to the changes that are
    /// not applied yet. Says whether there are any.
    fn follow_rename(&self) -> bool {
        let imp = self.imp();
        // That text still has the old names. They follow once it can be read.
        if imp.xml_is_broken.get() {
            return false;
        }
        let state = imp.state.borrow().clone();
        let saved = state.and_then(|state| state.inactive);
        let is_new = match (saved, &mut *imp.edit.borrow_mut()) {
            (Some(saved), Some(edit)) => edit.follow_rename(&saved),
            _ => false,
        };
        if is_new {
            tracing::debug!("The open settings took over the new names of the VM");
            // They still have the old names.
            imp.old_choices.take();
            self.edited();
            // The XML view does not follow by itself.
            self.show_mode();
        }
        is_new
    }

    /// What is in a storage pool.
    pub async fn volumes(&self, pool: &str) -> Result<Vec<VolumeDef>, VcError> {
        let volumes = self.libvirt(|libvirt| libvirt.volumes(pool))?.await?;
        let mut known = self.imp().volumes.borrow_mut();
        known.insert(pool.into(), volumes.clone());
        Ok(volumes)
    }

    /// The IP addresses of a network card, or `None` if nobody knows them.
    pub async fn card_addresses(&self, mac: &str) -> Option<GuestAddresses> {
        let id = self.vm().id();
        let call = self.libvirt(|libvirt| libvirt.card_addresses(&id, mac));
        call.ok()?.await.ok()?
    }

    /// The storage pools that are running now.
    pub async fn read_pools(&self) -> Result<Vec<PoolOption>, VcError> {
        let pools = self.libvirt(LibvirtConnection::pools)?.await?;
        self.imp().options.borrow_mut().pools.clone_from(&pools);
        Ok(pools)
    }

    /// What `volumes` found the last time, or nothing.
    pub fn known_volumes(&self, pool: &str) -> Vec<VolumeDef> {
        let volumes = self.imp().volumes.borrow();
        volumes.get(pool).cloned().unwrap_or_default()
    }

    /// Whether the image of a disk is on an SSD of this computer.
    pub async fn is_on_ssd(&self, source: &DiskSource) -> bool {
        match self.libvirt(|libvirt| libvirt.is_on_ssd(source)) {
            Ok(answer) => answer.await.unwrap_or(false),
            Err(_) => false,
        }
    }

    /// What the content of an image looks like, if this app can read it.
    pub async fn image_format(&self, source: &DiskSource) -> Option<DiskFormat> {
        let call = self.libvirt(|libvirt| libvirt.image_format(source));
        call.ok()?.await.ok()?
    }

    /// `target` is the name of a disk in the saved settings. `None` while the
    /// VM runs with another image there.
    pub fn disk_size(&self, target: &str, source: &DiskSource) -> Option<DiskSize> {
        let sizes = self.imp().disk_sizes.borrow();
        let mut sizes = sizes.iter();
        let is_it =
            |size: &&DiskSize| size.target == target && size.source.as_ref() == Some(source);
        sizes.find(is_it).cloned()
    }

    // Changing

    pub fn read<T>(&self, read: impl FnOnce(&DomainEdit) -> T) -> Option<T> {
        self.imp().edit.borrow().as_ref().map(read)
    }

    pub fn change(&self, change: impl FnOnce(&mut DomainEdit)) {
        if let Some(edit) = &mut *self.imp().edit.borrow_mut() {
            change(edit);
            // The next disk can get the name of this one.
            edit.forget_old_disk_sizes();
        }
        self.edited();
    }

    /// Makes a choice in the row called `title` of the current page. Going back
    /// to the one from before brings back all that the others lost.
    pub fn pick<T: Clone + PartialEq + 'static>(
        &self,
        title: &str,
        get: &dyn Fn(&DomainEdit) -> T,
        set: &dyn Fn(&mut DomainEdit, &T),
        value: &T,
    ) {
        let page = self.page();
        let Some(before) = self.read(Clone::clone) else {
            return;
        };
        let now = get(&before);
        if now == *value {
            return;
        }
        let row = (title.to_owned(), page.clone());
        let (first, old) = self
            .take_old_choice(&row, &before, get, set)
            .filter(|(first, _)| *first != now)
            .unwrap_or_else(|| (now, before.definition.clone()));
        self.change(|edit| {
            set(edit, value);
            if first == *value {
                edit.replace_definition(old);
                return;
            }
            let choice = OldChoice {
                row,
                value: Box::new(first),
                definition: old,
                after: edit.definition.clone(),
            };
            self.imp().old_choices.borrow_mut().push(choice);
        });
        // Other devices can come and go with it.
        let Page::Device(place) = page else { return };
        let new = self.read(|edit| follow(&place, &before.definition, &edit.definition));
        if let Some(new) = new.flatten().filter(|new| *new != place) {
            // Not now, because the row is still in use.
            glib::idle_add_local_once(glib::clone!(
                #[weak(rename_to = editor)]
                self,
                move || editor.show_page(Page::Device(new))
            ));
        }
    }

    /// The first choice in a row, and the settings with it. They have all other
    /// changes since then.
    fn take_old_choice<T: PartialEq + 'static>(
        &self,
        row: &(String, Page),
        now: &DomainEdit,
        get: &dyn Fn(&DomainEdit) -> T,
        set: &dyn Fn(&mut DomainEdit, &T),
    ) -> Option<(T, DomainDef)> {
        let is_it = |choice: &OldChoice| {
            let (title, page) = &choice.row;
            let page = match page {
                Page::Device(place) => {
                    follow(place, &choice.after, &now.definition).map(Page::Device)
                }
                page => Some(page.clone()),
            };
            *title == row.0 && page.as_ref() == Some(&row.1)
        };
        let mut choices = self.imp().old_choices.borrow_mut();
        let position = choices.iter().position(is_it)?;
        let choice = choices.remove(position);
        drop(choices);
        let first = *choice.value.downcast::<T>().ok()?;
        let mut edit = now.clone();
        set(&mut edit, &first);
        let (old, after) = (&choice.definition, &choice.after);
        edit.definition = go_back(old, after, &now.definition, &edit.definition);
        // Not if something else changed too much meanwhile.
        (get(&edit) == first).then_some((first, edit.definition))
    }

    fn has_changes(&self) -> bool {
        self.imp().xml_is_broken.get() || self.read(DomainEdit::is_changed).unwrap_or(false)
    }

    pub fn is_running(&self) -> bool {
        let state = self.imp().state.borrow();
        state.as_ref().is_some_and(|state| state.live.is_some())
    }

    /// A temporary VM is gone when it shuts down, so nothing can wait for that.
    fn is_temporary(&self) -> bool {
        let state = self.imp().state.borrow();
        state.as_ref().is_some_and(|state| !state.persistent)
    }

    /// Whether the running VM got vCPUs since it started, or gets some with
    /// Apply.
    pub fn adds_vcpus(&self) -> bool {
        let state = self.imp().state.borrow();
        let Some(live) = state.as_ref().and_then(|state| state.live.as_ref()) else {
            return false;
        };
        let gets_more = self.read(|edit| {
            let wanted = &edit.definition;
            // With another maximum, they wait until it shuts down.
            wanted.max_vcpus() == live.max_vcpus() && wanted.vcpus() > live.vcpus()
        });
        live.has_added_vcpus() || gets_more == Some(true)
    }

    /// Shows what the settings are now, after they changed in any way.
    fn edited(&self) {
        let imp = self.imp();
        let Some(unsaved) = self.read(DomainEdit::changes) else {
            return;
        };
        imp.unsaved.replace(unsaved);
        if let (Some(edit), Some(state)) = (&mut *imp.edit.borrow_mut(), &*imp.state.borrow()) {
            edit.follow_known(state);
        }
        let waits = {
            let state = imp.state.borrow();
            let edit = imp.edit.borrow();
            match (&*state, &*edit) {
                (Some(state), Some(edit)) => edit.waiting(state),
                _ => Vec::new(),
            }
        };
        imp.waits.replace(waits);
        self.look_at_page();
        self.update_list();
        self.update_waiting();
        self.update_buttons();
        let form = imp.current_form.borrow().clone();
        if let Some(form) = form {
            form.sync(self);
        }
        self.update_xml_diff();
    }

    pub fn update_buttons(&self) {
        let imp = self.imp();
        let has_errors = imp.xml_is_broken.get()
            || imp
                .current_form
                .borrow()
                .as_ref()
                .is_some_and(|form| form.has_errors());
        self.update_xml_scope();
        let changed = self.has_changes();
        let idle = !imp.is_applying.get();
        imp.apply_button
            .set_sensitive((changed || self.is_new_vm()) && !has_errors && idle);
        imp.revert_button
            .set_sensitive((changed || has_errors) && idle);
        // Only the main window can show how it goes.
        let can_restart = self.is_running() && !self.is_temporary() && self.main_view().is_some();
        imp.restart_button.set_visible(can_restart);
        let waits = !imp.waits.borrow().is_empty();
        imp.restart_button.set_sensitive(
            (changed || waits) && !has_errors && idle && vm_actions::is_ready(self.vm()),
        );
        imp.shut_down_button.set_sensitive(!has_errors && idle);
        // Another page would lose what is wrong here.
        imp.list.set_sensitive(!has_errors && idle);
        imp.add_button.set_sensitive(!has_errors && idle);
        imp.mode.set_sensitive(!has_errors && idle);
        imp.stack.set_sensitive(idle);
        self.set_can_close(!changed && !has_errors);
    }

    fn revert(&self) {
        self.imp().current_form.take();
        self.spawn(|editor| async move {
            if let Err(error) = editor.read_edit().await {
                errors::show(&editor, &error);
            }
        });
    }

    // The list

    fn update_list(&self) {
        let imp = self.imp();
        let items = self.read(|edit| list_items(&edit.definition));
        let items = items.unwrap_or_default();
        let pages = |items: &[(Page, Description)]| -> Vec<_> {
            items
                .iter()
                .map(|(page, description)| (page.clone(), description.icon))
                .collect()
        };
        let is_same = pages(&imp.items.borrow()) == pages(&items);
        imp.items.replace(items);
        let items = imp.items.borrow();
        if !is_same {
            imp.filling_list.set(true);
            imp.list.remove_all();
            for (_, description) in &*items {
                imp.list.append(&list_row(description.icon));
            }
            imp.filling_list.set(false);
        }
        for (index, (page, description)) in items.iter().enumerate() {
            if let Some(row) = imp.list.row_at_index(index as i32) {
                fill_list_row(&row, description, self.page_mark(page));
            }
        }
        drop(items);
        self.select_row();
    }

    fn select_row(&self) {
        let imp = self.imp();
        let page = imp.page.borrow().clone();
        let items = imp.items.borrow();
        let index = items
            .iter()
            .position(|(other, _)| Some(other) == page.as_ref());
        drop(items);
        let row = index.and_then(|index| imp.list.row_at_index(index as i32));
        imp.filling_list.set(true);
        imp.list.select_row(row.as_ref());
        imp.filling_list.set(false);
    }

    fn page_mark(&self, page: &Page) -> Mark {
        let definition = self.read(|edit| edit.definition.clone());
        let Some(definition) = definition else {
            return Mark::None;
        };
        let has = |changes: &[Change]| {
            changes
                .iter()
                .any(|change| changes::is_on_page(change, page, &definition))
        };
        let imp = self.imp();
        let waits = has(&imp.waits.borrow());
        let has_unsaved = has(&imp.unsaved.borrow()) || self.is_growing(page);
        let elsewhere = imp.outside.elsewhere.borrow();
        let has = |changes: &[Change]| {
            let mut changes = changes.iter();
            changes.any(|change| outside::is_here(change, page, &definition))
        };
        Mark::of(has_unsaved, elsewhere.mark(has, waits), waits)
    }

    fn is_growing(&self, page: &Page) -> bool {
        let Page::Device(device) = page else {
            return false;
        };
        self.read(|edit| {
            let target = edit.definition.device(device)?.get("target@dev")?;
            edit.new_disk_size(target)
        })
        .flatten()
        .is_some()
    }

    // The page

    pub fn page(&self) -> Page {
        self.imp().page.borrow().clone().unwrap_or(Page::Overview)
    }

    fn page_title(&self, page: &Page) -> String {
        let items = self.imp().items.borrow();
        let item = items.iter().find(|(other, _)| other == page);
        item.map(|(_, description)| description.title.clone())
            .unwrap_or_default()
    }

    pub fn show_page(&self, page: Page) {
        let imp = self.imp();
        // It can be gone, for example after undoing that it was added.
        let exists = match &page {
            Page::Device(device) => self
                .read(|edit| edit.definition.device(device).is_some())
                .unwrap_or(false),
            _ => true,
        };
        let page = if exists { page } else { Page::Overview };
        let old_page = imp.page.replace(Some(page.clone()));
        self.look_at_page();
        self.update_list();
        let title = self.page_title(&page);
        imp.page_title.set_title(&title);
        imp.content_page.set_title(&title);
        let form = Form::new(self);
        if let Some(text) = self.outside_device(&page) {
            form.group("", &text);
        }
        match &page {
            Page::Overview => machine::overview(&form, self),
            Page::Boot => machine::boot(&form, self),
            Page::Cpu => cpu_memory::cpu(&form, self),
            Page::Memory => cpu_memory::memory(&form, self),
            Page::Device(device) => match device.tag.as_str() {
                "disk" => storage::disk(&form, self, device),
                "interface" => network::interface(&form, self, device),
                "sound" => sound::card(&form, self, device),
                "audio" => sound::output(&form, self, device),
                "video" => video::card(&form, self, device),
                "watchdog" => monitor::watchdog(&form, self, device),
                "memballoon" => monitor::balloon(&form, device),
                "input" => input::page(&form, self, device),
                "serial" | "parallel" | "console" => character::port(&form, self, device),
                "redirdev" => character::redirection(&form, self, device),
                _ => other::device(&form, self, device),
            },
        }
        if let Page::Device(device) = &page {
            self.add_remove_button(&form, device);
        }
        form.sync(self);
        if let Some(old) = &*imp.current_form.borrow()
            && old_page.as_ref() == Some(&page)
        {
            form.expand_like(old);
        }
        imp.form.set_child(Some(form.widget()));
        imp.current_form.replace(Some(form));
        self.show_mode();
        self.update_buttons();
    }

    /// Makes the form again, once the current event is over.
    pub fn rebuild(&self) {
        if self.imp().rebuild_planned.replace(true) {
            return;
        }
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move || {
                editor.imp().rebuild_planned.set(false);
                editor.show_page(editor.page());
            }
        ));
    }

    fn show_mode(&self) {
        let imp = self.imp();
        if imp.edit.borrow().is_none() {
            return;
        }
        let is_xml = imp.mode.active_name().as_deref() == Some("xml");
        if is_xml {
            self.show_xml();
        }
        let name = if is_xml { "xml" } else { "settings" };
        imp.stack.set_visible_child_name(name);
    }

    pub fn show_xml_mode(&self) {
        self.imp().mode.set_active_name(Some("xml"));
    }

    /// Whether a setting is different, for the dot next to it.
    pub fn mark(&self, key: &form::Key) -> Mark {
        let definition = self.read(|edit| edit.definition.clone());
        let Some(definition) = definition else {
            return Mark::None;
        };
        if let form::Key::DiskSize(device) = key {
            return if self.is_growing(&Page::Device(device.clone())) {
                Mark::Changed
            } else {
                Mark::None
            };
        }
        if matches!(key, form::Key::Vcpus) {
            return self.vcpu_mark(&definition);
        }
        let imp = self.imp();
        let has = |changes: &[Change]| key.is_in(changes, &definition);
        let waits = has(&imp.waits.borrow());
        let on_page = imp.outside.on_page.borrow();
        Mark::of(has(&imp.unsaved.borrow()), on_page.mark(has, waits), waits)
    }

    /// The number is part of the same text as the maximum.
    fn vcpu_mark(&self, definition: &DomainDef) -> Mark {
        let count = definition.vcpus();
        let state = self.imp().state.borrow();
        let running = state.as_ref().and_then(|state| state.running.as_ref());
        let waits = self.imp().waits.borrow();
        let vcpu = form::Key::Setting("vcpu", &[""]);
        let waits = running.is_some_and(|running| running.vcpus() != count)
            && vcpu.is_in(&waits, definition);
        let has_unsaved = self.read(|edit| edit.original().vcpus()) != Some(count);
        let on_page = self.imp().outside.on_page.borrow();
        let is_new = on_page.mark(|changes| vcpu.is_in(changes, definition), waits);
        Mark::of(has_unsaved, is_new, waits)
    }

    // Devices

    /// Shows a device that was just added.
    pub fn added(&self, device: DeviceRef) {
        self.show_page(Page::Device(device));
        self.imp().split_view.set_show_content(true);
    }

    fn add_remove_button(&self, form: &Rc<Form>, device: &DeviceRef) {
        let reason = self.read(|edit| why_it_stays(edit, device)).flatten();
        form.group("", reason.as_deref().unwrap_or_default());
        let button = adw::ButtonRow::builder()
            .sensitive(reason.is_none())
            .title(gettext("_Remove Device…"))
            .use_underline(true)
            .build();
        button.add_css_class("destructive-action");
        let device = device.clone();
        button.connect_activated(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |_| {
                let device = device.clone();
                editor.spawn(|editor| async move { editor.ask_to_remove(device).await });
            }
        ));
        form.add(&button);
    }

    /// The place of a device in the saved settings, and whether the user can
    /// choose to take it out of the running VM now.
    fn other_places(&self, device: &DeviceRef) -> (Option<DeviceRef>, bool) {
        let saved = self.read(|edit| follow(device, &edit.definition, edit.original()));
        let Some(Some(saved)) = saved else {
            return (None, false);
        };
        // A temporary VM has no later, so there is nothing to choose.
        if self.is_temporary() {
            return (Some(saved), false);
        }
        let state = self.imp().state.borrow();
        let live = state.as_ref().and_then(|state| state.live.as_ref());
        let can_go_now = live
            .and_then(|live| {
                let place = self.read(|edit| follow(&saved, edit.original(), live))??;
                live.device(&place).map(can_hot_plug)
            })
            .unwrap_or(false);
        (Some(saved), can_go_now)
    }

    async fn ask_to_remove(&self, device: DeviceRef) {
        let (saved, can_go_now) = self.other_places(&device);
        let Some(saved) = saved.filter(|_| !self.is_new_vm()) else {
            // It was never there, so there is nothing to lose.
            self.remove(&device);
            return;
        };
        let title = self.page_title(&Page::Device(device.clone()));
        let mut text = if can_go_now {
            gettext(
                "The virtual machine is running. It can lose the device now, or keep it until it shuts down.",
            )
        } else if self.is_running() && !self.is_temporary() {
            gettext("The virtual machine is running, and keeps the device until it shuts down.")
        } else {
            gettext("It is removed when you apply the changes.")
        };
        if device.tag == "disk" {
            text += "\n\n";
            text += &gettext("The file with its contents stays.");
        }
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Remove {device}?").replace("{device}", &title))
            .body(text)
            .close_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("_Cancel"));
        if can_go_now {
            dialog.add_response("later", &gettext("After _Shutdown"));
            dialog.add_response("now", &gettext("Remove _Now"));
        } else {
            dialog.add_response("now", &gettext("_Remove"));
        }
        dialog.set_response_appearance("now", adw::ResponseAppearance::Destructive);
        let response = dialog.choose_future(Some(self)).await;
        let step = Step::new("vm.remove-device", N_("Question: remove the device?"));
        let step = step.vm(self.vm()).target(title).answer(&response).start();
        let _step = step.enter();
        if response == "cancel" {
            return;
        }
        if response == "later"
            && let Some(edit) = &mut *self.imp().edit.borrow_mut()
        {
            edit.keep_until_shutdown(saved);
        }
        self.remove(&device);
    }

    fn remove(&self, device: &DeviceRef) {
        // Its page would look at the next device otherwise.
        self.imp().current_form.take();
        let position = {
            let items = self.imp().items.borrow();
            let page = Page::Device(device.clone());
            items.iter().position(|(other, _)| *other == page)
        };
        self.change(|edit| {
            let is_usb = |device| Controller(device).is_usb();
            if device.tag == "controller" && edit.definition.device(device).is_some_and(is_usb) {
                edit.definition.remove_usb_controller(device);
            } else if device.tag == "graphics" {
                edit.definition.remove_graphics(device);
            } else if device.tag == "audio" {
                edit.definition.remove_audio(device);
            } else if device.tag == "serial" {
                edit.definition.remove_device(device);
                edit.definition.fit_serial_console();
            } else {
                edit.definition.remove_device(device);
            }
        });
        let next = {
            let items = self.imp().items.borrow();
            position
                .and_then(|position| items.get(position).or(items.last()))
                .map_or(Page::Overview, |(page, _)| page.clone())
        };
        self.show_page(next);
    }

    // What waits

    fn update_waiting(&self) {
        let imp = self.imp();
        let groups = {
            let state = imp.state.borrow();
            let running = state.as_ref().and_then(|state| state.running.as_ref());
            running
                .zip(self.read(|edit| edit.definition.clone()))
                .map(|(running, wanted)| changes::groups(running, &wanted, &imp.waits.borrow()))
                .unwrap_or_default()
        };
        let count: usize = groups.iter().map(|group| group.lines.len()).sum();
        let name = self.vm().display_name();
        if let [group] = groups.as_slice()
            && let [line] = group.lines.as_slice()
        {
            let text = gettext("{change} will change after the VM shuts down");
            let what = format!("{} › {}", group.title, line.label);
            imp.waiting_text.set_label(&text.replace("{change}", &what));
        } else if count > 0 {
            let text = ngettext(
                "{n} change will apply after the VM shuts down",
                "{n} changes will apply after the VM shuts down",
                count as u32,
            );
            imp.waiting_text
                .set_label(&text.replace("{n}", &count.to_string()));
        }
        imp.waiting.set_reveal_child(count > 0);
        if *imp.groups.borrow() != groups {
            let popover = (count > 0).then(|| changes::popover(self, &name, &groups));
            imp.review_button.set_popover(popover.as_ref());
            imp.groups.replace(groups);
        }
    }

    pub fn undo(&self, what: &Undo) {
        let step = Step::new("vm.undo-change", N_("Undo a waiting change"));
        let _step = step.vm(self.vm()).start().entered();
        let Some(running) = self
            .imp()
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.running.clone())
        else {
            return;
        };
        self.change_and_follow(|edit| match what {
            Undo::Values(parts) => {
                edit.definition.change_vcpus(&running, |definition| {
                    for (change, paths) in parts {
                        let paths: Option<Vec<&str>> = paths
                            .as_ref()
                            .map(|paths| paths.iter().map(String::as_str).collect());
                        undo(&running, definition, change, paths.as_deref());
                    }
                    definition.fit_scsi_addresses();
                    definition.fit_displays();
                });
            }
            Undo::BootOrder => {
                let order = running.boot_order();
                let order: Vec<_> = order
                    .iter()
                    .filter_map(|device| follow(device, &running, &edit.definition))
                    .collect();
                edit.definition.set_boot_order(&order);
            }
        });
    }

    pub fn undo_all(&self) {
        let step = Step::new("vm.undo-change", N_("Undo all waiting changes"));
        let _step = step.vm(self.vm()).start().entered();
        let state = self.imp().state.borrow().clone();
        self.change_and_follow(|edit| {
            if let Some(state) = &state {
                edit.undo_waiting(state);
            }
        });
    }

    /// For changes that can move the current device to another place.
    fn change_and_follow(&self, change: impl FnOnce(&mut DomainEdit)) {
        let old = self.read(|edit| edit.definition.clone());
        self.imp().current_form.take();
        self.change(change);
        let page = match (self.page(), old) {
            (Page::Device(device), Some(old)) => self
                .read(|edit| follow(&device, &old, &edit.definition))
                .flatten()
                .map_or(Page::Overview, Page::Device),
            (page, _) => page,
        };
        self.show_page(page);
    }

    // Applying

    /// Returns whether all of it worked. If not, the user sees the error here,
    /// so the window should stay.
    async fn apply(&self) -> bool {
        let imp = self.imp();
        if self.shows_missing_image() {
            return false;
        }
        let Some(edit) = self.read(Clone::clone) else {
            return false;
        };
        if let Some(new) = imp.new_vm.get() {
            return self.create(new, edit).await;
        }
        imp.is_applying.set(true);
        self.update_buttons();
        let parts = log_changes(&edit, &self.vm().with(|vm| vm.name.clone()));
        let id = self.vm().id();
        let result = match self.libvirt(|libvirt| libvirt.apply_changes(&id, edit)) {
            Ok(call) => call.await,
            Err(error) => Err(error),
        };
        let result = match result {
            Ok(report) => {
                log_report(&report, &parts);
                self.show_report(&report);
                self.read_disk_sizes().await;
                // There can be new images now.
                self.imp().volumes.take();
                self.read_edit().await.map(|()| !report.has_failures())
            }
            Err(error) => Err(error),
        };
        imp.is_applying.set(false);
        self.update_buttons();
        if let Err(error) = &result {
            errors::show(self, error);
        }
        result.unwrap_or(false)
    }

    async fn create(&self, new: &NewVm, edit: DomainEdit) -> bool {
        let imp = self.imp();
        imp.is_applying.set(true);
        self.update_buttons();
        self.set_can_close(false);
        log_changes(&edit, &self.vm().with(|vm| vm.name.clone()));
        let result = (new.create)(edit).await;
        imp.is_applying.set(false);
        match &result {
            Ok(()) => {
                self.force_close();
            }
            Err(error) => {
                self.update_buttons();
                let heading = gettext("Could Not Create the Virtual Machine");
                errors::show_with_heading(self, &heading, error);
            }
        }
        result.is_ok()
    }

    /// libvirt refuses a hard disk without an image. So this leads to the
    /// first one, and says whether there is any.
    fn shows_missing_image(&self) -> bool {
        let without = |edit: &DomainEdit| {
            let mut disks = edit.definition.disks();
            disks.position(|disk| !disk.is_removable() && disk.source().is_none())
        };
        let Some(place) = self.read(without).flatten() else {
            return false;
        };
        let page = Page::Device(DeviceRef::new("disk", place));
        let summary = gettext(
            "Choose an image for {disk} or create a new one. You can also remove the disk.",
        )
        .replace("{disk}", &self.page_title(&page));
        let imp = self.imp();
        imp.mode.set_active_name(Some("settings"));
        self.show_page(page);
        imp.split_view.set_show_content(true);
        let error = VcError::new(ErrorKind::InvalidState, summary);
        errors::show_with_heading(self, &gettext("A Disk Has No Image"), &error);
        true
    }

    async fn read_disk_sizes(&self) {
        let id = self.vm().id();
        if let Ok(sizes) = self.libvirt(|libvirt| libvirt.disk_sizes(&id))
            && let Ok(sizes) = sizes.await
        {
            self.imp().disk_sizes.replace(sizes);
        }
    }

    fn show_report(&self, report: &ApplyReport) {
        let changes = report.changes.iter().map(|(_, outcome)| outcome);
        let outcomes = changes.chain(report.disks.iter().map(|(_, outcome)| outcome));
        let mut requested = false;
        for outcome in outcomes {
            match outcome {
                Outcome::Failed(error) => {
                    errors::show(self, error);
                    return;
                }
                Outcome::NextStart(Some(error)) => {
                    // The settings are stored, so this is not a failure.
                    let toast = self.toast(&gettext(
                        "The running virtual machine could not take a change. It gets it after it shuts down.",
                    ));
                    toast.set_button_label(Some(&gettext("_Details")));
                    toast.connect_button_clicked(glib::clone!(
                        #[weak(rename_to = editor)]
                        self,
                        #[strong]
                        error,
                        move |_| errors::show(&editor, &error)
                    ));
                    return;
                }
                Outcome::Requested => requested = true,
                Outcome::Applied | Outcome::NextStart(None) => {}
            }
        }
        if requested {
            self.toast(&gettext(
                "The guest was asked to let go of the device, and has not done so yet",
            ));
        } else if !report.disks.is_empty() {
            self.toast(&gettext(
                "The disk is larger. To use the space, also grow the partition in the guest.",
            ));
        } else {
            self.toast(&gettext("Settings applied"));
        }
    }

    /// Makes the waiting changes happen. The ones that are not applied yet
    /// are part of what the user sees there, so they come along.
    async fn shut_down(&self) {
        if self.has_changes() && !self.apply().await {
            return;
        }
        let (vm, action) = (self.vm(), PowerAction::ShutDown);
        let wait = GuestWait::new(vm, action);
        match guest_wait::power(vm, action).await {
            Ok(()) => {
                self.toast(&gettext("The guest was asked to shut down"));
                if let Some(view) = self.main_view() {
                    vm_actions::watch_guest(Place::new(&view), vm, action, wait, PATIENCE);
                }
            }
            Err(error) => errors::show(self, &error),
        }
    }

    async fn apply_and_restart(&self) {
        if self.has_changes() && !self.apply().await {
            return;
        }
        if let Some(view) = self.main_view() {
            restart::restart(&view, self.vm());
            self.force_close();
            // The user can watch it start there.
            view.open_vm_at(self.vm(), "console");
        }
    }

    /// Back to the wizard, which does not know the changes.
    fn ask_to_discard(&self) {
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Go Back to the Wizard?"))
            .body(gettext("The changes that you made here will be lost."))
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("discard", &gettext("_Discard Changes"));
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        let step = Step::new("vm.discard-custom", N_("Question: discard the changes?"));
        steps::on_answer(
            &dialog,
            step,
            glib::clone!(
                #[weak(rename_to = editor)]
                self,
                move |answer| {
                    if answer == "discard" {
                        editor.force_close();
                    }
                }
            ),
        );
        dialog.present(Some(self));
    }

    fn ask_before_closing(&self) {
        if self.imp().is_applying.get() {
            return;
        }
        if self.is_new_vm() {
            self.ask_to_discard();
            return;
        }
        let can_apply = self.imp().apply_button.is_sensitive();
        self.spawn(|editor| async move {
            let dialog = adw::AlertDialog::builder()
                .heading(gettext("Apply Changes?"))
                .body(gettext("Changes that are not applied will be lost."))
                .close_response("cancel")
                .default_response("apply")
                .build();
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("discard", &gettext("_Discard"));
            dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
            dialog.add_response("apply", &gettext("_Apply"));
            dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
            dialog.set_response_enabled("apply", can_apply);
            let answer = dialog.choose_future(Some(&editor)).await;
            let step = Step::new("vm.apply", N_("Question: apply the changes?"));
            let step = step.vm(editor.vm()).answer(&answer).start();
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

/// Logs each changed setting as a side step, because one click applies all.
/// Returns them with what they are about. A report hides `names`.
fn log_changes(edit: &DomainEdit, vm: &str) -> Vec<(Vec<Change>, Span)> {
    let groups = changes::groups(edit.original(), &edit.definition, &edit.changes());
    let mut parts = Vec::new();
    for group in groups {
        for line in group.lines {
            let part = steps::part("change");
            let (old, new) = if line.is_private() {
                (None, None)
            } else {
                (Some(line.old), Some(line.new))
            };
            let names = line.names.iter().filter(|_| old.is_some());
            let names: Vec<_> = names.map(|(kind, name)| format!("{kind}:{name}")).collect();
            let names = names.join("\n");
            tracing::info!(
                parent: &part, vm, device = group.title, setting = line.label, old, new, names,
                "change"
            );
            let about = match line.undo {
                Undo::Values(changes) => changes.into_iter().map(|(change, _)| change).collect(),
                Undo::BootOrder => Vec::new(),
            };
            parts.push((about, part));
        }
    }
    parts
}

/// Puts the result of each change next to it.
fn log_report(report: &ApplyReport, parts: &[(Vec<Change>, Span)]) {
    let log = |span: &Span, what: &str, outcome: &Outcome| match outcome {
        Outcome::Applied => tracing::info!(parent: span, what, "applied"),
        Outcome::Requested => tracing::info!(parent: span, what, "the guest was asked"),
        Outcome::NextStart(None) => tracing::info!(parent: span, what, "waits for a shutdown"),
        Outcome::NextStart(Some(error)) => tracing::warn!(
            parent: span, what, "waits for a shutdown, because it failed now\n{}", error.log_text()
        ),
        Outcome::Failed(error) => {
            tracing::error!(parent: span, what, "not applied\n{}", error.log_text());
        }
    };
    let whole = Span::current();
    for (change, outcome) in &report.changes {
        let part = parts
            .iter()
            .find(|(about, _)| about.iter().any(|other| other.item == change.item));
        let what = match &change.item {
            Item::Setting(name) | Item::Metadata(name) => name.clone(),
            Item::Device { old, new } => new
                .as_ref()
                .or(old.as_ref())
                .map_or_else(String::new, |place| {
                    format!("{} {}", place.tag, place.index)
                }),
        };
        log(part.map_or(&whole, |(_, span)| span), &what, outcome);
    }
    for (disk, outcome) in &report.disks {
        log(&whole, disk, outcome);
    }
}

/// Where a device of `from` is in `to`.
pub fn follow(device: &DeviceRef, from: &DomainDef, to: &DomainDef) -> Option<DeviceRef> {
    match_devices(from, to)
        .into_iter()
        .find(|(old, _)| old.as_ref() == Some(device))
        .and_then(|(_, new)| new)
}

/// The settings that a running VM would have if it had started with them.
fn running_settings(edit: &DomainEdit, state: Option<&DomainState>) -> DomainDef {
    let mut definition = edit.original().clone();
    if let Some(running) = state.and_then(|state| state.running.as_ref()) {
        undo_all(running, &mut definition, |definition| {
            virtual_commando_xml::pending_changes(running, definition)
        });
    }
    definition
}

fn list_items(domain: &DomainDef) -> Vec<(Page, Description)> {
    let text = |icon, title: String, summary: String| Description {
        icon,
        title,
        summary,
    };
    let mut items = vec![
        (
            Page::Overview,
            text(
                "vc-window-symbolic",
                gettext("Overview"),
                gettext("Name, OS, firmware"),
            ),
        ),
        (
            Page::Boot,
            text("system-run-symbolic", gettext("Boot Order"), String::new()),
        ),
        (Page::Cpu, devices::processor(domain)),
        (
            Page::Memory,
            devices::memory(domain)
                .unwrap_or_else(|| text("vc-memory-symbolic", gettext("Memory"), String::new())),
        ),
    ];
    let first_device = items.len();
    for (place, device) in domain.device_refs() {
        if let Some(description) = devices::describe(device) {
            items.push((Page::Device(place), description));
        }
    }
    // "Hard Disk 1" and "Hard Disk 2", but only "Hard Disk" when it is alone.
    let titles: Vec<_> = items.iter().map(|(_, item)| item.title.clone()).collect();
    for (position, (_, item)) in items.iter_mut().enumerate().skip(first_device) {
        let same = |titles: &[String]| titles.iter().filter(|title| **title == item.title).count();
        if same(&titles) > 1 {
            let number = same(&titles[..=position]);
            item.title = format!("{} {number}", item.title);
        }
    }
    let order: Vec<_> = domain
        .boot_order()
        .into_iter()
        .filter_map(|device| {
            let page = Page::Device(device);
            items.iter().find(|(other, _)| *other == page)
        })
        .map(|(_, item)| item.title.clone())
        .collect();
    let boot = items.iter_mut().find(|(page, _)| *page == Page::Boot);
    if let Some((_, boot)) = boot {
        boot.summary = if order.is_empty() {
            gettext("Not set")
        } else {
            order.join(", ")
        };
    }
    items
}

pub fn list_row(icon: &str) -> gtk::ListBoxRow {
    let content = gtk::Box::builder()
        .spacing(12)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    content.append(&gtk::Image::from_icon_name(icon));
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .build();
    for classes in [&[][..], &["dimmed", "caption"]] {
        let label = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(classes)
            .build();
        texts.append(&label);
    }
    content.append(&texts);
    content.append(&form::dot());
    gtk::ListBoxRow::builder().child(&content).build()
}

pub fn fill_list_row(row: &gtk::ListBoxRow, description: &Description, mark: Mark) {
    let content = row.child().expect("made by list_row()");
    let dot = content.last_child().expect("made by list_row()");
    let texts = dot.prev_sibling().expect("made by list_row()");
    let labels = [texts.first_child(), texts.last_child()];
    for (label, text) in labels
        .into_iter()
        .zip([&description.title, &description.summary])
    {
        if let Some(label) = label.and_downcast::<gtk::Label>() {
            label.set_label(text);
            label.set_visible(!text.is_empty());
            label.set_tooltip_text(Some(text));
        }
    }
    form::set_dot(&dot, mark);
    let state = form::mark_text(mark).unwrap_or_default();
    let text = devices::join(vec![
        Some(description.title.clone()),
        Some(description.summary.clone()),
        Some(state),
    ]);
    row.update_property(&[gtk::accessible::Property::Label(&text)]);
}
