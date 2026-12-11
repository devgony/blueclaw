#!/usr/bin/env bash
# Starts a release: raises the version in Cargo.toml and Cargo.lock and writes
# release-notes/v<version>.md, to be filled in before the release.
#
#   packaging/prepare-release.sh major|minor|patch
#
# Prints the new version and nothing else on stdout. The "Prepare release"
# workflow runs this and opens a pull request with the result.
set -euo pipefail
cd "$(dirname "$0")/.."

current=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
[[ $current =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] || {
    echo "unexpected version in Cargo.toml: '$current'" >&2
    exit 1
}
major=${BASH_REMATCH[1]} minor=${BASH_REMATCH[2]} patch=${BASH_REMATCH[3]}
case "${1:-}" in
major) next="$((major + 1)).0.0" ;;
minor) next="$major.$((minor + 1)).0" ;;
patch) next="$major.$minor.$((patch + 1))" ;;
*)
    echo "usage: $0 major|minor|patch" >&2
    exit 2
    ;;
esac

notes="release-notes/v$next.md"
[ ! -e "$notes" ] || {
    echo "$notes already exists" >&2
    exit 1
}
if git rev-parse -q --verify "refs/tags/v$next" >/dev/null; then
    echo "tag v$next already exists" >&2
    exit 1
fi

# The package's own entry in each file, and nothing else.
sed -i.bak '/^\[package\]/,/^\[/s/^version = ".*"/version = "'"$next"'"/' Cargo.toml
sed -i.bak '/^name = "blueclaw"$/{n;s/^version = ".*"/version = "'"$next"'"/;}' Cargo.lock
rm Cargo.toml.bak Cargo.lock.bak
[ "$(grep -A1 '^name = "blueclaw"$' Cargo.lock | tail -1)" = "version = \"$next\"" ] || {
    echo "Cargo.lock does not name blueclaw $next" >&2
    exit 1
}

# What went in since the last release, as raw material. It sits inside an
# HTML comment, so nothing in it may end one.
previous=$(git describe --tags --abbrev=0 --match 'v[0-9]*' 2>/dev/null || true)
commits=$(git log --no-merges --format='- %s (%h)' ${previous:+"$previous"..}HEAD | sed 's/-->/--\&gt;/g')

VERSION=$next SINCE=${previous:-the first commit} COMMITS=$commits perl -pe '
    s/\{\{version\}\}/$ENV{VERSION}/g;
    s/\{\{since\}\}/$ENV{SINCE}/g;
    s/\{\{commits\}\}/$ENV{COMMITS}/g;
' release-notes/TEMPLATE.md >"$notes"

echo "$next"
