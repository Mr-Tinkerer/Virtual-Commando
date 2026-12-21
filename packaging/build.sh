#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Builds a native package from a release tarball in a container without network
# access, then installs it in a clean container and runs the smoke test.
# Needs Docker. BASE_IMAGE overrides the distro image.
# Usage: packaging/build.sh debian|ubuntu|fedora|arch TARBALL OUTPUT_DIR
set -euo pipefail

distro=$1 tarball=$(realpath "$2")
mkdir -p "$3"
output=$(realpath "$3")
root=$(realpath "$(dirname "$0")/..")

recipe=$distro
case $distro in
    debian) base=debian:trixie recipe=debian ;;
    ubuntu) base=ubuntu:26.04 recipe=debian ;;
    fedora) base=fedora:latest ;;
    arch) base=archlinux:latest ;;
    *) echo "Unknown distro: $distro" >&2; exit 2 ;;
esac
base=${BASE_IMAGE:-$base}
image=virtual-commando-build-$distro

echo "== Installing build dependencies ($base)"
docker build --network host --build-arg BASE="$base" --tag "$image" "$root/packaging/$recipe"

echo "== Building offline"
docker run --rm --network none \
    -v "$tarball:/in/$(basename "$tarball"):ro" -v "$root/packaging/$recipe:/recipe:ro" -v "$output:/out" \
    "$image" bash /recipe/build.sh

echo "== Installing in a clean container"
docker run --rm --network host \
    -v "$root/packaging/$recipe:/recipe:ro" -v "$root/build-aux/smoke-test.sh:/smoke-test.sh:ro" -v "$output:/out:ro" \
    "$base" bash -c 'bash /recipe/install.sh && /smoke-test.sh'
