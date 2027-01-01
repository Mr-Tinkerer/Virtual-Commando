// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What the user can do with a VM. The same actions, all called `vm.…`, are
//! behind the header bar, its menus, the shortcuts and the context menu.

use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};
use virtual_commando_core::job::CancelToken;
use virtual_commando_core::{Capabilities, ErrorKind, PowerAction, VcError, VmState};

use crate::detached::Place;
use crate::group_actions::VmGroup;
use crate::guest_wait::{GuestWait, PATIENCE};
use crate::library::{ConnectionState, Node, Status, VcVm, Work, watch};
use crate::logging::steps::{self, N_, Step};
use crate::logs_page::Show;
use crate::main_view::{VcMainView, settings_ui};
use crate::sidebar_row::VcSidebarRow;
use crate::widgets::{VcOsTile, VcVmCard};
use crate::{
    delete_dialog, errors, folders, group_actions, icon_dialog, rename_dialog, settings,
    snapshot_actions,
};

/// Everything in the group but `vm.run`, which depends on the state.
const POWER: [(&str, PowerAction); 9] = [
    ("vm.start-paused", PowerAction::StartPaused),
    ("vm.start-with-new-nvram", PowerAction::StartWithNewNvram),
    ("vm.pause", PowerAction::Pause),
    ("vm.shut-down", PowerAction::ShutDown),
    ("vm.reboot", PowerAction::Reboot),
    ("vm.save", PowerAction::Save),
    ("vm.force-off", PowerAction::ForceOff),
    ("vm.force-reset", PowerAction::ForceReset),
    ("vm.discard-saved-state", PowerAction::DiscardSavedState),
];

/// What `vm` is called in the menu of a tab.
pub const TAB_VM: &str = "tab-vm";

/// The step in the log.
fn step(action: PowerAction, vm: &VcVm) -> Step {
    let is_saved = vm.status() == Status::Suspended;
    let (name, title) = match action {
        PowerAction::Start if is_saved => ("vm.start", N_("Restore")),
        PowerAction::Start => ("vm.start", N_("Start")),
        PowerAction::StartPaused => ("vm.start-paused", N_("Start paused")),
        PowerAction::StartWithNewNvram => ("vm.start-with-new-nvram", N_("Start with a new NVRAM")),
        PowerAction::Pause => ("vm.pause", N_("Pause")),
        PowerAction::Resume => ("vm.resume", N_("Resume")),
        PowerAction::ShutDown => ("vm.shut-down", N_("Shut down")),
        PowerAction::Reboot => ("vm.reboot", N_("Reboot")),
        PowerAction::Save => ("vm.save", N_("Suspend to disk")),
        PowerAction::ForceOff => ("vm.force-off", N_("Force off")),
        PowerAction::ForceReset => ("vm.force-reset", N_("Force reset")),
        PowerAction::DiscardSavedState => ("vm.discard-saved-state", N_("Discard the saved state")),
    };
    Step::new(name, title).vm(vm)
}

