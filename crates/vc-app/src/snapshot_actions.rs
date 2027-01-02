// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Takes snapshots of a VM, goes back to them and deletes them (doc 03, section
//! 3.5).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;
use virtual_commando_core::{
    ErrorKind, NewSnapshot, Snapshot, SnapshotChoices, SnapshotKind, VcError, can_delete_alone,
};

use crate::detached::Place;
use crate::library::{Deletion, Status, VcVm, Work, below};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;
use crate::vm_actions::is_ready;
use crate::widgets::VcXmlView;
use crate::{errors, settings};

/// A picture is not worth waiting longer.
const LONGEST_SCREENSHOT: Duration = Duration::from_secs(3);
/// How long the user can take back a deletion, in seconds.
const UNDO_TIME: u32 = 5;
/// If the toast with the button for that never shows, such as behind others.
const LONGEST_UNDO: Duration = Duration::from_secs(30);

pub fn has_snapshots(vm: &VcVm) -> bool {
    vm.connection()
        .is_some_and(|connection| connection.capabilities().snapshots.is_some())
}

/// The memory of a suspended VM is in another file, so its disks alone are of
/// no use.
pub fn can_take(vm: &VcVm) -> bool {
    is_ready(vm) && has_snapshots(vm) && vm.status() != Status::Suspended
}

pub fn can_revert(vm: &VcVm) -> bool {
    is_ready(vm) && has_snapshots(vm)
}

/// Every step about a snapshot has its title as the target, so that a report
/// can hide it.
fn step(action: &'static str, title: &'static str, vm: &VcVm, snapshot: &str) -> Step {
    Step::new(action, title).vm(vm).target(snapshot)
}

// Taking one

/// What is wrong with the name that the user chose.
fn name_problem(name: &str, taken: &[Snapshot]) -> Option<String> {
    let is_taken = taken.iter().any(|snapshot| snapshot.title == name);
    is_taken.then(|| gettext("There already is a snapshot with this name"))
}

/// The first name that is free.
fn free_name(taken: &[Snapshot], name: impl Fn(usize) -> String) -> String {
    (1..)
        .map(name)
        .find(|name| !taken.iter().any(|snapshot| snapshot.title == *name))
        .expect("there are enough numbers")
}

async fn read_choices(vm: &VcVm) -> Result<SnapshotChoices, VcError> {
    let provider = vm.connection().and_then(|connection| connection.provider());
    let provider = provider.ok_or_else(VcError::connection_lost)?;
    let operations = provider.snapshots().ok_or_else(VcError::unsupported)?;
    operations.choices(&vm.id()).await
}

/// What the dialog has for the kind and the memory.
#[derive(Clone)]
struct Options {
    kind: adw::ComboRow,
    memory: adw::SwitchRow,
    choices: Rc<SnapshotChoices>,
}

/// Those that are possible, with the best one first.
fn kinds(choices: &SnapshotChoices) -> impl Iterator<Item = SnapshotKind> {
    let kinds = [SnapshotKind::External, SnapshotKind::Internal].into_iter();
    kinds.filter(|kind| choices.why_not(*kind).is_none())
}

impl Options {
    fn new(choices: SnapshotChoices, is_on: bool) -> Self {
        // A single one cannot be changed, but its reason can still be read.
        let names = kinds(&choices).map(|kind| match kind {
            SnapshotKind::External => gettext("External"),
            SnapshotKind::Internal => gettext("Internal"),
        });
        let names: Vec<_> = names.collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let options = Self {
            kind: adw::ComboRow::builder()
                .title(gettext("Type"))
                .model(&gtk::StringList::new(&names))
                .subtitle_lines(0)
                .build(),
            memory: adw::SwitchRow::builder()
                .title(gettext("Save the Memory"))
                .active(true)
                .visible(is_on)
                .subtitle_lines(0)
                .build(),
            choices: Rc::new(choices),
        };
        options.update();
        // Weak, because the rows would keep themselves alive.
        let (memory, choices) = (options.memory.downgrade(), Rc::clone(&options.choices));
        options.kind.connect_selected_notify(move |kind| {
            if let Some(memory) = memory.upgrade() {
                let (kind, choices) = (kind.clone(), Rc::clone(&choices));
                let options = Self {
                    kind,
                    memory,
                    choices,
                };
                options.update();
            }
        });
        let (kind, choices) = (options.kind.downgrade(), Rc::clone(&options.choices));
        options.memory.connect_active_notify(move |memory| {
            if let Some(kind) = kind.upgrade() {
                let (memory, choices) = (memory.clone(), Rc::clone(&choices));
                let options = Self {
                    kind,
                    memory,
                    choices,
                };
                options.update();
            }
        });
        options
    }

