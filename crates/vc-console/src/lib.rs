// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The console widgets (doc 04, section 7). This crate never calls libvirt.

mod combo;
mod frames;
mod graphics_card;
mod keys;
mod layout;
#[cfg(feature = "libmks")]
mod mks;
mod pointer;
mod pointer_lock;
mod protocol_error;
mod scanout;
mod spice;
mod typing;
mod view;

pub use combo::KeyCombo;
pub use keys::{KEY_BACKSPACE, KEY_DELETE, KEY_F, KEY_LEFTALT, KEY_LEFTCTRL, KEY_PRINT, from_gtk};
pub use layout::Scaling;
#[cfg(feature = "libmks")]
pub use mks::MksConsole;
pub use protocol_error::unread_protocol_error;
pub use spice::SpiceConsole;
pub use view::{CaptureSettings, ConsoleFeatures, ConsoleState, ConsoleView};
