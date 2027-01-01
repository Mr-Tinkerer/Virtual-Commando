// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Bindings to the parts of libosinfo that the app uses. Everything in `auto`
//! is written by `gir`, see the README in the folder above.

#![allow(clippy::all)]

pub use ffi;

#[allow(unused_imports, dead_code, non_snake_case)]
mod auto;

pub use auto::*;

pub mod prelude {
    pub use crate::auto::traits::*;
    pub use glib::prelude::*;
}
