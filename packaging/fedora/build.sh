#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
# Runs in the build container. See packaging/build.sh.
set -euo pipefail

rpmbuild -bb --define "_topdir /work" --define "_sourcedir /in" /recipe/virtual-commando.spec
cp /work/RPMS/*/virtual-commando-0*.rpm /out/
