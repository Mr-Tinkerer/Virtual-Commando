# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
ARG BASE=debian:trixie
FROM $BASE
ENV DEBIAN_FRONTEND=noninteractive PATH=/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
COPY debian/control /tmp/control/debian/control
# Debian 13's Rust is older than gtk4-rs needs, so use rustup there.
RUN set -e; apt-get update -q; \
    apt-get install -yq --no-install-recommends build-essential ca-certificates curl devscripts equivs fakeroot; \
    version=$(apt-cache policy cargo | sed -n 's/ *Candidate: //p'); \
    cd /tmp/control; \
    if dpkg --compare-versions "$version" lt 1.92; then \
        curl -sSf https://sh.rustup.rs -o /tmp/rustup.sh; \
        CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup \
            sh /tmp/rustup.sh -y --no-modify-path --profile minimal --default-toolchain 1.92.0; \
        echo pkg.virtual-commando.rustup > /build-profile; \
        mk-build-deps -ir -P pkg.virtual-commando.rustup -t 'apt-get -yq --no-install-recommends' debian/control; \
    else \
        mk-build-deps -ir -t 'apt-get -yq --no-install-recommends' debian/control; \
    fi
ENV RUSTUP_HOME=/usr/local/rustup
