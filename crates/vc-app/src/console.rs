// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The Console view of a VM: its screen, what covers that while there is
//! nothing to see, the status bar, and the toolbar in fullscreen.

pub mod backend;
pub mod devices;
mod login;
mod recorder;
mod send_keys;

use std::cell::{Cell, OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{CompositeTemplate, gdk, gio, glib};
use virtual_commando_console::{CaptureSettings, ConsoleState, ConsoleView, KeyCombo, Scaling};
use virtual_commando_core::{ConsoleKind, VcError};

pub use self::recorder::{Recorded, Texts, record};
use crate::library::{ConnectionState, Status, VcVm, Work, watch};
use crate::logging::steps::{self, N_, Step};
use crate::widgets::{PowerButtons, while_mapped};
use crate::{settings, vm_actions};

/// How often to ask what the devices do.
const ACTIVITY_INTERVAL: Duration = Duration::from_secs(1);
/// How often to ask how much of a VM is on the disk while it is suspended.
const SAVE_INTERVAL: Duration = Duration::from_millis(250);
/// Most connections are there sooner, and then this would only flicker.
const CONNECTING_IS_SLOW: Duration = Duration::from_millis(600);
/// When a VM turns off, its screen goes before the host tells about it.
const VM_MAY_BE_OFF: Duration = Duration::from_millis(1500);
/// How long the toolbar stays without the pointer.
const TOOLBAR_TIME: Duration = Duration::from_secs(2);
/// How close to the top edge the pointer brings the toolbar.
const TOP_EDGE: f64 = 3.0;
/// The guest gets a character about every 24 ms.
const TYPED_PER_SECOND: usize = 40;

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/console-page.ui")]
    pub struct VcConsolePage {
        #[template_child]
        pub banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub screen_place: TemplateChild<gtk::Viewport>,
        #[template_child]
        pub cover: TemplateChild<gtk::Box>,
        #[template_child]
        pub cover_spinner: TemplateChild<adw::Spinner>,
        #[template_child]
        pub cover_title: TemplateChild<gtk::Label>,
        #[template_child]
        pub cover_text: TemplateChild<gtk::Label>,
        #[template_child]
        pub cover_bar: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub login_place: TemplateChild<adw::Bin>,
        #[template_child]
        pub cover_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub start_paused: TemplateChild<gtk::Button>,
        #[template_child]
        pub discard: TemplateChild<gtk::Button>,
        #[template_child]
        pub open_settings: TemplateChild<gtk::Button>,
        #[template_child]
        pub toolbar_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub toolbar: TemplateChild<gtk::Box>,
        #[template_child]
        pub toolbar_title: TemplateChild<gtk::Label>,
        #[template_child]
        pub toolbar_power: TemplateChild<adw::Bin>,
        #[template_child]
        pub toolbar_keys: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub toolbar_usb: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub toolbar_scaling: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub toolbar_hint: TemplateChild<gtk::Box>,
        #[template_child]
        pub status_bar: TemplateChild<gtk::Box>,
        #[template_child]
        pub hint_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub hint: TemplateChild<gtk::Box>,
        #[template_child]
        pub scaling: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub devices: TemplateChild<gtk::Box>,
        #[template_child]
        pub agent: TemplateChild<gtk::Box>,
        #[template_child]
        pub agent_icon: TemplateChild<gtk::Image>,

        pub vm: OnceCell<VcVm>,
        /// The console in `screen_place`, and what it can show.
        pub screen: RefCell<Option<ConsoleView>>,
        pub kind: Cell<Option<ConsoleKind>>,
        pub actions: gio::SimpleActionGroup,
        pub icons: devices::DeviceIcons,
        pub login: login::LoginForm,
        pub power: PowerButtons,
        /// The header bar shows these, so they are not in the template.
        pub header: gtk::Box,
        pub header_keys: gtk::MenuButton,
        pub header_usb: gtk::MenuButton,
        pub is_narrow: Cell<bool>,
        pub is_fullscreen: Cell<bool>,
        /// Before it was in fullscreen, which always captures the input.
        pub was_captured: Cell<bool>,
        /// Waiting for the address of the screen.
        pub is_opening: Cell<bool>,
        pub is_slow: Cell<bool>,
        /// The `VmSummary::run` that the screen belongs to, until it ends.
        pub run: RefCell<Option<String>>,
        pub was_suspended: Cell<bool>,
        /// Why there was no screen to connect to.
        pub error: RefCell<Option<VcError>>,
        /// The connection to the screen broke, and the VM still runs.
        pub is_lost: Cell<bool>,
        /// The host was gone, so the screen may work again when it is back.
        pub host_was_gone: Cell<bool>,
        pub last_state: RefCell<ConsoleState>,
        pub is_reading: Cell<bool>,
        /// How much of the VM is on the disk, from 0 to 1, if the host tells.
        pub saved: Cell<Option<f64>>,
        pub is_reading_save: Cell<bool>,
        pub toolbar_timer: RefCell<Option<glib::SourceId>>,
        pub is_on_toolbar: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcConsolePage {
        const NAME: &'static str = "VcConsolePage";
        type Type = super::VcConsolePage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcConsolePage {
        fn dispose(&self) {
            self.screen.take();
            if let Some(timer) = self.toolbar_timer.take() {
                timer.remove();
            }
        }
    }
    impl WidgetImpl for VcConsolePage {}
    impl BinImpl for VcConsolePage {}
}

glib::wrapper! {
    pub struct VcConsolePage(ObjectSubclass<imp::VcConsolePage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// What is in front of the screen.
#[derive(Default)]
struct Cover {
    is_dim: bool,
    /// The screen has no colors, because the VM stands still.
    is_gray: bool,
    is_busy: bool,
    /// A bar instead of the spinner, from 0 to 1.
    fraction: Option<f64>,
    title: String,
    text: String,
    /// Start, Restore or Resume.
    has_button: bool,
    /// The settings can help.
    has_settings: bool,
    /// The form for the password.
    has_login: bool,
}

/// How input is captured, from the preferences.
pub fn capture_settings() -> CaptureSettings {
    let settings = settings::app();
    let combo = |key: &str| KeyCombo::parse(&settings.string(key));
    CaptureSettings {
        capture: combo("console-toggle-shortcut").unwrap_or(CaptureSettings::CAPTURE),
        mouse_lock: combo("console-mouse-lock-shortcut"),
        system_shortcuts: settings.boolean("console-system-shortcuts"),
    }
}

/// Fills `place` with one key cap for each key.
pub fn show_keys(place: &gtk::Box, names: &[String]) {
    while let Some(child) = place.first_child() {
        place.remove(&child);
    }
    for name in names {
        place.append(&key_cap(name));
    }
}

fn key_cap(name: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(name)
        .valign(gtk::Align::Center)
        .css_classes(["keycap"])
        .build()
}

fn scaling_menu() -> gio::Menu {
    let modes = gio::Menu::new();
    for (label, mode) in [
        (gettext("_Fit to Window"), "fit"),
        (gettext("_100%"), "one-to-one"),
    ] {
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some("console.scaling"), Some(&mode.to_variant()));
        modes.append_item(&item);
    }
    let guest = gio::Menu::new();
    guest.append(
        Some(&gettext("_Resize Guest to Window")),
        Some("console.resize-guest"),
    );
    let menu = gio::Menu::new();
    menu.append_section(None, &modes);
    menu.append_section(None, &guest);
    menu
}

impl VcConsolePage {
    /// Called once.
    pub fn set_vm(&self, vm: &VcVm) {
        let imp = self.imp();
        let _ = imp.vm.set(vm.clone());
        self.set_up_menus(vm);
        self.set_up_actions();
        self.set_up_toolbar();
        self.set_up_login();
        self.use_console(backend::choose(vm).unwrap_or(ConsoleKind::Spice));

        imp.banner.connect_button_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| {
                let step = Step::new("console.reconnect", N_("Reconnect to the screen"));
                step.vm(page.vm()).run(|| page.reconnect());
            }
        ));
        watch(vm, "changed", self, Self::update);
        if let Some(connection) = vm.connection() {
            watch(&connection, "changed", self, Self::update);
        }
        let settings = settings::app();
        for key in [
            "console-toggle-shortcut",
            "console-mouse-lock-shortcut",
            "console-system-shortcuts",
            "console-scaling",
            "console-resize-guest",
            "console-keep-toolbar",
        ] {
            let signal = format!("changed::{key}");
            watch(&settings, &signal, self, Self::apply_settings);
        }
        let backend = format!("changed::{}", backend::SETTING);
        watch(&settings, &backend, self, Self::update);
        self.apply_settings();
        // Looking at a VM is what connects to its screen.
        self.connect_map(Self::update);
        // The tab can close now, and the next one starts with this picture.
        self.connect_unmap(Self::keep_picture);
        if let Some(picture) = vm.last_picture() {
            self.screen().show_picture(&picture);
        } else if vm.status() == Status::Suspended {
            self.load_picture();
        }
        while_mapped(self, ACTIVITY_INTERVAL, Self::read_activity);
        self.update();
    }

    /// Shows the VM with a console for this kind of display from now on.
    fn use_console(&self, kind: ConsoleKind) {
        let imp = self.imp();
        if imp.kind.replace(Some(kind)) == Some(kind) {
            return;
        }
        let old = imp.screen.borrow().clone();
        let picture = old.as_ref().and_then(ConsoleView::screenshot);
        let had_focus = old.as_ref().is_some_and(|old| old.has_focus());
        let screen = backend::create(kind);
        if let Some(picture) = picture {
            screen.show_picture(&picture);
        }
        // Before anything can react to it.
        imp.screen.replace(Some(screen.clone()));
        screen.connect_changed(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.screen_changed()
        ));
        screen.connect_grab_changed(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |screen| {
                let (is_captured, is_mouse_locked) =
                    (screen.is_grabbed(), screen.is_mouse_locked());
                tracing::info!(is_captured, is_mouse_locked, "input");
                page.input_changed();
            }
        ));
        screen.connect_has_focus_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.input_changed()
        ));
        imp.screen_place.set_child(Some(&screen));
        let Some(old) = old else { return };
        // Only now, because the page must not react to it any more.
        old.close();
        imp.last_state.take();
        imp.error.take();
        imp.is_lost.set(false);
        self.apply_settings();
        if had_focus {
            screen.grab_focus();
        }
        let vm = self.vm().with(|vm| vm.name.clone());
        tracing::info!(vm, ?kind, "another console");
    }

    /// The console that shows the VM right now.
    pub fn screen(&self) -> ConsoleView {
        let screen = self.imp().screen.borrow();
        screen.clone().expect("set by set_vm()")
    }

    fn vm(&self) -> &VcVm {
        self.imp().vm.get().expect("set by set_vm()")
    }

    fn set_up_menus(&self, vm: &VcVm) {
        let imp = self.imp();
        imp.header.set_spacing(6);
        imp.header_keys.set_icon_name("input-keyboard-symbolic");
        imp.header_keys.set_always_show_arrow(true);
        imp.header_keys
            .set_tooltip_text(Some(&gettext("Send Keys")));
        imp.header_usb.set_icon_name("media-removable-symbolic");
        imp.header_usb
            .set_tooltip_text(Some(&gettext("USB Devices")));
        let fullscreen = gtk::Button::builder()
            .icon_name("view-fullscreen-symbolic")
            .tooltip_text(gettext("Fullscreen"))
            .action_name("win.fullscreen")
            .focus_on_click(false)
            .build();
        imp.header.append(&imp.header_keys);
        imp.header.append(&imp.header_usb);
        imp.header.append(&fullscreen);

        for button in [&imp.header_keys, &*imp.toolbar_keys] {
            button.set_menu_model(Some(&send_keys::menu()));
            if let Some(popover) = button.popover() {
                send_keys::explain(&popover);
            }
        }
        for button in [&imp.header_usb, &*imp.toolbar_usb] {
            button.set_popover(Some(&devices::usb_popover(vm)));
        }
        for button in [&*imp.scaling, &*imp.toolbar_scaling] {
            button.set_menu_model(Some(&scaling_menu()));
        }
        imp.toolbar_power.set_child(Some(&imp.power.widget));
    }

    fn set_up_actions(&self) {
        let imp = self.imp();
        let keys = gio::SimpleAction::new("send-keys", Some(glib::VariantTy::STRING));
        keys.connect_activate(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_, name| {
                let name = name.and_then(glib::Variant::str).unwrap_or_default();
                let Some(keys) = send_keys::keys(name) else {
                    return;
                };
                let step = Step::new("console.send-keys", N_("Send keys"));
                step.vm(page.vm())
                    .target(name)
                    .run(|| page.screen().send_keys(&keys));
            }
        ));
        imp.actions.add_action(&keys);
        let add = |name: &str, react: fn(&Self)| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, _| react(&page)
            ));
            imp.actions.add_action(&action);
        };
        add("custom-keys", Self::ask_for_keys);
        add("paste", |page| {
            let step = Step::new("console.paste", N_("Type the clipboard into the VM"));
            step.vm(page.vm()).run(|| page.type_clipboard());
        });
        let settings = settings::app();
        let resize = gio::SimpleAction::new_stateful("resize-guest", None, &false.to_variant());
        resize.connect_activate(|_, _| {
            let settings = settings::app();
            let resizes = settings.boolean("console-resize-guest");
            if let Err(error) = settings.set_boolean("console-resize-guest", !resizes) {
                tracing::warn!("could not save: {error}");
            }
        });
        imp.actions.add_action(&resize);
        let scaling = gio::SimpleAction::new_stateful(
            "scaling",
            Some(glib::VariantTy::STRING),
            &"".to_variant(),
        );
        scaling.connect_activate(move |_, mode| {
            let mode = mode.and_then(glib::Variant::str).unwrap_or_default();
            if let Err(error) = settings.set_string("console-scaling", mode) {
                tracing::warn!("could not save: {error}");
            }
        });
        imp.actions.add_action(&scaling);
        for widget in [self.upcast_ref(), imp.header.upcast_ref::<gtk::Widget>()] {
            widget.insert_action_group("console", Some(&imp.actions));
        }
    }

    fn action(&self, name: &str) -> gio::SimpleAction {
        let action = self.imp().actions.lookup_action(name);
        action.and_downcast().expect("added by set_up_actions()")
    }

    fn apply_settings(&self) {
        let settings = settings::app();
        self.screen().set_capture_settings(capture_settings());
        // The window has the same shortcut, and it has to work always.
        let fullscreen = KeyCombo::parse("<Control><Alt>Return");
        self.screen()
            .set_reserved_shortcuts(fullscreen.into_iter().collect());
        let mode = settings.string("console-scaling");
        let scaling = match mode.as_str() {
            "one-to-one" => Scaling::OneToOne,
            _ => Scaling::Fit,
        };
        if self.screen().scaling() != scaling {
            self.screen().set_scaling(scaling);
        }
        self.action("scaling").set_state(&mode.to_variant());
        let resizes = settings.boolean("console-resize-guest");
        if self.screen().resizes_guest() != resizes {
            self.screen().set_resizes_guest(resizes);
        }
        self.update_hint();
        self.update_status();
        self.show_toolbar();
    }

    // The connection to the screen

    /// Whether the VM has a screen that this app can show.
    fn can_show(&self) -> bool {
        backend::choose(self.vm()).is_some()
    }

    fn is_active(&self) -> bool {
        self.vm().with(|vm| vm.state.is_active())
    }

    fn sync(&self) {
        let imp = self.imp();
        if let Some(kind) = backend::choose(self.vm()) {
            self.use_console(kind);
        }
        let state = self.screen().state();
        if !self.is_active() {
            imp.error.take();
            imp.is_lost.set(false);
            if state != ConsoleState::Closed {
                self.screen().close();
            }
            return;
        }
        let host = self.vm().connection().map(|connection| connection.state());
        if host != Some(ConnectionState::Connected) {
            imp.host_was_gone.set(true);
            return;
        }
        // It can be off for such a short time that nobody noticed.
        let is_new_run = self.vm().with(|vm| vm.run != *imp.run.borrow());
        let is_new_try = imp.host_was_gone.take() || is_new_run;
        let is_closed = match state {
            ConsoleState::Closed => imp.error.borrow().is_none() || is_new_try,
            ConsoleState::NeedsPassword { .. } | ConsoleState::Disconnected(_) => is_new_try,
            _ => false,
        };
        if is_closed && self.is_mapped() && self.can_show() {
            self.open();
        }
    }

    fn open(&self) {
        let imp = self.imp();
        let provider = self
            .vm()
            .connection()
            .and_then(|connection| connection.provider());
        let Some(provider) = provider else { return };
        if imp.is_opening.replace(true) {
            return;
        }
        imp.run.replace(self.vm().with(|vm| vm.run.clone()));
        imp.error.take();
        imp.is_lost.set(false);
        imp.is_slow.set(false);
        imp.login.reset();
        self.screen().set_login(self.vm().console_login());
        self.later(CONNECTING_IS_SLOW, |page| {
            page.imp().is_slow.set(true);
            page.update_cover();
        });
        let vm = self.vm().with(|vm| vm.name.clone());
        let kind = imp.kind.get().unwrap_or(ConsoleKind::Spice);
        tracing::info!(vm, ?kind, "connecting to the screen");
        let source = provider.console_source(&self.vm().id(), kind);
        steps::spawn(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                let source = source.await;
                page.imp().is_opening.set(false);
                if page.imp().kind.get() != Some(kind) {
                    // The user switched meanwhile.
                    return page.sync();
                }
                match source {
                    Ok(source) if page.is_active() => page.screen().open(source),
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(vm, "no screen to connect to\n{}", error.log_text());
                        page.imp().error.replace(Some(error));
                        page.lost_soon();
                    }
                }
            }
        ));
    }

    fn load_picture(&self) {
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                if let Some(picture) = page.vm().load_picture().await {
                    page.screen().show_picture(&picture);
                }
            }
        ));
    }

    /// When the VM stops, its last picture stays only if it still says something,
    /// see `Status::has_picture`.
    fn update_picture(&self) {
        let imp = self.imp();
        let status = self.vm().status();
        let is_suspended = status == Status::Suspended;
        let was_suspended = imp.was_suspended.replace(is_suspended);
        if self.is_active() {
            return;
        }
        if status.has_picture() {
            self.keep_picture();
        }
        imp.run.take();
        if !status.has_picture() || (was_suspended && !is_suspended) {
            self.screen().clear_picture();
        }
    }

    fn keep_picture(&self) {
        let imp = self.imp();
        // Without a connection in this tab, the picture is not a newer one.
        if imp.run.borrow().is_none() {
            return;
        }
        if let Some(picture) = self.screen().screenshot() {
            self.vm().keep_picture(imp.run.borrow().clone(), picture);
        }
    }

    fn reconnect(&self) {
        self.imp().is_lost.set(false);
        self.update_banner();
        self.open();
    }

    /// Runs `react` later, if the page is still there.
    fn later(&self, delay: Duration, react: fn(&Self)) {
        let page = self.downgrade();
        glib::timeout_add_local_once(delay, move || {
            if let Some(page) = page.upgrade() {
                react(&page);
            }
        });
    }

    fn lost_soon(&self) {
        self.later(VM_MAY_BE_OFF, |page| {
            let imp = page.imp();
            page.sync();
            let is_gone = matches!(page.screen().state(), ConsoleState::Disconnected(_))
                || imp.error.borrow().is_some();
            if is_gone && !imp.is_opening.get() && page.is_active() {
                imp.is_lost.set(true);
                page.update_banner();
                page.update_cover();
            }
        });
    }

    fn screen_changed(&self) {
        let imp = self.imp();
        let state = self.screen().state();
        let old = imp.last_state.replace(state.clone());
        let is_new = old != state;
        if is_new {
            let vm = self.vm().with(|vm| vm.name.clone());
            match &state {
                ConsoleState::Closed | ConsoleState::Connecting => {}
                ConsoleState::NeedsPassword { user_name } => self.password_needed(*user_name),
                ConsoleState::Connected => {
                    tracing::info!(vm, "connected to the screen");
                    if imp.is_fullscreen.get() {
                        self.screen().grab_input();
                    }
                }
                ConsoleState::Disconnected(None) => {
                    tracing::info!(vm, "the screen was disconnected");
                }
                ConsoleState::Disconnected(Some(error)) => {
                    tracing::warn!(vm, "lost the screen\n{}", error.log_text());
                }
            }
            if matches!(state, ConsoleState::Disconnected(_)) {
                self.lost_soon();
            }
        }
        self.update_cover();
        self.update_banner();
        self.update_hint();
        self.update_status();
        if is_new {
            self.move_login_focus(&old);
        }
    }

    // What the user sees

    fn update(&self) {
        let imp = self.imp();
        self.sync();
        self.follow_save();
        self.update_picture();
        self.update_cover();
        self.update_banner();
        self.update_hint();
        self.update_status();
        let vm = self.vm();
        imp.toolbar_title.set_label(&vm.display_name());
        if let Some(connection) = vm.connection() {
            imp.power.update(vm, &connection);
        }
    }

    fn cover(&self) -> Option<Cover> {
        let imp = self.imp();
        let vm = self.vm();
        let is_active = self.is_active();
        let status = vm.status();
        // libvirt pauses it for that, but Resume would not work.
        let is_saving = vm.is_doing(Work::Saving);
        let is_covered = !is_active || is_saving || vm.is_doing(Work::Restoring);
        if let Some(busy) = vm.busy().filter(|_| is_covered) {
            return Some(Cover {
                is_dim: true,
                is_busy: true,
                fraction: imp.saved.get().filter(|_| is_saving),
                title: busy,
                ..Cover::default()
            });
        }
        let has_button = !is_active;
        let displays = vm.with(|vm| vm.displays.clone());
        if displays.is_empty() {
            return Some(Cover {
                is_dim: true,
                title: gettext("No Screen"),
                text: gettext(
                    "This virtual machine has no display. A text console for such machines comes in a later version. To see a screen, add a display in the settings.",
                ),
                has_button,
                has_settings: true,
                ..Cover::default()
            });
        }
        if !self.can_show() {
            return Some(Cover {
                is_dim: true,
                title: gettext("Can't Show This Display"),
                text: gettext(
                    "Virtual Commando can only show SPICE displays so far. You can change the type of the display in the settings.",
                ),
                has_button,
                has_settings: true,
                ..Cover::default()
            });
        }
        if !is_active {
            let capabilities = vm.connection().map(|connection| connection.capabilities());
            let lacks_spice = capabilities.is_some_and(|capabilities| {
                !capabilities.consoles.is_empty()
                    && !capabilities.consoles.contains(&ConsoleKind::Spice)
            });
            let mut cover = Cover {
                is_dim: true,
                has_button,
                ..Cover::default()
            };
            if lacks_spice {
                cover.title = gettext("SPICE Is Missing");
                cover.text = gettext(
                    "QEMU on the host has no support for SPICE, which shows the screen of this virtual machine. Install the package for it. On Ubuntu and Debian, that is qemu-system-modules-spice.",
                );
            } else if status == Status::Crashed {
                cover.title = gettext("The Virtual Machine Crashed");
            }
            return Some(cover);
        }
        // Before the cover of a paused VM, which has no screen without it.
        if let Some(cover) = self.login_cover() {
            return Some(cover);
        }
        if status == Status::Preserved {
            return Some(Cover {
                is_dim: true,
                title: gettext("The Virtual Machine Crashed"),
                text: gettext(
                    "It is kept on, so that you can find out what happened. To start it again, force it off first.",
                ),
                ..Cover::default()
            });
        }
        if matches!(status, Status::Paused | Status::Asleep) {
            return Some(Cover {
                is_dim: true,
                is_gray: true,
                has_button: true,
                ..Cover::default()
            });
        }
        let is_connecting =
            imp.is_opening.get() || self.screen().state() == ConsoleState::Connecting;
        (is_connecting && imp.is_slow.get()).then(|| Cover {
            is_dim: true,
            is_busy: true,
            title: gettext("Connecting to the Screen…"),
            ..Cover::default()
        })
    }

    fn update_cover(&self) {
        let imp = self.imp();
        let cover = self.cover();
        imp.cover.set_visible(cover.is_some());
        let has_login = cover.as_ref().is_some_and(|cover| cover.has_login);
        imp.login.show(has_login, self.is_checking_login());
        if cover.as_ref().is_some_and(|cover| cover.is_gray) {
            self.screen().add_css_class("paused");
        } else {
            self.screen().remove_css_class("paused");
        }
        let Some(cover) = cover else { return };
        if cover.is_dim {
            imp.cover.add_css_class("dim");
        } else {
            imp.cover.remove_css_class("dim");
        }
        imp.cover_spinner
            .set_visible(cover.is_busy && cover.fraction.is_none());
        imp.cover_bar.set_visible(cover.fraction.is_some());
        if let Some(fraction) = cover.fraction {
            imp.cover_bar.set_fraction(fraction);
            let percent = format!("{:.0} %", (fraction * 100.0).floor());
            imp.cover_bar.set_text(Some(&percent));
        }
        for (label, text) in [
            (&*imp.cover_title, &cover.title),
            (&*imp.cover_text, &cover.text),
        ] {
            label.set_label(text);
            label.set_visible(!text.is_empty());
        }
        let vm = self.vm();
        let primary = vm_actions::primary(vm);
        imp.cover_button.set_visible(cover.has_button);
        imp.cover_button.set_label(&primary.label);
        imp.cover_button.set_action_name(Some(primary.action));
        let is_startable = cover.has_button && !self.is_active();
        imp.start_paused
            .set_visible(is_startable && vm_actions::can_start_paused(vm));
        imp.discard
            .set_visible(is_startable && vm.status() == Status::Suspended);
        imp.open_settings.set_visible(cover.has_settings);
    }

    fn update_banner(&self) {
        let imp = self.imp();
        // Without the host, there is another banner that says so.
        let connection = self.vm().connection();
        let host_is_there =
            connection.is_some_and(|connection| connection.state() == ConnectionState::Connected);
        let is_lost = imp.is_lost.get() && host_is_there && self.is_active();
        if is_lost {
            let state = self.screen().state();
            let title = if let ConsoleState::NeedsPassword { .. } = state {
                gettext("The screen needs a password")
            } else {
                let error = match state {
                    ConsoleState::Disconnected(error) => error,
                    _ => imp.error.borrow().clone(),
                };
                error.map_or_else(
                    || gettext("The connection to the screen was lost"),
                    |error| error.summary().to_owned(),
                )
            };
            imp.banner.set_title(&title);
        }
        imp.banner.set_revealed(is_lost);
    }

    /// The focus or the captured input changed. That can be because the pointer
    /// is on its way to the hint, and GTK crashes if a widget that it goes to
    /// loses its parent meanwhile. So this waits until GTK is done with it, but
    /// not until the next picture.
    fn input_changed(&self) {
        let page = self.downgrade();
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            if let Some(page) = page.upgrade() {
                page.update_hint();
                page.update_status();
            }
            glib::ControlFlow::Break
        });
    }

    /// How to give the input to the VM, or how to get it back.
    fn update_hint(&self) {
        let imp = self.imp();
        let screen = &self.screen();
        let settings = screen.capture_settings();
        let is_mouse_locked = screen.is_mouse_locked();
        let is_captured = screen.is_grabbed() || is_mouse_locked;
        let mut keys = settings.capture;
        let text = if screen.is_grabbed() && is_mouse_locked {
            gettext("All input captured · release with {keys}")
        } else if screen.is_grabbed() {
            gettext("Keyboard captured · release with {keys}")
        } else if is_mouse_locked {
            keys = settings.mouse_lock.unwrap_or(keys);
            gettext("Mouse locked · free it with {keys}")
        } else if !screen.features().free_pointer {
            gettext("Click inside to lock the mouse · press {keys} to capture all input")
        } else if screen.has_keyboard() {
            gettext("Typing goes to the VM · press {keys} to capture all input")
        } else {
            gettext("Move the mouse inside to type · press {keys} to capture all input")
        };
        let keys = keys.names();
        for place in [&*imp.hint, &*imp.toolbar_hint] {
            fill_hint(place, &text, &keys, is_captured);
        }
        let plain = text.replace("{keys}", &keys.join("+"));
        imp.hint.set_tooltip_text(Some(&plain));
        let is_connected = self.screen().is_connected();
        imp.hint.set_visible(is_connected);
        let is_narrow = imp.is_narrow.get();
        imp.hint_window.set_visible(!is_narrow || is_captured);
        // There, only this matters.
        imp.toolbar_hint.set_visible(is_connected && is_captured);
    }

    fn update_status(&self) {
        let imp = self.imp();
        let vm = self.vm();
        let is_active = self.is_active();
        let is_connected = self.screen().is_connected();
        let is_narrow = imp.is_narrow.get();
        imp.status_bar
            .set_visible(is_active && !imp.is_fullscreen.get());

        let resize = self.action("resize-guest");
        let can_resize =
            self.screen().features().resize_guest && self.screen().scaling() == Scaling::Fit;
        let resizes = can_resize && self.screen().resizes_guest();
        resize.set_enabled(can_resize);
        resize.set_state(&resizes.to_variant());
        for name in ["send-keys", "custom-keys", "paste"] {
            self.action(name).set_enabled(is_connected);
        }

        let mode = match self.screen().scaling() {
            Scaling::OneToOne => gettext("100%"),
            Scaling::Fit if resizes => gettext("resize with window"),
            Scaling::Fit => gettext("fit to window"),
        };
        // How to get the input back is more important than the rest.
        let is_captured = self.screen().is_grabbed() || self.screen().is_mouse_locked();
        let has_room = !is_narrow || !is_captured;
        imp.scaling.set_visible(is_connected && has_room);
        imp.devices.set_visible(has_room);
        let (width, height) = self.screen().guest_size();
        let text = match width {
            0 => mode,
            _ => format!("{width}×{height} · {mode}"),
        };
        if is_narrow {
            imp.scaling.set_icon_name("zoom-fit-best-symbolic");
            imp.scaling
                .set_tooltip_text(Some(&format!("{}: {text}", gettext("Scaling"))));
        } else {
            imp.scaling.set_label(&text);
            imp.scaling.set_tooltip_text(Some(&gettext("Scaling")));
        }

        let ui = devices::ui(vm);
        let devices = ui
            .filter(|_| is_active)
            .map(|ui| vm.with(|vm| ui.status_devices(vm)));
        imp.icons
            .update(&imp.devices, vm, devices.unwrap_or_default());
        if !is_active {
            imp.icons.forget_activity();
        }
        for button in [&imp.header_usb, &*imp.toolbar_usb] {
            button.set_visible(ui.is_some());
            button.set_sensitive(is_active);
        }

        let has_agent = vm.with(|vm| vm.agent_connected);
        let knows_agent = vm
            .connection()
            .is_some_and(|connection| connection.capabilities().guest_agent);
        imp.agent.set_visible(knows_agent && !is_narrow);
        let (icon, class, other, text) = if has_agent {
            (
                "object-select-symbolic",
                "success",
                "dim-label",
                gettext("The guest agent is running in the VM"),
            )
        } else {
            (
                "window-close-symbolic",
                "dim-label",
                "success",
                gettext(
                    "The guest agent is not running in the VM. It lets the host shut the VM down cleanly and see its addresses.",
                ),
            )
        };
        imp.agent_icon.set_icon_name(Some(icon));
        imp.agent.add_css_class(class);
        imp.agent.remove_css_class(other);
        imp.agent.set_tooltip_text(Some(&text));
    }

    /// Asks how far it is, for as long as the app suspends the VM to the disk.
    /// libvirt has no numbers for restoring one, and answers nothing about the
    /// VM until that is done.
    fn follow_save(&self) {
        let imp = self.imp();
        if !self.vm().is_doing(Work::Saving) || imp.is_reading_save.replace(true) {
            return;
        }
        imp.saved.set(None);
        let page = self.downgrade();
        glib::spawn_future_local(async move {
            loop {
                let Some(progress) = page.upgrade().and_then(|page| page.save_progress()) else {
                    break;
                };
                let progress = progress.await;
                let Some(page) = page.upgrade() else { return };
                // At the end there are no numbers any more, and the bar stays.
                if let Ok(Some(fraction)) = progress {
                    let saved = page.imp().saved.get().unwrap_or(0.0);
                    page.imp().saved.set(Some(fraction.max(saved)));
                    page.update_cover();
                }
                drop(page);
                glib::timeout_future(SAVE_INTERVAL).await;
            }
            if let Some(page) = page.upgrade() {
                page.imp().is_reading_save.set(false);
            }
        });
    }

    /// `None` once the app is done with suspending it.
    fn save_progress(&self) -> Option<impl Future<Output = Result<Option<f64>, VcError>> + use<>> {
        let vm = self.vm();
        let provider = vm.connection()?.provider()?;
        vm.is_doing(Work::Saving)
            .then(|| provider.save_progress(&vm.id()))
    }

    fn read_activity(&self) {
        let imp = self.imp();
        let connection = self.vm().connection();
        let Some(provider) = connection
            .filter(|connection| connection.state() == ConnectionState::Connected)
            .and_then(|connection| connection.provider())
        else {
            return;
        };
        if !self.is_active() || devices::ui(self.vm()).is_none() || imp.is_reading.replace(true) {
            return;
        }
        let activity = provider.device_activity(&self.vm().id());
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                let activity = activity.await;
                page.imp().is_reading.set(false);
                // It fails while the VM turns off.
                if let Ok(activity) = activity {
                    page.imp().icons.show_activity(activity);
                }
            }
        ));
    }

    // Keys

    /// The window calls this for all keys, before it uses them itself.
    pub fn handle_key(
        &self,
        is_pressed: bool,
        key: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
    ) -> glib::Propagation {
        self.screen().handle_key(is_pressed, key, keycode, state)
    }

    fn ask_for_keys(&self) {
        let texts = Texts {
            heading: gettext("Custom Key Combo"),
            body: gettext("Hold all keys together, then let go."),
            button: gettext("_Send"),
        };
        let page = self.downgrade();
        record(
            self,
            texts,
            |_| None,
            move |recorded| {
                let Some(page) = page.upgrade() else { return };
                // Which ones is not in the log, because it could be a password.
                let step = Step::new("console.send-keys", N_("Send keys"));
                step.vm(page.vm())
                    .target("custom")
                    .run(|| page.screen().send_keys(&recorded.codes()));
            },
        );
    }

    fn type_clipboard(&self) {
        let text = self.clipboard().read_text_future();
        steps::spawn(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                let text = match text.await {
                    Ok(Some(text)) if !text.is_empty() => text,
                    other => {
                        if let Err(error) = other {
                            tracing::info!("the clipboard has no text: {error}");
                        }
                        return page.toast(&gettext("There is no text in the clipboard"), None);
                    }
                };
                page.type_text(&text);
            }
        ));
    }

    fn type_text(&self, text: &str) {
        let count = text.chars().count();
        let missing = self.screen().type_text(text);
        tracing::info!(count, missing, "typing");
        let seconds = count.div_ceil(TYPED_PER_SECOND);
        if missing > 0 {
            let text = ngettext(
                "{n} character is not on your keyboard and was left out",
                "{n} characters are not on your keyboard and were left out",
                missing as u32,
            );
            self.toast(&text.replace("{n}", &missing.to_string()), None);
        }
        if seconds > 3 {
            self.toast(&gettext("Typing the clipboard…"), Some(seconds as u32));
        }
    }

    /// With `typing_time`, it can stop the typing.
    fn toast(&self, text: &str, typing_time: Option<u32>) {
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        if let Some(seconds) = typing_time {
            toast.set_timeout(seconds);
            toast.set_button_label(Some(&gettext("_Stop")));
            toast.connect_button_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| {
                    let step = Step::new("console.stop-typing", N_("Stop typing the clipboard"));
                    step.vm(page.vm()).run(|| page.screen().type_text(""));
                }
            ));
        }
        let overlay = self.ancestor(adw::ToastOverlay::static_type());
        if let Some(overlay) = overlay.and_downcast::<adw::ToastOverlay>() {
            overlay.add_toast(toast);
        }
    }

    // Header bar and fullscreen

    /// The buttons for the end of the header bar, if they fit there.
    pub fn header_widget(&self) -> Option<gtk::Widget> {
        let imp = self.imp();
        (!imp.is_narrow.get()).then(|| imp.header.clone().upcast())
    }

    /// On a narrow window, the header bar is full. The status bar only has
    /// icons then, so the buttons go there.
    pub fn set_narrow(&self, is_narrow: bool) {
        let imp = self.imp();
        if imp.is_narrow.replace(is_narrow) == is_narrow {
            return;
        }
        if is_narrow {
            if let Some(parent) = imp.header.parent().and_downcast::<adw::Bin>() {
                parent.set_child(gtk::Widget::NONE);
            }
            imp.status_bar.append(&imp.header);
        } else {
            imp.status_bar.remove(&imp.header);
        }
        let mut button = imp.header.first_child();
        while let Some(widget) = button {
            if is_narrow {
                widget.add_css_class("flat");
            } else {
                widget.remove_css_class("flat");
            }
            button = widget.next_sibling();
        }
        for button in [&imp.header_keys, &imp.header_usb] {
            button.set_direction(if is_narrow {
                gtk::ArrowType::Up
            } else {
                gtk::ArrowType::Down
            });
        }
        imp.header.set_spacing(if is_narrow { 0 } else { 6 });
        self.update_hint();
        self.update_status();
    }

    /// Whether this is the view of the tab that the user looks at.
    pub fn set_current(&self, is_current: bool) {
        self.imp().header.set_visible(is_current);
    }

    pub fn is_fullscreen(&self) -> bool {
        self.imp().is_fullscreen.get()
    }

    /// Shows only the screen, with a toolbar that comes when it is needed.
    pub fn set_fullscreen(&self, is_fullscreen: bool) {
        let imp = self.imp();
        if imp.is_fullscreen.replace(is_fullscreen) == is_fullscreen {
            return;
        }
        imp.toolbar_revealer.set_visible(is_fullscreen);
        if is_fullscreen {
            imp.was_captured.set(self.screen().is_grabbed());
            self.screen().grab_input();
        } else if !imp.was_captured.get() {
            self.screen().release_input();
        }
        self.update_status();
        // It shows itself once, so that the user knows about it.
        self.show_toolbar();
        if self.screen().is_connected() {
            self.screen().grab_focus();
        }
    }

    fn set_up_toolbar(&self) {
        let imp = self.imp();
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        motion.connect_motion(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_, _, y| {
                if y <= TOP_EDGE {
                    page.show_toolbar();
                }
            }
        ));
        self.add_controller(motion);
        let hover = gtk::EventControllerMotion::new();
        hover.connect_enter(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_, _, _| page.imp().is_on_toolbar.set(true)
        ));
        hover.connect_leave(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| {
                page.imp().is_on_toolbar.set(false);
                page.hide_toolbar_later();
            }
        ));
        imp.toolbar.add_controller(hover);
    }

    fn show_toolbar(&self) {
        let imp = self.imp();
        if imp.is_fullscreen.get() {
            imp.toolbar_revealer.set_reveal_child(true);
            self.hide_toolbar_later();
        }
    }

    fn hide_toolbar_later(&self) {
        let imp = self.imp();
        if let Some(timer) = imp.toolbar_timer.take() {
            timer.remove();
        }
        let page = self.downgrade();
        let timer = glib::timeout_add_local_once(TOOLBAR_TIME, move || {
            let Some(page) = page.upgrade() else { return };
            let imp = page.imp();
            imp.toolbar_timer.take();
            let menus = [
                imp.power.menu(),
                &*imp.toolbar_keys,
                &*imp.toolbar_usb,
                &*imp.toolbar_scaling,
            ];
            if menus.iter().any(|menu| menu.is_active()) {
                page.hide_toolbar_later();
            } else if !imp.is_on_toolbar.get() && !settings::app().boolean("console-keep-toolbar") {
                imp.toolbar_revealer.set_reveal_child(false);
            }
        });
        imp.toolbar_timer.replace(Some(timer));
    }
}

/// `text` with key caps in place of `{keys}`.
fn fill_hint(place: &gtk::Box, text: &str, keys: &[String], is_captured: bool) {
    while let Some(child) = place.first_child() {
        place.remove(&child);
    }
    let icon = gtk::Image::from_icon_name("input-mouse-symbolic");
    icon.add_css_class("console-hint");
    place.append(&icon);
    let mut rest = text;
    while !rest.is_empty() {
        let Some(after) = rest.strip_prefix("{keys}") else {
            let first = rest.chars().next().map_or(0, char::len_utf8);
            let next = rest[first..].find('{');
            let end = next.map_or(rest.len(), |next| first + next);
            let label = gtk::Label::builder()
                .label(rest[..end].trim())
                .css_classes(["console-hint"])
                .build();
            place.append(&label);
            rest = &rest[end..];
            continue;
        };
        for name in keys {
            let cap = key_cap(name);
            cap.add_css_class("console-hint");
            place.append(&cap);
        }
        rest = after;
    }
    let mut child = place.first_child();
    while let Some(widget) = child {
        if is_captured {
            widget.add_css_class("captured");
        }
        child = widget.next_sibling();
    }
}
