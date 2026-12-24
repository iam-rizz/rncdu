#!/bin/sh
# Installs the packages in a directory on several distributions and runs rncdu, with
# the commands from the README. The containers have no network.
#
# usage: test-packages.sh DIRECTORY [KIND=IMAGE ...]
#
# KIND is deb, rpm or pacman. Only tests the architecture of this machine.
set -eu

dir=$(realpath "$1")
shift
if [ $# -eq 0 ]; then
    set -- deb=debian:stable-slim deb=ubuntu:latest rpm=fedora:latest pacman=archlinux:base
fi
case $(uname -m) in
    x86_64) deb=amd64 rpm=x86_64 ;;
    aarch64) deb=arm64 rpm=aarch64 ;;
esac

for test in "$@"; do
    case $test in
        deb=*) install="apt-get install -y /dist/*_$deb.deb" remove="apt-get remove -y rncdu" ;;
        rpm=*) install="dnf install -y --disablerepo='*' /dist/*.$rpm.rpm" remove="dnf remove -y rncdu" ;;
        pacman=*) install="pacman -U --noconfirm /dist/*-$rpm.pkg.tar.zst" remove="pacman -R --noconfirm rncdu" ;;
        *) echo "test-packages.sh: unknown kind in $test" >&2; exit 2 ;;
    esac
    echo "== $test"
    docker run --rm --network none --entrypoint sh -v "$dir:/dist:ro" "${test#*=}" -ec "
        ($install) >/dev/null
        rncdu --version
        rncdu /usr
        ($remove) >/dev/null
        test ! -e /usr/bin/rncdu
    "
done
