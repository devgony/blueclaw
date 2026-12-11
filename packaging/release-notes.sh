#!/usr/bin/env bash
# Prints the notes of a release as they are published: release-notes/v<version>.md
# without its HTML comments and without the sections left empty.
#
#   packaging/release-notes.sh <version>
#
# Fails while the file says nothing beyond the template it started from.
set -euo pipefail
cd "$(dirname "$0")/.."

version=${1:?usage: $0 <version>}
file="release-notes/v$version.md"
[ -f "$file" ] || {
    echo "no $file" >&2
    exit 1
}

notes=$(perl -0pe '
    s/<!--.*?-->//gs;
    s/\s*\z/\n/;
    # A section with nothing under its heading but bare list markers.
    s/^## [^\n]*\n(?:[ \t]*-?[ \t]*\n)*(?=## |\z)//mg;
    s/\n{3,}/\n\n/g;
    s/\A\s+//;
    s/\s*\z/\n/;
' "$file")

written=$(printf '%s\n' "$notes" | grep -v \
    -e '^#' \
    -e '^[[:space:]]*$' \
    -e '^- No changes: keyboards do not need to be reflashed\.$' || true)
[ -n "$written" ] || {
    echo "$file is still the template: write the notes, then push again" >&2
    exit 1
}

printf '%s\n' "$notes"
