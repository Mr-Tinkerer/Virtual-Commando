#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Run by `meson install`. A running polkit does not see the text for the
# password dialog if its folder is new, as it often is under /usr/local.
# Packages install into DESTDIR and do not need this.
set -eu

if [ -n "${DESTDIR:-}" ] || [ "$(id -u)" -ne 0 ] || ! command -v systemctl >/dev/null; then
    exit 0
fi
systemctl try-reload-or-restart polkit.service 2>/dev/null ||
    echo 'Restart the computer, so that the password dialog can say what it is for.'
