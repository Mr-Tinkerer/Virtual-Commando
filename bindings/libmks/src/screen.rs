// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use glib::translate::ToGlibPtr;

use crate::{Screen, ScreenAttributes, ffi};

impl Screen {
    /// Asks the guest for another size. It does not have to follow, and nobody
    /// hears about it if the request fails.
    pub fn configure(&self, attributes: &ScreenAttributes) {
        // SAFETY: libmks takes over the copy, and allows no callback.
        unsafe {
            ffi::mks_screen_configure_async(
                self.to_glib_none().0,
                attributes.to_glib_full(),
                std::ptr::null_mut(),
                None,
                std::ptr::null_mut(),
            );
        }
    }
}
