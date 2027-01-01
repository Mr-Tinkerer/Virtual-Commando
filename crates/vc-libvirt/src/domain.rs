// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::sync::Arc;

use virt::connect::Connect;
use virt::domain::{Domain, DomainState as State};
use virt::error::{Error, ErrorNumber};
use virt::sys;
use virtual_commando_core::{
    Autostart, ConsoleKind, LastRun, PowerAction, ProviderData, VcError, VmId, VmState, VmSummary,
};
use virtual_commando_xml::{
    AppData, Change, DomainDef, Firmware, Item, forget_host_choices, pending_changes, undo,
};

use crate::apply::is_metadata;
use crate::error::{detail, from_virt, invalid_state};
use crate::host::console_kind;
use crate::{raw, start_error};

/// Everything read from libvirt about a VM. The libvirt UI finds it in the
/// `ProviderData` of a `VmSummary`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomainState {
    pub id: VmId,
    pub name: String,
    pub state: VmState,
    /// Why it is in that state, as libvirt calls it. Only for the log.
    pub reason: String,
    pub persistent: bool,
    pub autostart: Autostart,
    pub has_managed_save: bool,
    /// The definition it runs with, while it is active.
    pub live: Option<DomainDef>,
    /// The definition it starts with next time, unless it is transient.
    pub inactive: Option<DomainDef>,
    /// `live` with the settings that it started with. While a VM runs, libvirt
    /// lists every feature of the processor there, and fills in what the host
    /// or a virtual network decides. Compare this one with a definition to see
    /// what is different.
    pub running: Option<DomainDef>,
    /// What only changes after it shuts down.
    pub pending: Vec<Change>,
    /// What another program changed only in the running VM. These are changes
    /// from `running` to `inactive` too, because that is what they go back to.
    pub outside: Vec<Change>,
    /// `inactive` without what another program changed there and the user has
    /// not seen yet. `None` while the app itself changes it.
    pub known: Option<DomainDef>,
    /// When it was on, if it is off. The sync thread finds out.
    pub last_run: Option<LastRun>,
}

impl DomainState {
    /// `None` when the domain is gone.
    pub fn read(domain: &Domain) -> Result<Option<Self>, VcError> {
        match Self::try_read(domain) {
            Err(Failure::Virt(error)) if error.code().is(ErrorNumber::NoDomain) => Ok(None),
            Err(Failure::Virt(error)) => Err(from_virt(&error)),
            Err(Failure::Vc(error)) => Err(error),
            Ok(state) => Ok(Some(state)),
        }
    }

    fn try_read(domain: &Domain) -> Result<Self, Failure> {
        let (state, reason) = state(domain)?;
        let persistent = domain.is_persistent()?;
        let live = if state.is_active() {
            Some(definition(domain, 0)?)
        } else {
            None
        };
        let inactive = if persistent {
            Some(definition(domain, sys::VIR_DOMAIN_XML_INACTIVE)?)
        } else {
            None
        };
        let running = match (&live, &inactive) {
            (Some(live), Some(inactive)) => Some(with_original_settings(domain, live, inactive)),
            _ => live.clone(),
        };
        let mut pending = match (&running, &inactive) {
            (Some(running), Some(inactive)) => pending_changes(running, inactive),
            _ => Vec::new(),
        };
        // The app shows the stored ones already.
        pending.retain(|change| !is_metadata(&change.item));
        Ok(Self {
            id: VmId::new(domain.uuid_string()?),
            name: domain.name()?,
            state,
            reason,
            persistent,
            // Transient domains have neither.
            autostart: if persistent {
                autostart(domain)?
            } else {
                Autostart::Never
            },
            has_managed_save: persistent && has_managed_save(domain)?,
            live,
            inactive,
            running,
            pending,
            // `outside::sort_out` finds them.
            outside: Vec::new(),
            known: None,
            last_run: None,
        })
    }

    /// The definition to show: the live one if there is one.
    pub fn definition(&self) -> Option<&DomainDef> {
        self.live.as_ref().or(self.inactive.as_ref())
    }

    /// The definition with the title, the description and the metadata to show:
    /// the stored one if there is one. A VM that was restored runs with those
    /// from before it was saved.
    pub(crate) fn described(&self) -> Option<&DomainDef> {
        self.inactive.as_ref().or(self.live.as_ref())
    }

