// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::fmt;

/// A picture of a VM's screen, the way the provider has it.
#[derive(Clone, PartialEq, Eq)]
pub enum Screenshot {
    /// A PNG file.
    Png(Vec<u8>),
    /// Three bytes for each pixel: red, green and blue.
    Rgb {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
}

/// A screen can show anything, so it must not get into a log.
impl fmt::Debug for Screenshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Png(data) => write!(f, "Png({} bytes)", data.len()),
            Self::Rgb { width, height, .. } => write!(f, "Rgb({width} × {height})"),
        }
    }
}
