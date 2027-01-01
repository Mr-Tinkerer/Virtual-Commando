#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Generates the bindings of libmks again, for example after its commit in
# subprojects/libmks.wrap changed. GIR is the program from
# https://github.com/gtk-rs/gir, GIR_FILES a copy of
# https://github.com/gtk-rs/gir-files, and MKS_GIR the Mks-1.gir that libmks
# builds with -Dintrospection=enabled.
# Usage: generate.sh GIR GIR_FILES MKS_GIR
set -eu

gir=$(realpath "$1") gir_files=$(realpath "$2") mks_gir=$(realpath "$3")
bindings=$(realpath "$(dirname "$0")")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

# The paths end up in the generated files.
ln -s "$gir_files" gir-files
mkdir trimmed sys safe
python3 -I "$bindings/trim-gir.py" "$mks_gir" trimmed/Mks-1.gir

"$gir" -c "$bindings/libmks-sys/Gir.toml" -d gir-files -d trimmed -o sys
cp sys/src/lib.rs "$bindings/libmks-sys/src/lib.rs"

"$gir" -c "$bindings/libmks/Gir.toml" -d gir-files -d trimmed -o safe
rm -rf "$bindings/libmks/src/auto"
cp -r safe/src/auto "$bindings/libmks/src/auto"
