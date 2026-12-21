# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
ARG BASE=fedora:latest
FROM $BASE
COPY virtual-commando.spec /tmp/
RUN dnf install -y rpm-build 'dnf-command(builddep)' && dnf builddep -y /tmp/virtual-commando.spec
