// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::error::Error;

/// What `build-aux/build-libmks.sh` makes.
const STATIC: [&str; 2] = ["mks-1", "dex-1"];

fn main() -> Result<(), Box<dyn Error>> {
    let library = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("libmks-1")?;
    for path in &library.link_paths {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    for name in &library.libs {
        // The path alone is not enough, because the linker may find the
        // distro's libdex first, and that one can lack what libmks needs.
        let file = format!("lib{name}.a");
        let is_ours = STATIC.contains(&name.as_str())
            && library.link_paths.iter().any(|path| path.join(&file).exists());
        let kind = if is_ours { "static=" } else { "" };
        println!("cargo:rustc-link-lib={kind}{name}");
    }
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    Ok(())
}
