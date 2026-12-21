#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
# Runs in the clean container. See packaging/build.sh.
set -euo pipefail

dnf install -y --setopt=install_weak_deps=False /out/virtual-commando-*.rpm \
    dbus-daemon glib2 xorg-x11-server-Xvfb /usr/bin/xwininfo