/// The actions of `vm`. They follow its state for as long as the group exists.
pub fn group(vm: &VcVm, view: &VcMainView) -> gio::SimpleActionGroup {
    let group = gio::SimpleActionGroup::new();
    let plain =
        |name: &'static str, title: &'static str| move |vm: &VcVm| Step::new(name, title).vm(vm);
    let open = plain("vm.open", N_("Open in a new tab"));
    add(&group, "vm.open", open, vm, view, |view, vm| {
        view.open(Node::Vm(vm.clone()), true);
    });
    let settings = plain("vm.settings", N_("Open the settings"));
    add(&group, "vm.settings", settings, vm, view, |view, vm| {
        view.open(Node::Vm(vm.clone()), true).edit_settings();
    });
    let snapshots = plain("vm.snapshots", N_("Show the snapshots"));
    add(&group, "vm.snapshots", snapshots, vm, view, |view, vm| {
        view.open_vm_at(vm, "snapshots");
    });
    let take = plain("vm.take-snapshot", N_("Open the snapshot dialog"));
    add(
        &group,
        "vm.take-snapshot",
        take,
        vm,
        view,
        snapshot_actions::ask_to_take,
    );
    let revert = plain("vm.revert-to-current", N_("Revert to the current snapshot"));
    add(
        &group,
        "vm.revert-to-current",
        revert,
        vm,
        view,
        snapshot_actions::ask_to_revert_to_current,
    );
    let start = |vm: &VcVm| step(run_action(vm).unwrap_or(PowerAction::Start), vm);
    add(&group, "vm.run", start, vm, view, run);
    for (name, action) in POWER {
        let step = move |vm: &VcVm| step(action, vm);
        add(&group, name, step, vm, view, move |view, vm| {
            ask_and_power(view, vm, action);
        });
    }

    let rename = plain("vm.rename", N_("Open the rename dialog"));
    add(&group, "vm.rename", rename, vm, view, rename_dialog::ask);
    let folder = plain("vm.move-to-new-folder", N_("Ask for a new folder"));
    add(
        &group,
        "vm.move-to-new-folder",
        folder,
        vm,
        view,
        |view, vm| folders::ask_for_new(view, std::slice::from_ref(vm)),
    );
    group.add_action(&folders::action(std::slice::from_ref(vm), view));
    let delete = plain("vm.delete", N_("Open the delete dialog"));
    add(&group, "vm.delete", delete, vm, view, delete_dialog::ask);
    let icon = plain("vm.change-icon", N_("Open the icon dialog"));
    add(&group, "vm.change-icon", icon, vm, view, icon_dialog::ask);
    let logs = plain("vm.logs", N_("Show the logs"));
    add(&group, "vm.logs", logs, vm, view, |view, vm| {
        view.show_logs(Show::Vm(vm.with(|vm| vm.name.clone())));
    });

    let update = glib::clone!(
        #[strong]
        vm,
        move |group: &gio::SimpleActionGroup| {
            let enable = |name: &str, enabled: bool| {
                let action = group.lookup_action(name);
                if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
                    action.set_enabled(enabled);
                }
            };
            enable("run", can_run(&vm));
            enable("settings", settings_ui(&vm).is_some());
            enable(
                "snapshots",
                has(&vm, |capabilities| capabilities.snapshots.is_some()),
            );
            enable("take-snapshot", snapshot_actions::can_take(&vm));
            let can_revert = snapshot_actions::can_revert(&vm);
            enable(
                "revert-to-current",
                can_revert && vm.current_snapshot().is_some(),
            );
            let renames = has(&vm, |capabilities| capabilities.rename);
            enable("change-icon", is_ready(&vm));
            enable("rename", is_ready(&vm) && renames);
            for name in ["move-to-folder", "move-to-new-folder"] {
                enable(name, is_ready(&vm));
            }
            group.change_action_state("move-to-folder", &folders::current(&vm));
            enable("delete", is_ready(&vm) && can_be_deleted(&vm));
            for (name, action) in POWER {
                enable(name.trim_start_matches("vm."), can_power(&vm, action));
            }
        }
    );
    update(&group);
    if let Some(connection) = vm.connection() {
        watch(&connection, "changed", &group, update.clone());
    }
    watch(vm, "snapshots-changed", &group, update.clone());
    watch(vm, "changed", &group, update);
    group
}

/// Every action is a step in the log. `name` starts with "vm.".
fn add(
    group: &gio::SimpleActionGroup,
    name: &str,
    step: impl Fn(&VcVm) -> Step + 'static,
    vm: &VcVm,
    view: &VcMainView,
    react: impl Fn(&VcMainView, &VcVm) + 'static,
) {
    let action = gio::SimpleAction::new(name.trim_start_matches("vm."), None);
    action.connect_activate(glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        move |_, _| step(&vm).run(|| react(&view, &vm))
    ));
    group.add_action(&action);
}

