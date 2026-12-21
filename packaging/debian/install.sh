#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
# Runs in the clean container. See packaging/build.sh.
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -yq --no-install-recommends /out/virtual-commando_*.deb \
    dbus libglib2.0-bin x11-utils xvfb
