// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pages for what libvirt has besides VMs: virtual networks and storage.

mod network_changes;
mod network_dialogs;
mod network_editor;
mod network_form;
mod networks;
mod storage;
mod storage_dialogs;
mod table;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::{BoxFuture, VcError, VmId};
use virtual_commando_libvirt::{DomainState, LibvirtConnection};
use virtual_commando_xml::{DomainDef, NicSource};

use crate::errors;
use crate::library::{ConnectionState, VcConnection, VcVm, items, watch};
use crate::logging::steps::{self, Step};
use crate::widgets::VcXmlView;

pub use networks::VcNetworksPage;
pub use storage::VcStoragePage;

/// Asks libvirt for something. It starts at once.
fn call<T: Send + 'static>(
    connection: &VcConnection,
    call: impl FnOnce(&LibvirtConnection) -> BoxFuture<'static, Result<T, VcError>>,
) -> BoxFuture<'static, Result<T, VcError>> {
    let provider = connection.provider();
    let libvirt = provider
        .as_ref()
        .and_then(|provider| provider.as_any().downcast_ref::<LibvirtConnection>());
    match libvirt {
        Some(libvirt) => call(libvirt),
        None => Box::pin(std::future::ready(Err(VcError::connection_lost()))),
    }
}

/// Whether the files of the host are those of this computer.
fn is_local(connection: &VcConnection) -> bool {
    connection.uri().contains(":///")
}

fn toast(widget: &impl IsA<gtk::Widget>, text: &str) {
    let _ = widget.activate_action("win.toast", Some(&text.to_variant()));
}

/// The definitions of a VM that count: for the next start, and while it runs.
fn definitions<T>(vm: &VcVm, read: impl Fn(&DomainDef) -> T) -> (Option<T>, Option<T>) {
    vm.with(|vm| {
        let state = vm.data.get::<DomainState>();
        let stored = state.and_then(|state| state.inactive.as_ref());
        let live = state.and_then(|state| state.live.as_ref());
        (stored.map(&read), live.map(&read))
    })
}

fn vms(connection: &VcConnection) -> Vec<VcVm> {
    let mut vms: Vec<VcVm> = items(connection.vms());
    vms.sort_by_cached_key(|vm| vm.display_name().to_lowercase());
    vms
}

/// The VMs with a card in a network, and whether they run with it now.
fn vms_on(connection: &VcConnection, network: &str) -> Vec<(VcVm, bool)> {
    let is_on = |domain: &DomainDef| {
        domain
            .interfaces()
            .any(|card| card.source() == NicSource::Network(network.into()))
    };
    let mut found = Vec::new();
    for vm in vms(connection) {
        let (stored, live) = definitions(&vm, is_on);
        let runs = live == Some(true) && vm.with(|vm| vm.state.is_active());
        if runs || stored == Some(true) {
            found.push((vm, runs));
        }
    }
    found
}

/// The MAC addresses of the network cards, in lower case, and whose they are.
fn cards(connection: &VcConnection, network: Option<&str>) -> Vec<(String, VcVm)> {
    let mut found: Vec<(String, VcVm)> = Vec::new();
    for vm in vms(connection) {
        let read = |domain: &DomainDef| -> Vec<String> {
            let cards = domain.interfaces().filter(|card| {
                network.is_none_or(|name| card.source() == NicSource::Network(name.into()))
            });
            cards
                .filter_map(|card| card.mac().map(str::to_lowercase))
                .collect()
        };
        let (stored, live) = definitions(&vm, read);
        for mac in stored.into_iter().chain(live).flatten() {
            if !found.iter().any(|(other, _)| *other == mac) {
                found.push((mac, vm.clone()));
            }
        }
    }
    found
}

fn vms_by_card(connection: &VcConnection) -> HashMap<String, VcVm> {
    cards(connection, None).into_iter().collect()
}

/// Such as “web” and “mail”, for a sentence. Longer lists end with a number.
fn names(vms: &[VcVm]) -> String {
    let quoted: Vec<_> = vms
        .iter()
        .map(|vm| format!("“{}”", vm.display_name()))
        .collect();
    match quoted.as_slice() {
        [one] => one.clone(),
        [one, two] => gettext("{one} and {two}")
            .replace("{one}", one)
            .replace("{two}", two),
        [one, two, others @ ..] if !others.is_empty() => {
            let count = others.len();
            let text = gettextrs::ngettext(
                "{names} and {n} other VM",
                "{names} and {n} other VMs",
                u32::try_from(count).unwrap_or(u32::MAX),
            );
            text.replace("{names}", &format!("{one}, {two}"))
                .replace("{n}", &count.to_string())
        }
        _ => String::new(),
    }
}

fn find_vms(connection: &VcConnection, ids: &[VmId]) -> Vec<VcVm> {
    ids.iter().filter_map(|id| connection.vm(id)).collect()
}

/// What a page shows around its content while there is none.
struct Frame {
    root: gtk::Box,
    stack: gtk::Stack,
    failed: adw::StatusPage,
}

