// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use gettextrs::gettext;
use virtual_commando_core::{VmState, VmSummary};

/// The state of a VM as the user sees it, where a saved VM is not just off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Status {
    Running,
    Paused,
    Asleep,
    ShuttingDown,
    Suspended,
    Off,
    Crashed,
    /// Crashed too, but still on, see `VmState::Preserved`.
    Preserved,
    Unknown,
}

impl Status {
    pub fn of(vm: &VmSummary) -> Self {
        match vm.state {
            VmState::Running => Self::Running,
            VmState::Paused => Self::Paused,
            VmState::Asleep => Self::Asleep,
            VmState::ShuttingDown => Self::ShuttingDown,
            VmState::Off | VmState::Crashed if vm.has_saved_state => Self::Suspended,
            VmState::Off => Self::Off,
            VmState::Crashed => Self::Crashed,
            VmState::Preserved => Self::Preserved,
            VmState::Unknown => Self::Unknown,
        }
    }

    /// Whether the last picture of its screen still says something about it. A
    /// suspended VM goes on from there, and after a crash it can show what went
    /// wrong.
    pub fn has_picture(self) -> bool {
        self != Self::Off
    }

    pub fn text(self) -> String {
        match self {
            Self::Running => gettext("Running"),
            Self::Paused => gettext("Paused"),
            Self::Asleep => gettext("Asleep"),
            Self::ShuttingDown => gettext("Shutting down"),
            Self::Suspended => gettext("Suspended"),
            Self::Off => gettext("Shut off"),
            Self::Crashed | Self::Preserved => gettext("Crashed"),
            Self::Unknown => gettext("Unknown state"),
        }
    }

    /// Colors the dots and pills, see `style.css`.
    pub fn css_class(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused | Self::Asleep | Self::ShuttingDown => "paused",
            Self::Suspended => "suspended",
            Self::Off | Self::Unknown => "off",
            Self::Crashed | Self::Preserved => "crashed",
        }
    }

    pub const CSS_CLASSES: [&'static str; 5] = ["running", "paused", "suspended", "off", "crashed"];

    /// What people can type after `state:`. Not translated, so that searches
    /// from the documentation work in every language.
    pub fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::Running => &["running", "on"],
            Self::Paused => &["paused"],
            Self::Asleep => &["asleep", "sleeping"],
            Self::ShuttingDown => &["shutting-down", "stopping"],
            Self::Suspended => &["suspended", "saved"],
            Self::Off => &["off", "shutoff", "stopped"],
            Self::Crashed | Self::Preserved => &["crashed"],
            Self::Unknown => &["unknown"],
        }
    }
}
