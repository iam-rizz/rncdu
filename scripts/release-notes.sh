#!/bin/sh
# Prints the section of one version from CHANGELOG.md.
#
# usage: release-notes.sh VERSION
set -eu

version=${1:?usage: release-notes.sh VERSION}
notes=$(awk -v heading="## [$version]" '
    index($0, "## [") == 1 || /^\[[^]]*\]: / { inside = index($0, heading) == 1; next }
    inside { print }
' "$(dirname "$0")/../CHANGELOG.md")
if [ -z "$notes" ]; then
    echo "release-notes.sh: CHANGELOG.md has no section for $version" >&2
    exit 1
fi
printf '%s\n' "$notes" | sed '/./,$!d'