    pub fn summary(self: &Arc<Self>) -> VmSummary {
        let definition = self.definition();
        let described = self.described();
        let app_data = described.map(DomainDef::app_data).unwrap_or_default();
        let text = |text: Option<&str>| text.map(str::to_owned);
        VmSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            title: text(described.and_then(DomainDef::title)),
            state: self.state,
            run: self
                .running
                .as_ref()
                .and_then(|running| text(running.element().get("@id"))),
            os: text(described.and_then(DomainDef::os_id)),
            persistent: self.persistent,
            autostart: self.autostart,
            has_saved_state: self.has_managed_save,
            agent_connected: definition.is_some_and(DomainDef::agent_connected),
            displays: definition.map(displays).unwrap_or_default(),
            console: app_data.console.as_deref().and_then(chosen_console),
            has_nvram: definition
                .and_then(DomainDef::firmware)
                .is_some_and(|firmware| firmware != Firmware::Bios),
            // Without a stored definition, nothing is left to rename.
            pending_rename: app_data.pending_rename.filter(|_| self.persistent),
            pending_changes: !self.pending.is_empty(),
            vcpus: definition.map(DomainDef::vcpus),
            memory: definition.and_then(DomainDef::memory),
            last_run: self.last_run,
            icon: app_data.icon,
            folder: app_data.folder.filter(|folder| !folder.is_empty()),
            notes: text(described.and_then(DomainDef::description)).or(app_data.notes),
            data: ProviderData::new(Arc::clone(self)),
        }
    }
}

/// What the app stores for the console that the user chose.
fn chosen_console(name: &str) -> Option<ConsoleKind> {
    match name {
        AppData::SPICE => Some(ConsoleKind::Spice),
        AppData::LIBMKS => Some(ConsoleKind::DBus),
        _ => None,
    }
}

fn displays(definition: &DomainDef) -> Vec<ConsoleKind> {
    let kinds = definition.graphics_types().into_iter();
    kinds.filter_map(console_kind).collect()
}

pub enum Failure {
    Virt(Error),
    Vc(VcError),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Virt(error)
    }
}

impl From<Failure> for VcError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Virt(error) => from_virt(&error),
            Failure::Vc(error) => error,
        }
    }
}

/// Reads the definition that `flags` pick.
pub fn definition(domain: &Domain, flags: sys::virDomainXMLFlags) -> Result<DomainDef, Failure> {
    let xml = domain.xml_desc(flags)?;
    DomainDef::parse(xml).map_err(|error| Failure::Vc(VcError::internal(error.to_string())))
}

/// The stored definition, if there is one.
pub fn stored(connect: &Connect, id: &VmId) -> Option<DomainDef> {
    let domain = lookup(connect, id).ok()?;
    if !domain.is_persistent().ok()? {
        return None;
    }
    definition(&domain, sys::VIR_DOMAIN_XML_INACTIVE).ok()
}

/// What of a running VM changes when it next starts.
pub fn pending(domain: &Domain, live: &DomainDef, inactive: &DomainDef) -> Vec<Change> {
    pending_changes(&with_original_settings(domain, live, inactive), inactive)
}

/// `live` with the settings that it started with, where libvirt has replaced
/// them or filled something in.
fn with_original_settings(domain: &Domain, live: &DomainDef, inactive: &DomainDef) -> DomainDef {
    let cpu_changed = |live: &DomainDef| {
        pending_changes(live, inactive)
            .into_iter()
            .find(|change| change.item == Item::Setting("cpu".into()))
    };
    let mut running = live.clone();
    // The form for migration still has them.
    match definition(domain, sys::VIR_DOMAIN_XML_MIGRATABLE) {
        Ok(original) => {
            forget_host_choices(&mut running, &original);
            if let Some(change) = cpu_changed(live) {
                let source = match cpu_changed(&original) {
                    Some(_) => &original,
                    None => inactive,
                };
                undo(source, &mut running, &change, None);
            }
        }
        // Other drivers than QEMU do not have it.
        Err(_) => tracing::debug!("Cannot read the settings that a VM started with"),
    }
    running
}

