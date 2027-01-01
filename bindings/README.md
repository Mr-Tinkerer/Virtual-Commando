<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- SPDX-FileCopyrightText: 2026 Virtual Commando contributors -->

# Generated bindings

Rust bindings generated with [`gir`](https://github.com/gtk-rs/gir) (doc 04, section 2):

- `libosinfo/` and `libosinfo-sys/` know operating systems. `vc-libvirt` uses them.
- `libmks/` and `libmks-sys/`, for libmks (Beta), arrive in milestone M12.

## Generating them again

Only `libosinfo-sys/src/lib.rs`, `libosinfo-sys/build.rs` and the files in `libosinfo/src/auto/` are generated. The rest is written by hand.

1. Build `gir`. The commit that was used last is `14e107b`.
2. Put these files into one folder: `Libosinfo-1.0.gir` (1.12) and `libxml2-2.0.gir` from your system, and `GLib-2.0.gir`, `GObject-2.0.gir`, `GModule-2.0.gir` and `Gio-2.0.gir` from [gir-files](https://github.com/gtk-rs/gir-files).
3. In `libosinfo-sys/` and in `libosinfo/`, run `gir -c Gir.toml -d <that folder> -o .`. In the first one, take back what it does to `Cargo.toml`, and delete the `tests/` that it adds.
4. Delete the files named `versions.txt`, remove the folder's name from the first lines of each file, and run `cargo fmt`.