// Power

/// Start, Restore or Resume, whichever gets this VM going.
pub fn run_action(vm: &VcVm) -> Option<PowerAction> {
    [PowerAction::Start, PowerAction::Resume]
        .into_iter()
        .find(|&action| fits(action, vm))
}

/// Whether `action` makes sense in the state that the VM is in.
fn fits(action: PowerAction, vm: &VcVm) -> bool {
    let state = vm.with(|vm| vm.state);
    match action {
        PowerAction::Start | PowerAction::StartPaused => {
            matches!(state, VmState::Off | VmState::Crashed)
        }
        // A saved state goes on with the old one.
        PowerAction::StartWithNewNvram => {
            matches!(vm.status(), Status::Off | Status::Crashed) && vm.with(|vm| vm.has_nvram)
        }
        PowerAction::Resume => matches!(state, VmState::Paused | VmState::Asleep),
        PowerAction::Pause | PowerAction::ShutDown | PowerAction::Reboot => {
            state == VmState::Running
        }
        PowerAction::Save | PowerAction::ForceReset => {
            matches!(state, VmState::Running | VmState::Paused)
        }
        PowerAction::ForceOff => state.is_active(),
        PowerAction::DiscardSavedState => vm.status() == Status::Suspended,
    }
}

fn is_connected(vm: &VcVm) -> bool {
    vm.connection()
        .is_some_and(|connection| connection.state() == ConnectionState::Connected)
}

/// Whether anything can be done with the VM right now.
pub fn is_ready(vm: &VcVm) -> bool {
    is_connected(vm) && vm.busy().is_none()
}

/// A VM that is busy can still be forced off, unless its files are in use.
pub fn can_power(vm: &VcVm, action: PowerAction) -> bool {
    is_connected(vm)
        && vm.allows(action)
        && fits(action, vm)
        && has(vm, |capabilities| capabilities.can(action))
}

pub fn can_run(vm: &VcVm) -> bool {
    run_action(vm).is_some_and(|action| can_power(vm, action))
}

/// A temporary VM goes by itself when it turns off.
fn can_be_deleted(vm: &VcVm) -> bool {
    vm.with(|vm| vm.persistent) && has(vm, |capabilities| capabilities.delete)
}

fn has(vm: &VcVm, check: impl Fn(&Capabilities) -> bool) -> bool {
    vm.connection()
        .is_some_and(|connection| check(&connection.capabilities()))
}

pub fn run(view: &VcMainView, vm: &VcVm) {
    if let Some(action) = run_action(vm) {
        start_power(view, vm, action);
    }
}

