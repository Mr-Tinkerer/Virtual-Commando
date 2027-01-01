# Virtual Commando · 05 · License

**Status:** Decided: GPL-3.0-or-later (chosen 2026-12-21)
**Date:** 2026-12-21

> This is a practical engineering summary, not legal advice. License compatibility follows the Free Software Foundation's published positions, which most Linux distributions also follow.

## Short answer

**Use GPL-3.0-or-later.** It's the GPLv2 idea (anyone can use, change and share the app, but changed versions must stay open) updated for today. Every planned dependency is compatible with it, including two that **plain GPLv2 ("GPL-2.0-only") cannot use**: the VTE terminal widget and the `rmcp` MCP crate.

If you want to stay as close to GPLv2 as possible, **GPL-2.0-or-later** also works. Avoid **GPL-2.0-only**.

## Why GPL-2.0-only doesn't work here

Two planned dependencies use licenses that the FSF says can't be combined with "GPLv2 only" code:

| Dependency | Used for | License | Problem with GPL-2.0-only |
|---|---|---|---|
| VTE (`vte4` crate wraps the C library) | Serial and text consoles (feature list, section 5) | C library: **LGPL-3.0-or-later**. Rust binding: MIT. | LGPLv3 code can only be combined with GPLv3-compatible code. GPLv2-only isn't. |
| `rmcp` (official Rust MCP SDK) | Planned MCP server | **Apache-2.0** only | Apache-2.0's patent and indemnity terms are "extra restrictions" under GPLv2, so they're incompatible. Fine with GPLv3. |

You could drop both, but that costs the serial console and the MCP feature, and it rules out any future Apache-2.0-only crate (common in Rust). GPL-2.0-or-later or GPL-3.0-or-later avoids the problem entirely.

## Dependency check (2026-12-21)

Crate licenses are from crates.io (latest version). C library licenses are from their source repositories.

| Dependency | License | GPL-2.0-only | GPL-2.0-or-later | GPL-3.0-or-later |
|---|---|---|---|---|
| libvirt (C library) | LGPL-2.1-or-later | OK | OK | OK |
| `virt` crate 0.5.0 (libvirt Rust bindings) | LGPL-2.1 | OK | OK | OK |
| GTK 4 | LGPL-2.1-or-later | OK | OK | OK |
| libadwaita | LGPL-2.1-or-later | OK | OK | OK |
| `gtk4` 0.11, `libadwaita` 0.9, `glib`/`gio` 0.22 crates | MIT | OK | OK | OK |
| libmks (local console) and libdex, both built into the app from source | LGPL-2.1-or-later | OK | OK | OK |
| spice-gtk / `spice-client-glib` (remote console) | LGPL-2.1-or-later | OK | OK | OK |
| usbredir (via spice-gtk) | LGPL-2.1-or-later (libraries) | OK | OK | OK |
| libosinfo (OS detection) | LGPL-2.1-or-later | OK | OK | OK |
| VTE (C library) | **LGPL-3.0-or-later** | **No** | OK* | OK |
| `vte4` crate 0.10 | MIT | OK | OK | OK |
| `rmcp` 3.16 (MCP server) | **Apache-2.0** | **No** | OK* | OK |
| `gbm` 0.18 crate and Mesa's libgbm | MIT | OK | OK | OK |
| `quick-xml` 0.43 | MIT | OK | OK | OK |
| `serde`, `anyhow`, `thiserror` | MIT OR Apache-2.0 | OK (use MIT) | OK | OK |
| `async-channel`, `tokio`, `zbus`, `tracing`, `qemu-display` | MIT / MIT OR Apache-2.0 | OK | OK | OK |
| Rust standard library | MIT OR Apache-2.0 | OK | OK | OK |

\* With GPL-2.0-or-later, the source stays GPLv2+, but a build that includes VTE or `rmcp` is effectively distributed under GPLv3 terms. That's allowed and normal (many GNOME apps work this way).

**Run as separate programs, not linked, so they don't affect our license:** QEMU, `qemu-img`, `virt-v2v`, `virt-install`-style tools, OpenSSH, polkit, libvirtd/virtqemud. Downloading the virtio-win ISO at runtime also doesn't make it part of our app.

**Unchecked so far:** transitive crates (the crates our crates pull in). Rust crates are almost all MIT, Apache-2.0, BSD or similar, which GPL-3.0-or-later accepts. We'll enforce this with `cargo-deny` (see "Enforcement").

## The options compared

| License | Copyleft (changes must stay open) | Works with all planned deps | Can copy virt-manager code (GPL-2.0-or-later) | Patent protection | Notes |
|---|---|---|---|---|---|
| **GPL-3.0-or-later** (recommended) | Yes | **Yes** | Yes | Yes, explicit patent grant | Modern GPL. Accepts Apache-2.0 and LGPLv3. Used by GNOME Terminal, GNOME Builder and most newer GNOME apps. |
| GPL-2.0-or-later | Yes | Yes (builds become GPLv3 in practice) | Yes | No explicit grant | Same license as virt-manager. Keeps the option of a GPLv2 build if you ever drop VTE and `rmcp`. |
| GPL-2.0-only | Yes | **No** (VTE, `rmcp`) | **No.** You'd have to remove the "or later" from copied code, which you can't do for others' work. | No | Linux kernel's license. Too restrictive for this stack. |
| AGPL-3.0-or-later | Yes, also for network use | Yes | Yes | Yes | Aimed at web services. Adds nothing for a desktop app. |
| LGPL-2.1/3.0-or-later | Weak (only the library itself) | Yes | **No** for copied code | v3 only | Suits libraries. A possible later choice for `virtual-commando-core` if you want others to build on it. |
| MPL-2.0 | Per-file | Mostly, but VTE and virt-manager code would force GPL anyway | **No** | Yes | Middle ground. Less protection than GPL. |
| MIT / Apache-2.0 | No | Yes | **No** | Apache only | Anyone could ship a closed fork. Doesn't match "like GPLv2". |

