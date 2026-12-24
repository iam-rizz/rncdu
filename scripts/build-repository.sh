#!/bin/sh
# Builds signed repositories for apt, dnf and pacman from the packages of a release.
# The result is a static site for https://iam-rizz.github.io/rncdu.
#
# usage: build-repository.sh PACKAGE_DIRECTORY OUTPUT_DIRECTORY
#
# The signing key must be in the GnuPG keyring, and its passphrase in GPG_PASSPHRASE.
# SIGNING_KEY selects another key, for tests. Needs these packages from Ubuntu:
# apt-utils createrepo-c libarchive-tools makepkg pacman-package-manager rpm
set -eu

if [ $# -ne 2 ]; then
    sed -n '5s/^# //p' "$0" >&2
    exit 2
fi
packages=$(realpath "$1")
mkdir "$2"
out=$(realpath "$2")
cd "$(dirname "$0")/.."
key=${SIGNING_KEY:-2DBD1B323E6472281FB61553BFB96C3ED2B2B63A}

sign() {
    gpg --batch --yes --local-user "$key" "$@"
}

# The agent remembers the passphrase, so the commands below do not ask for it.
printf '%s' "${GPG_PASSPHRASE:-}" |
    sign --pinentry-mode loopback --passphrase-fd 0 --output /dev/null --detach-sign "$0"

cp packaging/repository/index.html "$out/"
gpg --batch --armor --export "$key" > "$out/rncdu.asc"

# apt
mkdir -p "$out/deb/pool"
cp "$packages"/*.deb "$out/deb/pool/"
(
    cd "$out/deb"
    for arch in amd64 arm64; do
        dir=dists/stable/main/binary-$arch
        mkdir -p "$dir"
        apt-ftparchive --arch "$arch" packages pool > "$dir/Packages"
        grep -q '^Package: rncdu$' "$dir/Packages"
        gzip -9nk "$dir/Packages"
    done
    apt-ftparchive \
        -o APT::FTPArchive::Release::Origin=rncdu \
        -o APT::FTPArchive::Release::Label=rncdu \
        -o APT::FTPArchive::Release::Suite=stable \
        -o APT::FTPArchive::Release::Codename=stable \
        -o APT::FTPArchive::Release::Components=main \
        -o APT::FTPArchive::Release::Architectures="amd64 arm64" \
        release dists/stable > Release
    mv Release dists/stable/
    sign --output dists/stable/InRelease --clearsign dists/stable/Release
    sign --output dists/stable/Release.gpg --armor --detach-sign dists/stable/Release
)

# dnf
mkdir "$out/rpm"
cp "$packages"/*.rpm packaging/repository/rncdu.repo "$out/rpm/"
rpmsign --define "__gpg $(command -v gpg)" --define "_gpg_name $key" \
    --addsign "$out"/rpm/*.rpm
# Older versions of dnf only read gzip.
createrepo_c --quiet --no-database --general-compress-type gz "$out/rpm"
sign --armor --detach-sign "$out/rpm/repodata/repomd.xml"

# pacman
for arch in x86_64 aarch64; do
    mkdir -p "$out/arch/$arch"
    cp "$packages"/*-"$arch".pkg.tar.zst "$out/arch/$arch/"
    (
        cd "$out/arch/$arch"
        for package in *.pkg.tar.zst; do
            sign --detach-sign "$package"
        done
        repo-add --quiet rncdu.db.tar.gz ./*.pkg.tar.zst
        # A static site cannot serve the symbolic links that repo-add makes.
        for db in db files; do
            rm "rncdu.$db"
            mv "rncdu.$db.tar.gz" "rncdu.$db"
            sign --detach-sign "rncdu.$db"
        done
    )
done
