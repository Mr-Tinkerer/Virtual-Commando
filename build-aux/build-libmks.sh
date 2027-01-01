#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Builds libmks (Beta) and libdex as static libraries for the app. Distros have
# no libmks 1.0 yet, and nothing of it gets installed.
#
# Cargo finds the result with PKG_CONFIG_PATH=OUTPUT_DIR/lib/pkgconfig and
# `--features libmks`.
# Usage: build-libmks.sh OUTPUT_DIR [BUILD_TYPE]
set -eu

source_dir=$(realpath "$(dirname "$0")/..")
mkdir -p "$1"
output=$(realpath "$1") build_type=${2:-debugoptimized}

cd "$source_dir"
[ -f subprojects/libdex/meson.build ] && [ -f subprojects/libmks/meson.build ] \
    || meson subprojects download libdex libmks

export PKG_CONFIG_PATH="$output/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
build() { # NAME OPTION...
    name=$1; shift
    [ -f "$output/$name/build.ninja" ] \
        || meson setup "$output/$name" "subprojects/$name" \
            --prefix "$output" --libdir lib --buildtype "$build_type" \
            --wrap-mode nofallback \
            -Dintrospection=disabled -Dtests=false -Dvapi=false "$@"
    meson install -C "$output/$name" --quiet
}
build libdex --default-library static -Dexamples=false -Dgdbus=enabled -Dliburing=disabled -Dpygobject=false
# A patch makes it static. This option would also take a macro from it.
build libmks --default-library shared -Dsysprof=disabled