fn ask_and_power(view: &VcMainView, vm: &VcVm, action: PowerAction) {
    let name = vm.display_name();
    let (setting, heading, mut body, button) = match action {
        PowerAction::ForceOff => (
            Some("ask-force-off"),
            gettext("Force Off “{vm}”?"),
            gettext(
                "This is like pulling the power plug. Anything that is not saved inside the VM is lost.",
            ),
            gettext("_Force Off"),
        ),
        PowerAction::ForceReset => (
            Some("ask-force-off"),
            gettext("Force Reset “{vm}”?"),
            gettext(
                "This is like pressing the reset button. Anything that is not saved inside the VM is lost.",
            ),
            gettext("_Force Reset"),
        ),
        PowerAction::DiscardSavedState => (
            Some("ask-discard-saved-state"),
            gettext("Discard the Saved State of “{vm}”?"),
            gettext(
                "The VM will boot the next time instead of going on where it was. Anything that was not saved inside it is lost.",
            ),
            gettext("_Discard"),
        ),
        PowerAction::StartWithNewNvram => (
            None,
            gettext("Start “{vm}” With a New NVRAM?"),
            gettext(
                "The VM's firmware forgets all of its settings, such as the list of systems to boot and its Secure Boot keys. A disk that is encrypted with the TPM may ask for its recovery key.",
            ),
            gettext("_Reset and Start"),
        ),
        _ => return start_power(view, vm, action),
    };
    if setting.is_some_and(|setting| !settings::app().boolean(setting)) {
        return start_power(view, vm, action);
    }
    if vm.is_restarting() {
        body.push(' ');
        body.push_str(&match action {
            PowerAction::ForceOff => {
                gettext("The VM then starts again, because it is restarting for its new settings.")
            }
            _ => gettext(
                "This also cancels the restart for its new settings, which keep waiting until the VM shuts down.",
            ),
        });
    }
    // The answer is only for what the user sees now.
    let runs = vm.runs();
    let dont_ask = gtk::CheckButton::builder()
        .label(gettext("Don't _ask again"))
        .use_underline(true)
        .halign(gtk::Align::Center)
        .visible(setting.is_some())
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading(heading.replace("{vm}", &name))
        .body(body)
        .extra_child(&dont_ask)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("go", &button);
    dialog.set_response_appearance("go", adw::ResponseAppearance::Destructive);
    let (name, question) = match action {
        PowerAction::ForceOff => ("vm.force-off", N_("Question: force off?")),
        PowerAction::ForceReset => ("vm.force-reset", N_("Question: force reset?")),
        PowerAction::StartWithNewNvram => (
            "vm.start-with-new-nvram",
            N_("Question: start with a new NVRAM?"),
        ),
        _ => (
            "vm.discard-saved-state",
            N_("Question: discard the saved state?"),
        ),
    };
    let answers = glib::clone!(
        #[weak]
        view,
        #[strong]
        vm,
        move |answer: &str| {
            if answer != "go" {
                return;
            }
            let power = || {
                // It may have turned off by itself meanwhile.
                if can_power(&vm, action) && vm.runs() == runs {
                    start_power(&view, &vm, action);
                }
            };
            let Some(setting) = setting.filter(|_| dont_ask.is_active()) else {
                return power();
            };
            if let Err(error) = settings::app().set_boolean(setting, false) {
                tracing::warn!(setting, "could not save: {error}");
            }
            steps::part("power").in_scope(power);
        }
    );
    steps::on_answer(&dialog, Step::new(name, question).vm(vm), answers);
    dialog.present(Some(view));
}

/// Asks the host, and shows what went wrong. Its events then update the VM,
/// which is busy from now on. Returns whether it worked.
pub fn power(
    view: &VcMainView,
    vm: &VcVm,
    action: PowerAction,
) -> impl Future<Output = bool> + use<> {
    power_with(view, vm, action, PATIENCE)
}

/// Separate from `power`, so that the tests don't have to wait.
pub fn power_with(
    view: &VcMainView,
    vm: &VcVm,
    action: PowerAction,
    patience: Duration,
) -> impl Future<Output = bool> + use<> {
    let failed = texts(action, vm.status() == Status::Suspended).1;
    let failed = failed.replace("{vm}", &vm.display_name());
    let was_restarting = vm.is_restarting();
    let request = request(vm, action);
    let (place, vm) = (Place::new(view), vm.clone());
    async move {
        let result = request.await;
        let view = place.view(&vm);
        let wait = match result {
            Ok(wait) => wait,
            Err(error) => {
                if let (Some(view), Some(error)) = (view, error) {
                    errors::show_for_vm(&view, &vm, &failed, &error);
                }
                return false;
            }
        };
        let text = match action {
            PowerAction::ShutDown => gettext("Asked “{vm}” to shut down"),
            PowerAction::Reboot => gettext("Asked “{vm}” to restart"),
            PowerAction::ForceReset if was_restarting => {
                gettext("Reset “{vm}”. Its new settings keep waiting.")
            }
            _ => return true,
        };
        if let Some(view) = view {
            view.show_toast(&text.replace("{vm}", &vm.display_name()));
        }
        if let Some(wait) = wait {
            watch_guest(place, &vm, action, wait, patience);
        }
        true
    }
}