impl Frame {
    fn new(connection: &VcConnection, content: &gtk::Widget, empty: &adw::StatusPage) -> Self {
        let banner = adw::Banner::builder()
            .button_label(gettext("Reconnect"))
            .use_markup(false)
            .build();
        banner.connect_button_clicked(glib::clone!(
            #[strong]
            connection,
            move |_| connection.open()
        ));
        let failed = adw::StatusPage::builder()
            .icon_name("dialog-warning-symbolic")
            .build();
        let stack = gtk::Stack::builder().vexpand(true).build();
        stack.add_named(&adw::Spinner::new(), Some("loading"));
        stack.add_named(empty, Some("empty"));
        stack.add_named(&failed, Some("failed"));
        stack.add_named(content, Some("content"));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&banner);
        root.append(&stack);
        let update = glib::clone!(
            #[weak]
            connection,
            #[weak]
            stack,
            move |banner: &adw::Banner| {
                let is_open = connection.state() == ConnectionState::Connected;
                if !is_open {
                    banner.set_title(&connection.banner_text());
                }
                banner.set_revealed(!is_open);
                // Nothing can change there now.
                stack.set_sensitive(is_open);
            }
        );
        update(&banner);
        watch(connection, "changed", &banner, update);
        Self {
            root,
            stack,
            failed,
        }
    }

    /// After reading the list of the page. `count` is how long it is.
    fn show(&self, title: &str, result: &Result<usize, VcError>) {
        let name = match result {
            Ok(0) => "empty",
            Ok(_) => "content",
            // What was there before is still better.
            Err(_) if self.stack.visible_child_name().as_deref() == Some("content") => return,
            Err(error) => {
                self.failed.set_title(title);
                let text = glib::markup_escape_text(error.summary());
                self.failed.set_description(Some(&text));
                "failed"
            }
        };
        self.stack.set_visible_child_name(name);
    }
}

/// Puts the children of `columns` below each other while `content` is not wider
/// than `width`.
fn stack_when_narrow(
    content: &impl IsA<gtk::Widget>,
    columns: &gtk::Box,
    width: u32,
) -> adw::BreakpointBin {
    let bin = adw::BreakpointBin::builder()
        .width_request(300)
        .height_request(200)
        .child(content)
        .build();
    let condition = adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        width.into(),
        adw::LengthUnit::Sp,
    );
    let breakpoint = adw::Breakpoint::new(condition);
    breakpoint.add_setter(
        columns,
        "orientation",
        Some(&gtk::Orientation::Vertical.to_value()),
    );
    bin.add_breakpoint(breakpoint);
    bin
}

/// The button at the start of the header bar.
fn add_button(label: &str, react: impl Fn() + 'static) -> gtk::Button {
    let content = adw::ButtonContent::builder()
        .icon_name("list-add-symbolic")
        .label(label)
        .use_underline(true)
        .can_shrink(true)
        .build();
    let button = gtk::Button::builder().child(&content).build();
    button.connect_clicked(move |_| react());
    button
}

fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["heading"])
        .build()
}

/// A question before something that others can notice. `react` runs as part of
/// the answer's step.
fn confirm(
    parent: &impl IsA<gtk::Widget>,
    step: Step,
    heading: &str,
    body: &str,
    action: &str,
    react: impl Fn() + 'static,
) {
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("yes", action);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
    steps::on_answer(&dialog, step, move |answer| {
        if answer == "yes" {
            react();
        }
    });
    dialog.present(Some(parent));
}

/// Tells why something is not possible, without an error.
fn refuse(parent: &impl IsA<gtk::Widget>, heading: &str, body: &str) {
    tracing::info!(heading, "refused");
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .close_response("close")
        .default_response("close")
        .build();
    dialog.add_response("close", &gettext("_Close"));
    dialog.present(Some(parent));
}

/// A small dialog with a form and a button that does it. What reacts to its
/// widgets may hold them, because it goes away when the dialog closes.
#[derive(Clone)]
struct FormDialog {
    dialog: adw::Dialog,
    accept: gtk::Button,
    page: adw::PreferencesPage,
    is_working: Rc<Cell<bool>>,
    is_valid: Rc<Cell<bool>>,
    handlers: Rc<RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>>,
}

