#!/usr/bin/env bash
# Builds this OS's release artifact into dist/:
#
#   macOS    blueclaw-<version>-macos-universal.zip    the .app, for Apple silicon and Intel
#   Windows  blueclaw-<version>-windows-x64-setup.exe  the installer (run from Git Bash)
#
# Needs cargo-packager (`cargo install cargo-packager --locked`) and, on
# macOS, both Rust targets (`rustup target add aarch64-apple-darwin x86_64-apple-darwin`).
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
[ -n "$version" ] || { echo "no package version in Cargo.toml" >&2; exit 1; }
rm -rf dist
mkdir dist

case "$(uname -s)" in
Darwin)
    targets=(aarch64-apple-darwin x86_64-apple-darwin)
    binaries=()
    for target in "${targets[@]}"; do
        cargo build --release --locked --target "$target"
        binaries+=("target/$target/release/blueclaw")
    done
    # The packager takes the executable from target/release.
    mkdir -p target/release
    lipo -create -output target/release/blueclaw "${binaries[@]}"
    rm -rf target/release/blueclaw.app
    cargo packager --release --formats app
    app=target/release/blueclaw.app
    # Not a Developer ID: an ad-hoc signature only seals the bundle, which
    # Apple silicon requires before it runs anything.
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
    ditto -c -k --keepParent "$app" "dist/blueclaw-$version-macos-universal.zip"
    ;;
MINGW* | MSYS* | CYGWIN*)
    cargo build --release --locked
    rm -f target/release/*-setup.exe
    cargo packager --release --formats nsis
    # Named for x64: an installer built for another architecture must not pass for it.
    cp target/release/*_x64-setup.exe "dist/blueclaw-$version-windows-x64-setup.exe"
    ;;
*)
    echo "no release artifact for $(uname -s)" >&2
    exit 1
    ;;
esac

ls -l dist
