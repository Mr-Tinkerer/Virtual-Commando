#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Creates a draft release on GitHub for a tag, with the packages and the tarball
# that CI built and the tag's section of CHANGELOG.md. If the tag already has a
# release, it gets them instead. Needs gh.
# Usage: packaging/draft-release.sh TAG ARTIFACTS_DIR
set -euo pipefail

tag=$1 artifacts=$2
version=${tag#v}
files=$(mktemp -d)
root=$(realpath "$(dirname "$0")/..")

# These names also check that the tag has the version of what was built.
cp "$artifacts/tarball/virtual-commando-$version.tar.xz" "$files/"
cp "$artifacts/package-fedora/virtual-commando-$version"-*.rpm "$files/"
cp "$artifacts/package-arch/virtual-commando-$version"-*.pkg.tar.zst "$files/"
# Both have the same name. The distros are the ones in build.sh.
for distro in debian:debian13 ubuntu:ubuntu26.04; do
    deb=$(basename "$artifacts/package-${distro%:*}/virtual-commando_$version"-*.deb)
    cp "$artifacts/package-${distro%:*}/$deb" "$files/${deb%_*}_${distro#*:}_${deb##*_}"
done

notes=$(awk -v version="$version" '/^## /{found = $2 == version; next} found' "$root/CHANGELOG.md")
[[ -n $notes ]] || { echo "CHANGELOG.md has no section for $version" >&2; exit 1; }
notes="The [README](https://github.com/$GITHUB_REPOSITORY/blob/$tag/README.md#installing) says how to install the packages.

$notes"

cd "$files"
sha256sum -- * > SHA256SUMS
cat SHA256SUMS
details=(--repo "$GITHUB_REPOSITORY" --prerelease --title "Virtual Commando $version (alpha)" --notes "$notes")
# A tag that was made on GitHub's website already has a release.
if gh release view "$tag" --repo "$GITHUB_REPOSITORY" > /dev/null 2>&1; then
    gh release upload "$tag" --repo "$GITHUB_REPOSITORY" --clobber -- *
    gh release edit "$tag" "${details[@]}"
else
    gh release create "$tag" "${details[@]}" --verify-tag --draft -- *
fi
