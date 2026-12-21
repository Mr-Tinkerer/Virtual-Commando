#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
# Runs in the clean container. See packaging/build.sh.
set -euo pipefail

pacman -Syu --noconfirm --needed dbus glib2 xorg-server-xvfb xorg-xwininfo
pacman -U --noconfirm /out/virtual-commando-*.pkg.tar.zst