impl FormDialog {
    fn new(title: &str, action: &str) -> Self {
        let cancel = gtk::Button::with_mnemonic(&gettext("_Cancel"));
        let accept = gtk::Button::with_mnemonic(action);
        accept.add_css_class("suggested-action");
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel);
        header.pack_end(&accept);
        let page = adw::PreferencesPage::new();
        let content = adw::ToolbarView::builder().content(&page).build();
        content.add_top_bar(&header);
        let dialog = adw::Dialog::builder()
            .title(title)
            .content_width(480)
            .child(&content)
            .default_widget(&accept)
            .build();
        cancel.connect_clicked(glib::clone!(
            #[weak]
            dialog,
            move |_| {
                dialog.close();
            }
        ));
        let handlers: Rc<RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>> = Rc::default();
        let all = Rc::clone(&handlers);
        dialog.connect_closed(move |_| {
            for (object, handler) in all.take() {
                object.disconnect(handler);
            }
        });
        Self {
            dialog,
            accept,
            page,
            is_working: Rc::default(),
            is_valid: Rc::new(Cell::new(true)),
            handlers,
        }
    }

    fn add_group(&self, title: &str, rows: &[&gtk::Widget]) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder().title(title).build();
        for row in rows {
            group.add(*row);
        }
        self.page.add(&group);
        group
    }

    /// Ends `handler` with the dialog.
    fn keep(&self, object: &impl IsA<glib::Object>, handler: glib::SignalHandlerId) {
        let object = object.clone().upcast();
        self.handlers.borrow_mut().push((object, handler));
    }

    /// Runs `check` now, and whenever one of the rows changes. It returns
    /// whether everything is right.
    fn check(&self, rows: &[&CheckedRow], check: impl Fn() -> bool + 'static) {
        self.set_valid(check());
        let check = Rc::new(check);
        for row in rows {
            let (form, check) = (self.clone(), Rc::clone(&check));
            let handler = row.row.connect_changed(move |_| form.set_valid(check()));
            self.keep(&row.row, handler);
        }
    }

    fn set_valid(&self, is_valid: bool) {
        self.is_valid.set(is_valid);
        self.update();
    }

    fn update(&self) {
        self.accept
            .set_sensitive(self.is_valid.get() && !self.is_working.get());
        self.page.set_sensitive(!self.is_working.get());
    }

    /// Runs `work` when the user accepts, and closes the dialog if it worked.
    fn connect_accept<F>(
        &self,
        failed: &str,
        step: impl Fn() -> Step + 'static,
        work: impl Fn() -> F + 'static,
    ) where
        F: Future<Output = Result<(), VcError>> + 'static,
    {
        let (form, failed) = (self.clone(), failed.to_owned());
        let handler = self.accept.connect_clicked(move |_| {
            let (form, failed) = (form.clone(), failed.clone());
            step().run(|| {
                form.is_working.set(true);
                form.update();
                let work = work();
                steps::spawn(async move {
                    let result = work.await;
                    form.is_working.set(false);
                    form.update();
                    match result {
                        Ok(()) => {
                            form.dialog.close();
                        }
                        Err(error) => errors::show_with_heading(&form.dialog, &failed, &error),
                    }
                });
            });
        });
        self.keep(&self.accept, handler);
    }

    /// Shows it with the cursor in `row`.
    fn present(&self, parent: &impl IsA<gtk::Widget>, row: &impl IsA<gtk::Widget>) {
        self.dialog.set_focus(Some(row));
        self.dialog.present(Some(parent));
    }
}

/// A row for a text that is checked while the user types. `check` says what is
/// wrong with it.
#[derive(Clone)]
struct CheckedRow {
    row: adw::EntryRow,
    icon: gtk::Image,
}

impl CheckedRow {
    fn new(title: &str) -> Self {
        let row = adw::EntryRow::builder().title(title).build();
        let icon = gtk::Image::builder()
            .icon_name("dialog-warning-symbolic")
            .visible(false)
            .css_classes(["error"])
            .build();
        row.add_suffix(&icon);
        Self { row, icon }
    }

    fn text(&self) -> String {
        self.row.text().trim().to_owned()
    }

    /// Returns whether everything is right.
    fn show_problem(&self, problem: Option<&str>) -> bool {
        self.icon.set_visible(problem.is_some());
        self.icon.set_tooltip_text(problem);
        let text = problem.unwrap_or_default();
        self.row
            .upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Description(text)]);
        if problem.is_some() {
            self.row.add_css_class("error");
        } else {
            self.row.remove_css_class("error");
        }
        problem.is_none()
    }
}

/// A row with a value that cannot be changed here, but copied. It is grey.
fn read_only_row(title: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(value)
        .subtitle_selectable(true)
        .css_classes(["property", "read-only"])
        .build()
}

/// Shows the XML of something that has no form for it.
fn show_xml(parent: &impl IsA<gtk::Widget>, title: &str, xml: &str) {
    let view = VcXmlView::new_read_only(xml);
    let content = adw::ToolbarView::builder().content(&view).build();
    content.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(720)
        .content_height(560)
        .child(&content)
        .build();
    dialog.present(Some(parent));
}

/// What is wrong with the name of a new network or pool.
fn name_problem(name: &str, taken: &[String]) -> Option<String> {
    if name.is_empty() {
        Some(gettext("This cannot be empty"))
    } else if name.contains('/') || name.starts_with('.') || name.contains(char::is_control) {
        Some(gettext("libvirt does not allow this name"))
    } else if taken.iter().any(|other| other == name) {
        Some(gettext("This name is already in use"))
    } else {
        None
    }
}

/// `start`, or that with the first number that is free.
fn free_name(start: &str, is_taken: impl Fn(&str) -> bool) -> String {
    if !is_taken(start) {
        return start.to_owned();
    }
    (2..)
        .map(|number| format!("{start}-{number}"))
        .find(|name| !is_taken(name))
        .expect("there are enough numbers")
}