    fn kind(&self) -> SnapshotKind {
        let index = self.kind.selected() as usize;
        kinds(&self.choices).nth(index).unwrap_or_default()
    }

    fn update(&self) {
        let is_internal = self.kind() == SnapshotKind::Internal;
        let about = if is_internal {
            gettext("Kept inside the disk images.")
        } else {
            gettext("Kept in new files next to the disk images.")
        };
        self.kind.set_subtitle(&about);
        if is_internal {
            self.memory.set_active(true);
        }
        self.memory.set_sensitive(!is_internal);
        self.memory.set_subtitle(&if is_internal {
            gettext("Internal snapshots of a running virtual machine always have it.")
        } else if self.memory.is_active() {
            gettext("It goes on right from here later. It stops while the memory is saved.")
        } else {
            gettext("Faster, but it is off after going back, and starts as after a power cut.")
        });
    }
}

/// Asks what to call it, and what goes in there.
pub fn ask_to_take(view: &VcMainView, vm: &VcVm) {
    let (place, vm) = (Place::new(view), vm.clone());
    steps::spawn(async move {
        // What is as good as gone must not limit the choice.
        finish_deletion(&place, &vm).await;
        let choices = read_choices(&vm).await;
        let Some(view) = place.view(&vm) else { return };
        let why_not = match choices {
            Ok(choices) if choices.preferred().is_some() => {
                return show_take_dialog(&view, &vm, choices);
            }
            Ok(choices) => VcError::new(
                ErrorKind::InvalidState,
                [choices.no_external, choices.no_internal]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            Err(error) => error,
        };
        let heading = gettext("Could Not Take a Snapshot of “{vm}”");
        show_error(&place, &vm, &heading, "", &why_not);
    });
}

fn show_take_dialog(view: &VcMainView, vm: &VcVm, choices: SnapshotChoices) {
    let is_on = vm.with(|vm| vm.state.is_active());
    let body = if is_on {
        gettext("Saves the state that “{vm}” is in now, so that you can go back to it later.")
    } else {
        gettext("Saves the disks of “{vm}”, so that you can go back to them later.")
    };
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Take Snapshot"))
        .body(body.replace("{vm}", &vm.display_name()))
        .close_response("cancel")
        .default_response("take")
        .prefer_wide_layout(true)
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("take", &gettext("_Take Snapshot"));
    dialog.set_response_appearance("take", adw::ResponseAppearance::Suggested);

    let taken = vm.snapshots().unwrap_or_default();
    let count = taken.len();
    let text = free_name(&taken, |number| {
        gettext("Snapshot {n}").replace("{n}", &(count + number).to_string())
    });
    let name = adw::EntryRow::builder()
        .title(gettext("Name"))
        .text(text)
        .activates_default(true)
        .build();
    let description = adw::EntryRow::builder()
        .title(gettext("Description (Optional)"))
        .activates_default(true)
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    list.append(&name);
    list.append(&description);
    let why_one = choices.no_external.clone().or(choices.no_internal.clone());
    let why_one = gtk::Label::builder()
        .visible(why_one.is_some())
        .label(why_one.unwrap_or_default())
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dimmed", "caption"])
        .build();
    let options = Options::new(choices, is_on);
    list.append(&options.kind);
    list.append(&options.memory);
    let problem = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["error", "caption"])
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    content.append(&list);
    content.append(&problem);
    content.append(&why_one);
    dialog.set_extra_child(Some(&content));
    AdwDialogExt::set_focus(&dialog, Some(&name));
    name.connect_changed(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        problem,
        move |name| {
            let text = name.text();
            let found = name_problem(text.trim(), &taken);
            problem.set_label(found.as_deref().unwrap_or_default());
            problem.set_visible(found.is_some());
            if found.is_some() {
                name.add_css_class("error");
            } else {
                name.remove_css_class("error");
            }
            dialog.set_response_enabled("take", found.is_none() && !text.trim().is_empty());
        }
    ));

    let runs = vm.runs();
    let answers = glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        move |answer: &str| {
            if answer != "take" {
                return;
            }
            let text = description.text();
            let new = NewSnapshot {
                title: name.text().trim().into(),
                description: Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
                kind: options.kind(),
                with_memory: options.memory.is_active(),
            };
            step("snapshot.take", N_("Take a snapshot"), &vm, &new.title).run(|| {
                if can_take(&vm) && vm.runs() == runs {
                    steps::spawn(take(Place::new(&view), vm.clone(), new));
                } else {
                    view.show_toast(
                        &gettext("“{vm}” has changed meanwhile. Try again.")
                            .replace("{vm}", &vm.display_name()),
                    );
                }
            });
        }
    );
    let question = Step::new("vm.take-snapshot", N_("Question: name of the snapshot?"));
    steps::on_answer(&dialog, question.vm(vm), answers);
    dialog.present(Some(view));
}

