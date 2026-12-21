#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
# Runs in the build container. See packaging/build.sh.
set -euo pipefail

tarball=$(echo /in/virtual-commando-*.tar.xz)
version=$(basename "$tarball" .tar.xz)
version=${version#virtual-commando-}
mkdir /work
cd /work
cp "$tarball" "virtual-commando_$version.orig.tar.xz"
tar xf "$tarball"
cp -r /recipe/debian "virtual-commando-$version/"
cd "virtual-commando-$version"
profile=()
[[ -f /build-profile ]] && profile=("--build-profiles=$(< /build-profile)")
dpkg-buildpackage --build=binary --no-sign "${profile[@]}"
cp ../virtual-commando_*.deb /out/