/// Asks the host without telling the user how it went. The guest can take its
/// time with some actions, or not listen at all, and those return how to wait
/// for it. There is no error if the user has forced it off meanwhile.
pub fn request(
    vm: &VcVm,
    action: PowerAction,
) -> impl Future<Output = Result<Option<GuestWait>, Option<VcError>>> + use<> {
    let is_saved = vm.status() == Status::Suspended;
    let busy = texts(action, is_saved).0;
    let is_request = matches!(action, PowerAction::ShutDown | PowerAction::Reboot);
    let wait = is_request.then(|| GuestWait::new(vm, action));
    if action == PowerAction::ForceOff {
        vm.count_force_off();
    }
    let forced_off = vm.forced_off();
    let provider = vm.connection().and_then(|connection| connection.provider());
    let busy = vm.mark_busy_with(work(action, is_saved), busy);
    let id = vm.id();
    // Afterwards, nobody can see its screen any more.
    let has_last_screen = action == PowerAction::Save;
    let started = provider.as_ref().filter(|_| !has_last_screen);
    let started = started.map(|provider| provider.power(&id, action));
    let vm = vm.clone();
    async move {
        let provider = provider.ok_or(None)?;
        if has_last_screen {
            vm.keep_screen().await;
            if vm.forced_off() != forced_off {
                return Err(None);
            }
        }
        let result = match started {
            Some(work) => work.await,
            None => provider.power(&id, action).await,
        };
        drop(busy);
        if let Err(error) = result {
            if vm.forced_off() != forced_off {
                tracing::info!("the user has forced it off meanwhile");
                return Err(None);
            }
            return Err(Some(error));
        }
        if !is_request && action != PowerAction::ForceOff {
            // Nobody has to wait for the guest any more.
            vm.next_request();
        }
        Ok(wait)
    }
}

/// "Could Not Shut Down “{vm}”"
pub fn failed_text(action: PowerAction) -> String {
    texts(action, false).1
}

/// Asks the user when the guest does not do what it was asked for. The VM is
/// not busy meanwhile.
pub fn watch_guest(
    place: Place,
    vm: &VcVm,
    action: PowerAction,
    wait: GuestWait,
    patience: Duration,
) {
    let vm = vm.clone();
    let step = step(action, &vm).name();
    steps::spawn(async move {
        let result = wait
            .finish(&place, step, &CancelToken::default(), patience)
            .await;
        let Err(error) = result else {
            return;
        };
        if error.kind() == ErrorKind::Cancelled {
            tracing::debug!("not waiting for the guest any more");
        } else if let Some(view) = place.view(&vm) {
            let action = match action {
                PowerAction::Reboot => PowerAction::ForceReset,
                _ => PowerAction::ForceOff,
            };
            let (_, failed) = texts(action, false);
            let failed = failed.replace("{vm}", &vm.display_name());
            errors::show_for_vm(&view, &vm, &failed, &error);
        }
    });
}

/// What the user can still do while `action` runs.
fn work(action: PowerAction, is_saved: bool) -> Work {
    match action {
        PowerAction::Save => Work::Saving,
        PowerAction::Start | PowerAction::StartPaused if is_saved => Work::Restoring,
        PowerAction::ShutDown | PowerAction::Reboot => Work::Asking,
        PowerAction::ForceOff | PowerAction::DiscardSavedState => Work::Exclusive,
        _ => Work::Changing,
    }
}

fn start_power(view: &VcMainView, vm: &VcVm, action: PowerAction) {
    steps::spawn(power(view, vm, action));
}

