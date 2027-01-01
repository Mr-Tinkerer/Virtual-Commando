#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Run by `meson dist`: adds the crates, libmks (Beta) and libdex to the release
# tarball, because distro builders have no network access.
set -eu

cd "$MESON_DIST_ROOT"
mkdir -p .cargo
cargo vendor --locked vendor > .cargo/config.toml

cd "$MESON_SOURCE_ROOT"
meson subprojects download libdex libmks
for name in libdex libmks; do
    cp -r "subprojects/$name" "$MESON_DIST_ROOT/subprojects/$name"
    rm -rf "$MESON_DIST_ROOT/subprojects/$name/.git"
done