fn show_error(place: &Place, vm: &VcVm, heading: &str, name: &str, error: &VcError) {
    if let Some(view) = place.view(vm) {
        let heading = heading.replace("{name}", name);
        let heading = heading.replace("{vm}", &vm.display_name());
        errors::show_for_vm(&view, vm, &heading, error);
    }
}

/// Returns whether it worked.
pub async fn take(place: Place, vm: VcVm, new: NewSnapshot) -> bool {
    finish_deletion(&place, &vm).await;
    let provider = vm.connection().and_then(|connection| connection.provider());
    let Some(provider) = provider else {
        return false;
    };
    let busy = vm.mark_busy_with(Work::Snapshot, gettext("Taking a snapshot…"));
    let picture = if vm.with(|vm| vm.state.is_active()) {
        let screenshot = glib::future_with_timeout(LONGEST_SCREENSHOT, vm.take_screenshot());
        screenshot.await.ok().flatten()
    } else {
        None
    };
    let title = new.title.clone();
    let result = match provider.snapshots() {
        Some(operations) => operations.take(&vm.id(), new).await,
        None => Err(VcError::unsupported()),
    };
    vm.read_snapshots_now().await;
    drop(busy);
    let name = match result {
        Ok(name) => name,
        Err(error) => {
            let heading = gettext("Could Not Take a Snapshot of “{vm}”");
            show_error(&place, &vm, &heading, &title, &error);
            return false;
        }
    };
    let snapshots = vm.snapshots().unwrap_or_default();
    let snapshot = snapshots.iter().find(|snapshot| snapshot.name == name);
    if let (Some(snapshot), Some((_, small))) = (snapshot, picture) {
        vm.keep_snapshot_picture(snapshot, &small);
        // Who shows it already has looked for a picture.
        vm.emit_by_name::<()>("snapshots-changed", &[]);
    }
    let text = |text: String| {
        let text = text.replace("{name}", &title);
        text.replace("{vm}", &vm.display_name())
    };
    if let Some(connection) = vm.connection() {
        let news = text(gettext("Snapshot “{name}” taken on {vm}"));
        connection.log("camera-photo-symbolic", &news);
    }
    if let Some(view) = place.view(&vm) {
        view.show_toast(&text(gettext("Snapshot “{name}” taken")));
    }
    true
}

// Going back to one

/// For the button in the header bar.
pub fn ask_to_revert_to_current(view: &VcMainView, vm: &VcVm) {
    if let Some(snapshot) = vm.current_snapshot() {
        ask_to_revert(view, vm, &snapshot);
    }
}

pub fn ask_to_revert(view: &VcMainView, vm: &VcVm, snapshot: &Snapshot) {
    let (snapshot, title) = (snapshot.clone(), snapshot.title.clone());
    if !settings::app().boolean("ask-revert-snapshot") {
        return step("snapshot.revert", N_("Revert to a snapshot"), vm, &title).run(|| {
            steps::spawn(revert(Place::new(view), vm.clone(), snapshot));
        });
    }
    let can_take = can_take(vm);
    let (heading, body) = if can_take {
        (
            gettext("Take a Snapshot of the Current State First?"),
            gettext(
                "“{vm}” goes back to “{name}”. Everything that changed after its last snapshot is lost, unless you take one now.",
            ),
        )
    } else {
        (
            gettext("Revert to “{name}”?"),
            gettext(
                "“{vm}” goes back to that snapshot, and its suspended state is lost. To keep that, resume it and take a snapshot first.",
            ),
        )
    };
    let text = |text: String| {
        let text = text.replace("{name}", &title);
        text.replace("{vm}", &vm.display_name())
    };
    let dont_ask = gtk::CheckButton::builder()
        .label(gettext("Don't _ask again"))
        .use_underline(true)
        .halign(gtk::Align::Center)
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading(text(heading))
        .body(text(body))
        .extra_child(&dont_ask)
        .close_response("cancel")
        .default_response("cancel")
        .prefer_wide_layout(true)
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("revert", &gettext("Revert _Without Saving"));
    dialog.set_response_appearance("revert", adw::ResponseAppearance::Destructive);
    if can_take {
        dialog.add_response("take", &gettext("_Snapshot and Revert"));
        dialog.set_response_appearance("take", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("take"));
    }
    let runs = vm.runs();
    let answers = glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        #[strong]
        title,
        move |answer: &str| {
            if answer == "cancel" {
                return;
            }
            if dont_ask.is_active()
                && let Err(error) = settings::app().set_boolean("ask-revert-snapshot", false)
            {
                tracing::warn!("could not save a setting: {error}");
            }
            if !can_revert(&vm) || vm.runs() != runs {
                return view.show_toast(
                    &gettext("“{vm}” has changed meanwhile. Try again.")
                        .replace("{vm}", &vm.display_name()),
                );
            }
            let (place, vm) = (Place::new(&view), vm.clone());
            let snapshot = snapshot.clone();
            if answer != "take" {
                steps::spawn(revert(place, vm, snapshot));
                return;
            }
            let all = vm.snapshots().unwrap_or_default();
            let new = free_name(&all, |number| {
                let text = gettext("Before reverting to {name}").replace("{name}", &title);
                match number {
                    1 => text,
                    _ => format!("{text} ({number})"),
                }
            });
            tracing::info!("taking a snapshot first");
            steps::spawn(async move {
                finish_deletion(&place, &vm).await;
                let choices = read_choices(&vm).await.unwrap_or_default();
                let new = NewSnapshot {
                    title: new,
                    description: None,
                    kind: choices.preferred().unwrap_or_default(),
                    with_memory: true,
                };
                if take(place.clone(), vm.clone(), new).await {
                    revert(place, vm, snapshot).await;
                }
            });
        }
    );
    let question = step(
        "snapshot.revert",
        N_("Question: revert to a snapshot?"),
        vm,
        &title,
    );
    steps::on_answer(&dialog, question, answers);
    dialog.present(Some(view));
}

