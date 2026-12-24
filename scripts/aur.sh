#!/bin/sh
# Prepares the AUR packages for a published release: sets the version, downloads the
# sources for their checksums and writes .SRCINFO. Needs pacman-contrib.
#
# usage: aur.sh VERSION
#
# The results are in target/aur/, one directory for each AUR repository.
set -eu

version=${1:?usage: aur.sh VERSION}
cd "$(dirname "$0")/.."
for package in rncdu rncdu-bin; do
    out=target/aur/$package
    mkdir -p "$out"
    sed -e "s/^pkgver=.*/pkgver=$version/" -e 's/ *# Filled in by .*//' \
        "packaging/aur/$package/PKGBUILD" > "$out/PKGBUILD"
    (
        cd "$out"
        updpkgsums
        makepkg --printsrcinfo > .SRCINFO
        if grep SKIP .SRCINFO; then
            echo "aur.sh: $package has a source without a checksum" >&2
            exit 1
        fi
    )
done
