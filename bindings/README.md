<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- SPDX-FileCopyrightText: 2026 Virtual Commando contributors -->

# Generated bindings

Rust bindings generated with `gir` live here (doc 04, section 2):

- `libmks/` and `libmks-sys/` are for libmks (Beta). They are not members of the workspace, because they only build where libmks does. Cargo uses them with the feature `libmks`, after `build-aux/build-libmks.sh` has built the library.
- `libosinfo/` and `libosinfo-sys/` arrive in milestone M9.

`generate.sh` makes them again, and says what it needs. Most of `libmks/src/lib.rs` and all of `libmks/src/screen.rs` are written by hand, because `gir` can't express them.
