#!/bin/sh
# Installs rncdu from the package repositories on several distributions, with the steps
# from the README.
#
# usage: test-repository.sh URL [KIND=IMAGE ...]
#
# URL is https://iam-rizz.github.io/rncdu, or a local server with the same files. KIND is
# deb, rpm or pacman.
set -eu

url=${1:?usage: test-repository.sh URL [KIND=IMAGE ...]}
shift
if [ $# -eq 0 ]; then
    set -- deb=debian:stable-slim deb=ubuntu:latest rpm=fedora:latest pacman=archlinux:base
fi
key=${SIGNING_KEY:-2DBD1B323E6472281FB61553BFB96C3ED2B2B63A}

for test in "$@"; do
    case $test in
        deb=*) install="
            apt-get update -qq
            apt-get install -qq -y ca-certificates curl
            curl -fsSLo /etc/apt/keyrings/rncdu.asc $url/rncdu.asc
            echo 'deb [signed-by=/etc/apt/keyrings/rncdu.asc] $url/deb stable main' > /etc/apt/sources.list.d/rncdu.list
            apt-get update
            apt-get install -y rncdu" ;;
        rpm=*) install="
            curl -fsSL $url/rpm/rncdu.repo | sed 's|https://iam-rizz.github.io/rncdu|$url|' > /etc/yum.repos.d/rncdu.repo
            dnf install -y --repo=rncdu rncdu" ;;
        pacman=*) install="
            pacman-key --init
            curl -fsSL $url/rncdu.asc | pacman-key --add -
            pacman-key --lsign-key $key
            printf '\n[rncdu]\nServer = $url/arch/\$arch\n' >> /etc/pacman.conf
            pacman -Sy --noconfirm rncdu" ;;
        *) echo "test-repository.sh: unknown kind in $test" >&2; exit 2 ;;
    esac
    echo "== $test"
    docker run --rm --network host --entrypoint sh "${test#*=}" -euc "$install
        rncdu --version
        rncdu /usr"
done
