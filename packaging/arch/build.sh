#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
# Runs in the build container. See packaging/build.sh.
set -euo pipefail

install -d -o builder /work
cp /recipe/PKGBUILD /in/virtual-commando-*.tar.xz /work/
# makepkg refuses to run as root.
cd /work
su builder -c 'makepkg --noconfirm'
rm -f /work/*-debug-*.pkg.tar.zst
cp /work/*.pkg.tar.zst /out/
