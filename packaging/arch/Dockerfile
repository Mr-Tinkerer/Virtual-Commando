# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
ARG BASE=archlinux:latest
FROM $BASE
COPY PKGBUILD /tmp/
RUN . /tmp/PKGBUILD && pacman -Syu --noconfirm --needed base-devel "${depends[@]}" "${makedepends[@]}" "${checkdepends[@]}" \
    && useradd --create-home builder
