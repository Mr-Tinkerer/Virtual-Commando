// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Words that several places have to spell the same way.

use gettextrs::gettext;

pub fn networks() -> String {
    gettext("Networks")
}

pub fn storage() -> String {
    gettext("Storage")
}
