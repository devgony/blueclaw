#!/usr/bin/env bash
# Prints the Homebrew cask of a release: packaging/homebrew/blueclaw.rb with
# the version and the checksum of the macOS archive filled in.
#
#   packaging/cask.sh <version> <macOS archive>
set -euo pipefail
cd "$(dirname "$0")/.."

version=${1:?usage: $0 <version> <macOS archive>}
archive=${2:?usage: $0 <version> <macOS archive>}
sha256=$(shasum -a 256 "$archive" | cut -d' ' -f1)
[ ${#sha256} -eq 64 ] || {
    echo "no checksum for $archive" >&2
    exit 1
}

sed -e "s/@VERSION@/$version/" -e "s/@SHA256@/$sha256/" packaging/homebrew/blueclaw.rb