/// Returns whether it worked.
pub async fn revert(place: Place, vm: VcVm, snapshot: Snapshot) -> bool {
    let title = snapshot.title;
    finish_deletion(&place, &vm).await;
    let provider = vm.connection().and_then(|connection| connection.provider());
    let Some(provider) = provider else {
        return false;
    };
    let busy = vm.mark_busy_with(Work::Snapshot, gettext("Reverting…"));
    let result = match provider.snapshots() {
        Some(operations) => operations.revert(&vm.id(), &snapshot.name).await,
        None => Err(VcError::unsupported()),
    };
    vm.read_snapshots_now().await;
    drop(busy);
    if let Err(error) = result {
        let heading = gettext("Could Not Revert to “{name}”");
        show_error(&place, &vm, &heading, &title, &error);
        return false;
    }
    // Nobody has to wait for what the guest was asked before.
    vm.next_request();
    let text = |text: String| {
        let text = text.replace("{name}", &title);
        text.replace("{vm}", &vm.display_name())
    };
    if let Some(connection) = vm.connection() {
        let news = text(gettext("{vm} went back to snapshot “{name}”"));
        connection.log("edit-undo-symbolic", &news);
    }
    if let Some(view) = place.view(&vm) {
        view.show_toast(&text(gettext("“{vm}” is back at “{name}”")));
    }
    true
}

// Deleting

/// Only asks if others are based on it. Either way, the user can take it back
/// for a moment.
pub fn ask_to_delete(view: &VcMainView, vm: &VcVm, snapshot: &Snapshot) {
    let (snapshot, title) = (snapshot.clone(), snapshot.title.clone());
    let all = vm.snapshots().unwrap_or_default();
    let count = below(&all, &snapshot.name).len() as u32;
    if count == 0 {
        return step("snapshot.delete", N_("Delete a snapshot"), vm, &title)
            .run(|| delete(view, vm, &snapshot, false));
    }
    let can_go_alone = can_delete_alone(&all, &snapshot.name);
    let body = if can_go_alone {
        ngettext(
            "{n} snapshot is based on it. It can stay, or go too. The virtual machine itself does not change.",
            "{n} snapshots are based on it. They can stay, or go too. The virtual machine itself does not change.",
            count,
        )
    } else {
        ngettext(
            "{n} snapshot needs its files, and has to go too. The virtual machine itself does not change.",
            "{n} snapshots need its files, and have to go too. The virtual machine itself does not change.",
            count,
        )
    };
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Delete Snapshot “{name}”?").replace("{name}", &title))
        .body(body.replace("{n}", &count.to_string()))
        .close_response("cancel")
        .default_response("cancel")
        .prefer_wide_layout(true)
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response(
        "all",
        &gettext("Delete _All {n}").replace("{n}", &(count + 1).to_string()),
    );
    dialog.set_response_appearance("all", adw::ResponseAppearance::Destructive);
    if can_go_alone {
        dialog.add_response("one", &gettext("Delete Only _This One"));
        dialog.set_response_appearance("one", adw::ResponseAppearance::Destructive);
    }
    let answers = glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        move |answer: &str| {
            if answer != "cancel" {
                delete(&view, &vm, &snapshot, answer == "all");
            }
        }
    );
    let question = step(
        "snapshot.delete",
        N_("Question: delete a snapshot?"),
        vm,
        &title,
    );
    steps::on_answer(&dialog, question, answers);
    dialog.present(Some(view));
}