/// What to show while it runs, and when it failed.
fn texts(action: PowerAction, is_saved: bool) -> (String, String) {
    match action {
        PowerAction::Start | PowerAction::StartPaused if is_saved => {
            (gettext("Restoring…"), gettext("Could Not Restore “{vm}”"))
        }
        PowerAction::Start | PowerAction::StartPaused | PowerAction::StartWithNewNvram => {
            (gettext("Starting…"), gettext("Could Not Start “{vm}”"))
        }
        PowerAction::ShutDown => (
            gettext("Shutting down…"),
            gettext("Could Not Shut Down “{vm}”"),
        ),
        PowerAction::Reboot => (gettext("Rebooting…"), gettext("Could Not Reboot “{vm}”")),
        PowerAction::ForceOff => (
            gettext("Turning off…"),
            gettext("Could Not Force Off “{vm}”"),
        ),
        PowerAction::ForceReset => (gettext("Resetting…"), gettext("Could Not Reset “{vm}”")),
        PowerAction::Pause => (gettext("Pausing…"), gettext("Could Not Pause “{vm}”")),
        PowerAction::Resume => (gettext("Resuming…"), gettext("Could Not Resume “{vm}”")),
        PowerAction::Save => (gettext("Suspending…"), gettext("Could Not Suspend “{vm}”")),
        PowerAction::DiscardSavedState => (
            gettext("Discarding…"),
            gettext("Could Not Discard the Saved State of “{vm}”"),
        ),
    }
}

// Menus

/// The first button of the header bar.
pub struct Primary {
    pub action: &'static str,
    pub icon: &'static str,
    pub label: String,
    pub power: PowerAction,
}

pub fn primary(vm: &VcVm) -> Primary {
    let (label, power) = match vm.status() {
        Status::Running | Status::ShuttingDown | Status::Unknown => {
            return Primary {
                action: "vm.pause",
                icon: "media-playback-pause-symbolic",
                label: gettext("Pause"),
                power: PowerAction::Pause,
            };
        }
        Status::Paused | Status::Asleep => (gettext("Resume"), PowerAction::Resume),
        Status::Suspended => (gettext("Restore"), PowerAction::Start),
        // Grey while it is preserved, see `fits`.
        Status::Off | Status::Crashed | Status::Preserved => (gettext("Start"), PowerAction::Start),
    };
    Primary {
        action: "vm.run",
        icon: "media-playback-start-symbolic",
        label,
        power,
    }
}

/// The menu of the power button. Its entries stay in place, and are greyed out
/// when they do not fit. `prefix` is that of the actions.
pub fn power_menu(prefix: &str) -> gio::Menu {
    let name = |action: &str| format!("{prefix}.{action}");
    let menu = gio::Menu::new();
    let graceful = gio::Menu::new();
    graceful.append(Some(&gettext("_Shut Down")), Some(&name("shut-down")));
    graceful.append(Some(&gettext("_Reboot")), Some(&name("reboot")));
    graceful.append(Some(&gettext("Suspend to _Disk")), Some(&name("save")));
    menu.append_section(None, &graceful);
    let forceful = gio::Menu::new();
    forceful.append(Some(&gettext("_Force Off")), Some(&name("force-off")));
    forceful.append(Some(&gettext("Force R_eset")), Some(&name("force-reset")));
    menu.append_section(None, &forceful);
    menu.append_section(
        None,
        &only_enabled(&[
            (gettext("Start _Paused"), name("start-paused")),
            (
                gettext("Start With New _NVRAM…"),
                name("start-with-new-nvram"),
            ),
            (gettext("Discard Saved S_tate"), name("discard-saved-state")),
        ]),
    );
    menu
}

/// Hides what does not fit, instead of greying it out.
fn only_enabled(entries: &[(String, String)]) -> gio::Menu {
    let menu = gio::Menu::new();
    for (label, action) in entries {
        let item = gio::MenuItem::new(Some(label), Some(action));
        item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
        menu.append_item(&item);
    }
    menu
}

