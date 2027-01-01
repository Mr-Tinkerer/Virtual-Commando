// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Asks for the password of the screen, in front of it. The app remembers it
//! until it closes, so that connecting again needs no new answer.

use std::cell::Cell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_console::ConsoleState;
use virtual_commando_core::{ConsoleLogin, auth::Secret};

use super::{Cover, VcConsolePage};
use crate::logging::steps::{N_, Step};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Progress {
    /// Nobody answered since the last try to connect.
    #[default]
    Open,
    /// The display is told what the user entered.
    Answered,
    Cancelled,
}

pub struct LoginForm {
    widget: gtk::Box,
    user_name: adw::EntryRow,
    password: adw::PasswordEntryRow,
    error: gtk::Label,
    buttons: gtk::Box,
    connect: gtk::Button,
    cancel: gtk::Button,
    progress: Cell<Progress>,
}

impl Default for LoginForm {
    fn default() -> Self {
        let user_name = adw::EntryRow::builder().title(gettext("User Name")).build();
        let password = adw::PasswordEntryRow::builder()
            .title(gettext("Password"))
            .build();
        let rows = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        rows.append(&user_name);
        rows.append(&password);
        let error = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["heading"])
            .build();
        let button = |label: String| {
            gtk::Button::builder()
                .label(label)
                .use_underline(true)
                .css_classes(["pill"])
                .build()
        };
        let cancel = button(gettext("_Cancel"));
        let connect = button(gettext("C_onnect"));
        connect.add_css_class("suggested-action");
        let buttons = gtk::Box::builder()
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        buttons.append(&cancel);
        buttons.append(&connect);
        let widget = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .visible(false)
            .build();
        widget.append(&error);
        widget.append(&rows);
        widget.append(&buttons);
        Self {
            widget,
            user_name,
            password,
            error,
            buttons,
            connect,
            cancel,
            progress: Cell::default(),
        }
    }
}

impl LoginForm {
    /// The app tries to connect.
    pub fn reset(&self) {
        self.progress.set(Progress::Open);
    }

    pub fn show(&self, is_visible: bool, is_checking: bool) {
        self.widget.set_visible(is_visible);
        // Not insensitive, because the focus would go elsewhere.
        self.user_name.set_editable(!is_checking);
        self.password.set_editable(!is_checking);
        self.buttons.set_sensitive(!is_checking);
        if !is_visible {
            self.password.set_text("");
        }
    }

    fn update_button(&self) {
        let has_name = !self.user_name.is_visible() || !self.user_name.text().is_empty();
        let has_password = !self.password.text().is_empty();
        self.connect.set_sensitive(has_name && has_password);
    }
}

impl VcConsolePage {
    pub(super) fn set_up_login(&self) {
        let imp = self.imp();
        let form = &imp.login;
        imp.login_place.set_child(Some(&form.widget));
        for row in [form.user_name.upcast_ref(), form.password.upcast_ref()] {
            let row: &adw::EntryRow = row;
            row.connect_changed(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.imp().login.update_button()
            ));
            row.connect_entry_activated(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| {
                    let button = &page.imp().login.connect;
                    if button.is_sensitive() {
                        button.emit_clicked();
                    }
                }
            ));
        }
        form.update_button();
        form.connect.connect_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.login_step("connect").run(|| page.log_in())
        ));
        form.cancel.connect_clicked(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.login_step("cancel").run(|| page.cancel_login())
        ));
    }

    /// Never with what the user entered.
    fn login_step(&self, answer: &str) -> Step {
        let step = Step::new("console.password", N_("Enter the password of the screen"));
        step.vm(self.vm()).answer(answer)
    }

    fn log_in(&self) {
        let form = &self.imp().login;
        let has_name = form.user_name.is_visible();
        self.vm().set_console_login(Some(ConsoleLogin {
            user_name: has_name.then(|| form.user_name.text().into()),
            password: Secret::new(form.password.text()),
        }));
        form.password.set_text("");
        self.open();
        form.progress.set(Progress::Answered);
        self.update_cover();
    }

    /// Leaves the banner with the button to connect again.
    fn cancel_login(&self) {
        let imp = self.imp();
        imp.login.progress.set(Progress::Cancelled);
        imp.is_lost.set(true);
        self.update_cover();
        self.update_banner();
    }

    /// The display did not take what it got, if it got anything.
    pub(super) fn password_needed(&self, user_name: bool) {
        let form = &self.imp().login;
        let vm = self.vm();
        // One from before can be old, which is not a mistake of the user.
        let is_wrong = form.progress.replace(Progress::Open) == Progress::Answered;
        tracing::info!(
            vm = vm.with(|vm| vm.name.clone()),
            is_wrong,
            "the screen needs a password"
        );
        vm.set_console_login(None);
        form.user_name.set_visible(user_name);
        form.error.set_visible(is_wrong);
        form.error.set_label(&if user_name {
            gettext("The user name or the password is wrong. Try again.")
        } else {
            gettext("The password is wrong. Try again.")
        });
        form.update_button();
    }

    /// Whether the answer is on its way to the display.
    pub(super) fn is_checking_login(&self) -> bool {
        let imp = self.imp();
        imp.login.progress.get() == Progress::Answered
            && (imp.is_opening.get() || self.screen().state() == ConsoleState::Connecting)
    }

    pub(super) fn login_cover(&self) -> Option<Cover> {
        let imp = self.imp();
        let is_asking = matches!(self.screen().state(), ConsoleState::NeedsPassword { .. })
            && !imp.is_opening.get()
            && imp.login.progress.get() != Progress::Cancelled;
        // It stays for a moment, because it comes back if the answer is wrong.
        if !is_asking && (!self.is_checking_login() || imp.is_slow.get()) {
            return None;
        }
        let with_user = imp.login.user_name.is_visible();
        Some(Cover {
            is_dim: true,
            title: gettext("Password Needed"),
            text: if with_user {
                gettext("The host wants to know who you are before it shows the screen.")
            } else {
                gettext(
                    "The screen of this virtual machine has a password. You can change it in the settings, under Display.",
                )
            },
            has_settings: !with_user,
            has_login: true,
            ..Cover::default()
        })
    }

    /// The user can type the password right away, and then into the VM.
    pub(super) fn move_login_focus(&self, old: &ConsoleState) {
        let imp = self.imp();
        let form = &imp.login;
        let Some(root) = self.root().filter(|_| self.is_mapped()) else {
            return;
        };
        match self.screen().state() {
            ConsoleState::NeedsPassword { user_name } => {
                // Not away from a text, a menu or a dialog that is in use.
                let is_busy = root.focus().is_some_and(|focus| {
                    !focus.is_ancestor(self)
                        && (focus.is::<gtk::Editable>()
                            || focus.ancestor(gtk::Popover::static_type()).is_some()
                            || focus.ancestor(adw::Dialog::static_type()).is_some())
                });
                if is_busy {
                    return;
                }
                if user_name && form.user_name.text().is_empty() {
                    form.user_name.grab_focus();
                } else {
                    form.password.grab_focus();
                }
            }
            ConsoleState::Connected
                if *old == ConsoleState::Connecting
                    && form.progress.replace(Progress::Open) == Progress::Answered
                    && root.focus().is_none_or(|focus| focus.is_ancestor(self)) =>
            {
                self.screen().grab_focus();
            }
            _ => {}
        }
    }
}
