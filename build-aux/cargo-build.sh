#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Builds the app with Cargo and copies the binary to where Meson expects it.
# Usage: cargo-build.sh CARGO SOURCE_DIR TARGET_DIR PROFILE OUTPUT
set -eu

cargo=$1 source_dir=$2 target_dir=$3 profile=$4 output=$5

# Cargo reads .cargo/config.toml from the current folder, and release tarballs
# use it to point at the vendored crates.
output=$(realpath "$output")
cd "$source_dir"
"$cargo" build --locked --package virtual-commando --profile "$profile" --target-dir "$target_dir"

# Cargo calls the 'dev' profile's folder 'debug'.
[ "$profile" = dev ] && profile=debug
cp "$target_dir/$profile/virtual-commando" "$output"