pub fn can_start_paused(vm: &VcVm) -> bool {
    can_power(vm, PowerAction::StartPaused)
}

/// Everything for a VM in the state that it is in now (doc 03, section 4.6).
/// `is_open` is for the menu of its own tab, which has power buttons already.
pub fn menu(vm: &VcVm, view: &VcMainView, is_open: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    if !is_open {
        let open = gio::Menu::new();
        open.append(Some(&gettext("_Open in New Tab")), Some("vm.open"));
        menu.append_section(None, &open);
    } else if view.has_buttons_in_menu() {
        let window = gio::Menu::new();
        let text = gettext("Move _Back to Main Window");
        window.append(Some(&text), Some("win.attach-tab"));
        menu.append_section(None, &window);
    }

    let edit = gio::Menu::new();
    let power = power_that_fits(vm);
    if !is_open && power.n_items() > 0 {
        edit.append_submenu(Some(&gettext("_Power")), &power);
    }
    if view.has_window_action("vm-settings") {
        edit.append(Some(&gettext("Se_ttings")), Some("vm.settings"));
    }
    if snapshot_actions::has_snapshots(vm) {
        let text = gettext("Take Snapsho_t…");
        edit.append(Some(&text), Some("vm.take-snapshot"));
    }
    if has(vm, |capabilities| capabilities.rename) {
        edit.append(Some(&gettext("Re_name…")), Some("vm.rename"));
    }
    edit.append_submenu(Some(&gettext("Move to _Folder")), &folders::menu(vm));
    edit.append(Some(&gettext("Change _Icon…")), Some("vm.change-icon"));
    edit.append(Some(&gettext("Show Lo_gs")), Some("vm.logs"));
    menu.append_section(None, &edit);

    if can_be_deleted(vm) {
        let delete = gio::Menu::new();
        delete.append(Some(&gettext("De_lete…")), Some("vm.delete"));
        menu.append_section(None, &delete);
    }
    menu
}

/// Fills a section of the menu of a tab. The tab can be in the background,
/// where its header doesn't show. So the actions are not called `vm.…`, which
/// are those of the tab in front, and the menu shows no shortcuts for them.
pub fn fill_tab_menu(menu: &gio::Menu, vm: &VcVm) {
    if has(vm, |capabilities| !capabilities.power.is_empty()) {
        let power = gio::Menu::new();
        let start = gio::Menu::new();
        let primary = primary(vm);
        let action = primary.action.replacen("vm", TAB_VM, 1);
        start.append(Some(&primary.label), Some(&action));
        power.append_section(None, &start);
        power.append_section(None, &power_menu(TAB_VM));
        menu.append_submenu(Some(&gettext("_Power")), &power);
    }
    menu.append(
        Some(&gettext("Se_ttings")),
        Some(&format!("{TAB_VM}.settings")),
    );
    if has(vm, |capabilities| capabilities.snapshots.is_some()) {
        menu.append(
            Some(&gettext("S_napshots")),
            Some(&format!("{TAB_VM}.snapshots")),
        );
    }
}

/// Only the power actions for its state.
fn power_that_fits(vm: &VcVm) -> gio::Menu {
    let power = gio::Menu::new();
    let primary = primary(vm);
    if run_action(vm).is_some() || fits(PowerAction::Pause, vm) {
        power.append(Some(&primary.label), Some(primary.action));
    }
    for (action, name, label) in [
        (PowerAction::ShutDown, "vm.shut-down", gettext("_Shut Down")),
        (PowerAction::Reboot, "vm.reboot", gettext("_Reboot")),
        (PowerAction::Save, "vm.save", gettext("Suspend to _Disk")),
        (PowerAction::ForceOff, "vm.force-off", gettext("_Force Off")),
        (
            PowerAction::ForceReset,
            "vm.force-reset",
            gettext("Force R_eset"),
        ),
        (
            PowerAction::DiscardSavedState,
            "vm.discard-saved-state",
            gettext("Discard Saved S_tate"),
        ),
    ] {
        if fits(action, vm) {
            power.append(Some(&label), Some(name));
        }
    }
    power
}

