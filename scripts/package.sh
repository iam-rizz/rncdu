#!/bin/sh
# Turns a static binary into a tarball and packages for apt, dnf and pacman.
#
# usage: package.sh VERSION TARGET BINARY OUTPUT_DIRECTORY
#
# TARGET is a Rust target such as x86_64-unknown-linux-musl. Needs nfpm.
set -eu

if [ $# -ne 4 ]; then
    sed -n '4s/^# //p' "$0" >&2
    exit 2
fi
version=$1 target=$2 binary=$(realpath "$3")
mkdir -p "$4"
out=$(realpath "$4")
cd "$(dirname "$0")/.."

case $target in
    x86_64-*) arch=amd64 ;;
    aarch64-*) arch=arm64 ;;
    *) echo "package.sh: unsupported target $target" >&2; exit 1 ;;
esac

name=rncdu-$version-$target
staging=$(mktemp -d)
trap 'rm -r "$staging"' EXIT
mkdir "$staging/$name"
install -m755 "$binary" "$staging/$name/rncdu"
install -m644 README.md CHANGELOG.md LICENSE "$staging/$name/"
tar -C "$staging" --owner=0 --group=0 --numeric-owner -czf "$out/$name.tar.gz" "$name"

export VERSION="$version" ARCH="$arch" BINARY="$binary"
for packager in deb rpm archlinux; do
    nfpm package --config packaging/nfpm.yaml --packager "$packager" --target "$out/"
done
