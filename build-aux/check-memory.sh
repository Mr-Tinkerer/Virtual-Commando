#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Looks for memory errors around the unsafe code of the libvirt provider.
# Needs a nightly Rust with the rust-src and miri components, and
# llvm-symbolizer.
# Usage: check-memory.sh asan|miri
set -euo pipefail

cd "$(dirname "$0")/.."
target=$(rustc -vV | sed -n 's/^host: //p')

case $1 in
    asan)
        ASAN_SYMBOLIZER_PATH=$(command -v llvm-symbolizer)
        export ASAN_SYMBOLIZER_PATH
        export RUSTFLAGS=-Zsanitizer=address
        export LSAN_OPTIONS=suppressions=$PWD/build-aux/lsan.supp
        cargo test -Zbuild-std --target "$target" --locked --package virtual-commando-libvirt
        ;;
    miri)
        # Miri cannot call libvirt, so it only runs the tests that do not.
        cargo miri test --locked --package virtual-commando-libvirt --lib miri_
        ;;
    *) echo "Unknown check: $1" >&2; exit 2 ;;
esac