/// What has a context menu.
enum Target {
    Vm(VcVm),
    Group(VmGroup),
}

/// Shows the menu of a VM on right-click, on a long press and with the
/// keyboard, wherever `view` shows a VM as a row or card. In the sidebar, folders
/// have one too, and all selected VMs together.
pub fn add_context_menus(view: &VcMainView) {
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .build();
    click.connect_pressed(|click, _, x, y| {
        if show_menu_at(click, x, y) {
            click.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    view.add_controller(click);

    let press = gtk::GestureLongPress::builder().touch_only(true).build();
    press.connect_pressed(|press, x, y| {
        if show_menu_at(press, x, y) {
            press.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    view.add_controller(press);

    let keys = gtk::ShortcutController::new();
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Shift>F10|Menu"),
        Some(gtk::CallbackAction::new(|view, _| {
            let view: &VcMainView = view.downcast_ref().expect("added to it");
            let Some(place) = view.root().and_then(|root| root.focus()) else {
                return glib::Propagation::Proceed;
            };
            let Some((target, place)) = target_at(&place) else {
                return glib::Propagation::Proceed;
            };
            if let Some(bounds) = place.compute_bounds(view) {
                let (x, y) = (bounds.x() + 24.0, bounds.y() + bounds.height() / 2.0);
                show_menu(view, &target, x.into(), y.into());
            }
            glib::Propagation::Stop
        })),
    ));
    view.add_controller(keys);
}

fn show_menu_at(gesture: &impl IsA<gtk::EventController>, x: f64, y: f64) -> bool {
    let Some(view) = gesture.widget().and_downcast::<VcMainView>() else {
        return false;
    };
    let target = view
        .pick(x, y, gtk::PickFlags::DEFAULT)
        .and_then(|widget| target_at(&widget));
    if let Some((target, _)) = &target {
        show_menu(&view, target, x, y);
    }
    target.is_some()
}

/// What the row or card around `widget` is about, and that row or card.
fn target_at(widget: &gtk::Widget) -> Option<(Target, gtk::Widget)> {
    let mut place = Some(widget.clone());
    while let Some(widget) = place {
        if widget.css_name() == "row" || widget.is::<VcVmCard>() {
            // The rows of a table are about something else, such as a volume.
            if widget.ancestor(gtk::ColumnView::static_type()).is_some() {
                return None;
            }
            let row = widget.first_child().and_downcast::<VcSidebarRow>();
            let group = row.and_then(|row| row.group()).map(Target::Group);
            let target = group.or_else(|| vm_in(&widget).map(Target::Vm))?;
            return Some((target, widget));
        }
        place = widget.parent();
    }
    None
}

fn vm_in(widget: &gtk::Widget) -> Option<VcVm> {
    if let Some(tile) = widget.downcast_ref::<VcOsTile>() {
        // Rows without a VM hide theirs.
        return tile.vm().filter(|_| tile.is_visible());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(vm) = vm_in(&widget) {
            return Some(vm);
        }
        child = widget.next_sibling();
    }
    None
}

fn show_menu(view: &VcMainView, target: &Target, x: f64, y: f64) {
    let popover = match target {
        Target::Vm(vm) => {
            let popover = gtk::PopoverMenu::from_model(Some(&menu(vm, view, false)));
            popover.insert_action_group("vm", Some(&group(vm, view)));
            popover
        }
        Target::Group(group) => {
            let menu = group_actions::menu(group);
            let popover = gtk::PopoverMenu::from_model(Some(&menu));
            let actions = group_actions::actions(group, view);
            popover.insert_action_group("group", Some(&actions));
            popover
        }
    };
    popover.set_parent(view);
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.connect_closed(|popover| {
        // The chosen action only runs after this.
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
}