### Why GPL-3.0-or-later over GPL-2.0-or-later

Both are fine. GPL-3.0-or-later wins narrowly because:

1. **The shipped app is GPLv3 anyway.** Once VTE and `rmcp` are in, every build is effectively GPLv3. Saying so up front is clearer for users and packagers.
2. **Patent grant and Apache-2.0 compatibility.** You won't have to check each new Rust crate for an Apache-2.0-only license.
3. **You can still use virt-manager code.** virt-manager is GPL-2.0-or-later, so its code can be copied into a GPL-3.0-or-later project (keep its copyright notices).

Pick **GPL-2.0-or-later** instead if you specifically want the same license as virt-manager. The practical difference for users is small.

**"or later" matters.** It lets the project move to a future GPL version without asking every contributor. Use the SPDX identifier `GPL-3.0-or-later`, not `GPL-3.0-only`.

## Logos, icons and other non-code files

The GPL covers our code. Artwork and trademarks are separate:

- **OS logos (Ubuntu, Fedora, Debian, Arch, Kali, Alpine, and so on).** These are **trademarks**, whatever their file license. Showing a distro's logo to identify that OS is generally accepted (virt-manager, GNOME Boxes and VMware do it), but each project has its own trademark policy, and some file licenses don't fit GPL. Plan:
  - **Ship none of them** (decided 2026-12-31), not in the repository's app data, the packages or the release tarball, whatever their license. The user downloads them with one click from [Dashboard Icons](https://github.com/homarr-labs/dashboard-icons), or from the project's own site if it isn't there (doc 03 §2.1), so we never redistribute one. The collection is Apache-2.0, which covers its files and not the trademarks.
  - Use each logo only to identify its OS, unmodified, and never in our own branding.
  - Until the download, and for every OS that isn't on the list, show our own letter tile, or our own window tile for Windows.
  - The app shows the logos of all systems, including Windows and Ubuntu, also where the owner's policy asks for permission (decided 2026-12-31). Policies aren't checked logo by logo.
  - The SVGs in `planning/mockups/src/logos/` are for mockups only and never go into a package.
- **Our own icons and artwork** (app icon, device icons): **CC-BY-SA-4.0**, which can be used in GPLv3 projects. Or simply GPL-3.0-or-later.
- **Icon themes from GNOME** (Adwaita symbolic icons): LGPL-3.0 or CC-BY-SA-3.0. Fine with GPL-3.0-or-later.
- **Documentation:** CC-BY-SA-4.0 or GPL-3.0-or-later.
- **Unattended-install templates** (kickstart, preseed, autounattend): our own, GPL-3.0-or-later. If we adapt any from virt-manager or libosinfo (osinfo-db is GPL-2.0-or-later), keep their notices.
- **App name "Virtual Commando":** do a quick trademark search before publishing.

## Enforcement and setup

When the repository is created:

1. Add `LICENSE` with the full GPL-3.0 text, and `license = "GPL-3.0-or-later"` in every `Cargo.toml`.
2. Follow the [REUSE](https://reuse.software/) layout: an SPDX header in each source file (`SPDX-License-Identifier: GPL-3.0-or-later`) and a `LICENSES/` folder. `reuse lint` checks it in CI.
3. Add `cargo-deny` with an allow-list (MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, Unicode-3.0, MPL-2.0, LGPL-2.1-or-later, LGPL-3.0-or-later, GPL-2.0-or-later, GPL-3.0-or-later). CI fails if a crate with any other license sneaks in. Three crates have their own exceptions: `target-lexicon` (Apache-2.0 WITH LLVM-exception), which gtk4-rs uses only while building, and `virt` and `virt-sys`, which are listed as LGPL-2.1 (see the table above).
4. Contributors: no CLA and no DCO sign-off (decided 2026-12-23). `CONTRIBUTING.md` says that contributions are released under the project's license, and that the contributor has the right to submit them.
5. Metainfo file: `<project_license>GPL-3.0-or-later</project_license>`, and `<metadata_license>CC0-1.0</metadata_license>` as AppStream requires.

6. Credits screen (M9, doc 03 §3.14): names every third-party library, crate, program and asset with its license. MIT, BSD and Apache-2.0 ask for their notices to come with binaries too, so it has the full texts. CI fails when a dependency is missing from it.

## Decision

**Decided 2026-12-21:** GPL-3.0-or-later (SPDX `GPL-3.0-or-later`).

## Sources

- [FSF: license compatibility list](https://www.gnu.org/licenses/license-list.html) (Apache-2.0 and LGPLv3 vs GPLv2)
- [Apache: GPL compatibility](https://www.apache.org/licenses/GPL-compatibility.html)
- [VTE source](https://github.com/GNOME/vte) (LGPL-3.0-or-later)
- [libmks](https://github.com/GNOME/libmks), [libadwaita](https://github.com/GNOME/libadwaita), [GTK](https://github.com/GNOME/gtk) (LGPL-2.1-or-later)
- [libosinfo](https://gitlab.com/libosinfo/libosinfo), [spice-gtk](https://gitlab.freedesktop.org/spice/spice-gtk) (LGPL-2.1-or-later)
- [crates.io](https://crates.io): `virt`, `gtk4`, `libadwaita`, `vte4`, `rmcp`, `quick-xml`, `serde` license fields
- [virt-manager](https://github.com/virt-manager/virt-manager) (GPL-2.0-or-later)
- [REUSE](https://reuse.software/), [cargo-deny](https://embarkstudios.github.io/cargo-deny/)
