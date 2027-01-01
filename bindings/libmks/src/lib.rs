// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Bindings for the part of libmks that the app uses. `README.md` in the
//! folder above says how `auto` and `libmks-sys` are generated.

#[allow(clippy::all, unused_imports, mismatched_lifetime_syntaxes)]
#[rustfmt::skip]
mod auto;
mod screen;

pub use auto::*;
pub mod prelude {
    pub use crate::auto::traits::*;
}
pub use ffi;

/// Must be called after GTK is initialised and before anything else here.
pub fn init() {
    gtk::init().expect("GTK");
    unsafe extern "C" {
        fn dex_init();
    }
    // SAFETY: both can be called several times, on the main thread, which
    // `gtk::init` checked. libmks needs libdex, but does not initialise it.
    unsafe {
        dex_init();
        ffi::mks_init();
    }
}
