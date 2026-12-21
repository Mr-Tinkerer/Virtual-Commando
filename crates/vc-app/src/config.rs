// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Names and paths. Meson sets the `VC_*` build variables. A plain
//! `cargo build` falls back to the usual install paths.

use std::path::PathBuf;

pub const APP_ID: &str = "io.github.Mr_Tinkerer.VirtualCommando";
pub const RESOURCE_BASE_PATH: &str = "/io/github/Mr_Tinkerer/VirtualCommando";
pub const GETTEXT_PACKAGE: &str = "virtual-commando";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const LOCALE_DIR: &str = match option_env!("VC_LOCALE_DIR") {
    Some(dir) => dir,
    None => "/usr/share/locale",
};
const PKG_DATA_DIR: &str = match option_env!("VC_PKG_DATA_DIR") {
    Some(dir) => dir,
    None => "/usr/share/virtual-commando",
};

/// The compiled GResource bundle. `meson devenv` sets
/// `VIRTUAL_COMMANDO_RESOURCES` to use the one in the build folder.
pub fn resource_file() -> PathBuf {
    std::env::var_os("VIRTUAL_COMMANDO_RESOURCES").map_or_else(
        || PathBuf::from(PKG_DATA_DIR).join("virtual-commando.gresource"),
        PathBuf::from,
    )
}