/// The state, and the reason for it.
fn state(domain: &Domain) -> Result<(VmState, String), Error> {
    let (state, reason) = domain.state()?;
    let reason = reason_name(&format!("{reason:?}"));
    let state = match state.known() {
        Some(State::Running | State::Blocked) => VmState::Running,
        Some(State::Paused) => VmState::Paused,
        Some(State::PMSuspended) => VmState::Asleep,
        Some(State::Shutdown) => VmState::ShuttingDown,
        Some(State::Shutoff) if reason == "crashed" => VmState::Crashed,
        Some(State::Shutoff) => VmState::Off,
        // Only with "preserve" as the action for a crash. QEMU still runs.
        Some(State::Crashed) => VmState::Preserved,
        Some(State::NoState) => VmState::Unknown,
        // virt 0.5.0 hides failures of this call. The state then stays at -1.
        None if state.to_raw() == u32::MAX => return Err(Error::last_error()),
        None => VmState::Unknown,
    };
    Ok((state, reason))
}

/// `Known(Shutoff(Known(Crashed)))` is "crashed".
fn reason_name(reason: &str) -> String {
    let inner = reason.rsplit('(').next().unwrap_or(reason);
    inner.trim_end_matches(')').to_lowercase()
}

fn autostart(domain: &Domain) -> Result<Autostart, Error> {
    if domain.autostart()? {
        return Ok(Autostart::Always);
    }
    match raw::autostart_once(domain) {
        Ok(true) => Ok(Autostart::Once),
        // Hosts before libvirt 11.2 do not have it.
        Ok(false) => Ok(Autostart::Never),
        Err(error) if error.code().is(ErrorNumber::NoSupport) => Ok(Autostart::Never),
        Err(error) => Err(error),
    }
}

pub fn has_managed_save(domain: &Domain) -> Result<bool, Error> {
    match domain.has_managed_save(0) {
        Err(error) if error.code().is(ErrorNumber::NoSupport) => Ok(false),
        result => result,
    }
}

pub fn lookup(connect: &Connect, id: &VmId) -> Result<Domain, Error> {
    connect.lookup_domain_by_uuid_string(id.as_str())
}

pub fn power(connect: &Connect, domain: &Domain, action: PowerAction) -> Result<(), VcError> {
    let result = match action {
        PowerAction::Start => domain.create(),
        PowerAction::StartPaused => domain.create_with_flags(sys::VIR_DOMAIN_START_PAUSED),
        PowerAction::StartWithNewNvram => {
            domain.create_with_flags(sys::VIR_DOMAIN_START_RESET_NVRAM)
        }
        PowerAction::ShutDown => domain.shutdown(),
        PowerAction::Reboot => domain.reboot(sys::VIR_DOMAIN_REBOOT_DEFAULT),
        PowerAction::ForceOff => domain.destroy(),
        PowerAction::ForceReset => domain.reset(),
        PowerAction::Pause => domain.suspend(),
        PowerAction::Resume => match state(domain) {
            Ok((VmState::Asleep, _)) => domain.pm_wakeup(0),
            _ => domain.resume(),
        },
        PowerAction::Save => domain.managed_save(0),
        PowerAction::DiscardSavedState => domain.managed_save_remove(0),
    };
    result.map_err(|error| {
        // Not every driver has a separate error code for this.
        let wrong_state = error.code().is(ErrorNumber::InternalError)
            && state(domain).is_ok_and(|(state, _)| !makes_sense(action, state));
        if wrong_state {
            return invalid_state().with_detail(detail(&error));
        }
        let explained = match (action, state(domain)) {
            (action, Ok((state, _))) if action.starts() && !state.is_active() => {
                start_error::explain(connect, domain, &error)
            }
            _ => None,
        };
        explained.unwrap_or_else(|| from_virt(&error))
    })
}

fn makes_sense(action: PowerAction, state: VmState) -> bool {
    match action {
        PowerAction::Start | PowerAction::StartPaused | PowerAction::StartWithNewNvram => {
            !state.is_active()
        }
        PowerAction::DiscardSavedState => true,
        PowerAction::Pause => state == VmState::Running,
        PowerAction::Resume => matches!(state, VmState::Paused | VmState::Asleep),
        PowerAction::ShutDown
        | PowerAction::Reboot
        | PowerAction::ForceOff
        | PowerAction::ForceReset
        | PowerAction::Save => state.is_active(),
    }
}