/// Hides it, and deletes it when the toast is gone.
pub fn delete(view: &VcMainView, vm: &VcVm, snapshot: &Snapshot, with_children: bool) {
    let place = Place::new(view);
    let deletion = Deletion {
        name: snapshot.name.clone(),
        title: snapshot.title.clone(),
        with_children,
    };
    let previous = vm.hidden_snapshots();
    let (waiting, old) = (vm.clone(), place.clone());
    vm.hide_snapshots(Some(deletion.clone()));
    if let Some(previous) = previous {
        // There is only one to take back.
        steps::spawn(async move { delete_now(&old, &waiting, previous).await });
    }

    let text = gettext("Snapshot “{name}” deleted").replace("{name}", &snapshot.title);
    let toast = adw::Toast::builder()
        .title(text)
        .use_markup(false)
        .button_label(gettext("_Undo"))
        .timeout(UNDO_TIME)
        .build();
    let is_decided = Rc::new(Cell::new(false));
    toast.connect_button_clicked(glib::clone!(
        #[strong]
        vm,
        #[strong]
        deletion,
        #[strong]
        is_decided,
        move |_| {
            is_decided.set(true);
            let undo = N_("Keep the snapshot after all");
            step("snapshot.undo-delete", undo, &vm, &deletion.title).run(|| {
                if vm.hidden_snapshots().as_ref() == Some(&deletion) {
                    vm.hide_snapshots(None);
                }
            });
        }
    ));
    let span = tracing::Span::current();
    let go = Rc::new(glib::clone!(
        #[strong]
        vm,
        move || {
            // Something else may have needed it to be gone already.
            if !is_decided.replace(true) && vm.hidden_snapshots().as_ref() == Some(&deletion) {
                let (place, vm) = (place.clone(), vm.clone());
                let _step = span.enter();
                steps::spawn(async move { finish_deletion(&place, &vm).await });
            }
        }
    ));
    let late = Rc::clone(&go);
    toast.connect_dismissed(move |_| go());
    glib::timeout_add_local_once(LONGEST_UNDO, move || late());
    view.add_toast(toast);
}

/// Does what still waits for the user to take it back.
async fn finish_deletion(place: &Place, vm: &VcVm) {
    if let Some(deletion) = vm.hidden_snapshots() {
        delete_now(place, vm, deletion).await;
    }
}

async fn delete_now(place: &Place, vm: &VcVm, deletion: Deletion) {
    let provider = vm.connection().and_then(|connection| connection.provider());
    let work = provider.as_ref().and_then(|provider| {
        let operations = provider.snapshots()?;
        Some(operations.delete(&vm.id(), &deletion.name, deletion.with_children))
    });
    let result = match work {
        Some(work) => {
            let busy = vm.mark_busy_with(Work::DeletingSnapshot, gettext("Deleting a snapshot…"));
            let result = work.await;
            vm.read_snapshots_now().await;
            drop(busy);
            result
        }
        None => Err(VcError::connection_lost()),
    };
    if vm.hidden_snapshots().as_ref() == Some(&deletion) {
        vm.hide_snapshots(None);
    }
    if let Err(error) = result {
        let heading = gettext("Could Not Delete Snapshot “{name}”");
        show_error(place, vm, &heading, &deletion.title, &error);
    }
}

// Its definition

pub fn show_config(view: &VcMainView, vm: &VcVm, snapshot: &Snapshot) {
    let title = snapshot.title.clone();
    let provider = vm.connection().and_then(|connection| connection.provider());
    let work = provider.as_ref().and_then(|provider| {
        let operations = provider.snapshots()?;
        Some(operations.raw_config(&vm.id(), &snapshot.name))
    });
    let Some(work) = work else { return };
    let (place, vm) = (Place::new(view), vm.clone());
    steps::spawn(async move {
        match work.await {
            Ok(xml) => {
                if let Some(view) = place.view(&vm) {
                    VcXmlView::show_read_only(&view, &title, &xml);
                }
            }
            Err(error) => {
                let heading = gettext("Could Not Read Snapshot “{name}”");
                show_error(&place, &vm, &heading, &title, &error);
            }
        }
    });
}
