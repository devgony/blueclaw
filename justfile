# Tasks for blueclaw: the tray app, and keyboard firmware built with its module.
#
# `just` lists them. A setting below is changed for one run on the command
# line, before the recipe:
#
#   just shield=cradio_right firmware
#   just shield="urchin_left nice_view_adapter nice_view_gem" firmware -DSNIPPET=studio-rpc-usb-uart -DCONFIG_ZMK_STUDIO=y
#
# What a shield gets in the config repository's build.yaml (a snippet,
# cmake-args) has to be given here as well, as in the second line.

# App recipes use sh (Git Bash on Windows); firmware recipes use macOS/Linux or WSL.
set export

# ZMK config repository of the keyboard to build firmware for.
zmk_config := env("BLUECLAW_ZMK_CONFIG", "../zmk-urchin")
# West workspace of the firmware builds. ZMK and Zephyr are fetched into it once.
fw_dir := env("BLUECLAW_FW_DIR", home_directory() / ".cache/blueclaw-fw")
# The half to build. The module goes into the one the computer connects to (the central half).
shield := "cradio_left"
board := "nice_nano//zmk"
# Where a nice!nano in bootloader mode is mounted on macOS.
bootloader := "/Volumes/NICENANO"
zmk_image := "zmkfirmware/zmk-build-arm:stable"

# One last build per config checkout, board and full shield list (including add-ons).
target_key := sha256(absolute_path(zmk_config) + "\n" + board + "\n" + shield)
build_dir := "build" / (replace_regex(shield, '[^A-Za-z0-9_-]+', '_') + "-" + target_key)
repo := justfile_directory()

[private]
default:
    @just --list --unsorted

# Build the native release executable in target/release, without Docker.
[group('app')]
build:
    cargo build --release --locked

# Run the tray app from source.
[group('app')]
run:
    cargo run

# Print what the connected keyboards report, then watch them for SECONDS.
[group('app')]
probe seconds="10":
    cargo run -- probe "$seconds"

# Run the unit tests.
[group('app')]
test:
    cargo test

# Type-check the Windows build on another OS (needs `rustup target add x86_64-pc-windows-msvc`).
[group('app')]
check-windows:
    cargo check --target x86_64-pc-windows-msvc

# Draw every state of the tray icon, at every tray size, into one PNG.
[group('app')]
icons out="target/icons.png":
    cargo run --example icons -- sheet "$out"

# Build the app to install (needs `cargo install cargo-packager --locked`).
[group('app')]
bundle: build
    cargo packager --release {{ if os() == "macos" { "--formats app" } else { "" } }}

# Build what a release ships: a universal .app in a zip on macOS, an installer on Windows.
[group('app')]
dist:
    bash packaging/dist.sh

# Fetch dependencies from the keyboard's west manifest. Start Docker Desktop yourself if needed.
[group('firmware')]
[unix]
firmware-setup:
    #!/usr/bin/env bash
    set -euo pipefail
    [ -f "$zmk_config/config/west.yml" ] || { echo "no ZMK config repository at $zmk_config: pass zmk_config=<path> or set BLUECLAW_ZMK_CONFIG" >&2; exit 1; }
    config=$(cd "$zmk_config" && pwd)
    mkdir -p "$fw_dir/config"
    workspace=$(cd "$fw_dir" && pwd)
    docker run --rm -v "$workspace":/work -v "$config/config":/work/config:ro -w /work "$zmk_image" bash -ec '
        [ -d .west ] || west init -l config
        rm -f .west/blueclaw-manifest.yml
        [ "$(west config manifest.path)/$(west config manifest.file || echo west.yml)" = config/west.yml ] || { echo "not a BlueClaw firmware workspace: choose a separate fw_dir" >&2; exit 1; }
        west update --fetch-opt=--filter=tree:0
        west manifest --resolve > .west/blueclaw-manifest.tmp
        mv .west/blueclaw-manifest.tmp .west/blueclaw-manifest.yml
    '

# Build a UF2 for `board` and `shield`; pass extra CMake settings as individual -DNAME=value arguments.
[group('firmware')]
[unix]
[positional-arguments]
firmware *cmake_args:
    #!/usr/bin/env bash
    set -euo pipefail
    for arg in "$@"; do
        if [[ ! $arg =~ ^-D([A-Za-z_][A-Za-z0-9_]*)(:[A-Za-z]+)?= ]]; then
            echo "expected one -DNAME[:TYPE]=value per argument, got: $arg" >&2; exit 2
        fi
        case "${BASH_REMATCH[1]}" in
            BOARD|SHIELD|ZMK_CONFIG|ZMK_EXTRA_MODULES|CONFIG_ZMK_BLUECLAW)
                echo "target setting is fixed by the recipe: $arg (use board=, shield= or zmk_config= before firmware)" >&2; exit 2 ;;
        esac
    done
    [ -f "$zmk_config/config/west.yml" ] || { echo "no ZMK config repository at $zmk_config: pass zmk_config=<path> or set BLUECLAW_ZMK_CONFIG" >&2; exit 1; }
    [ -f "$fw_dir/.west/blueclaw-manifest.yml" ] || { echo "firmware workspace not ready at $fw_dir: run \`just firmware-setup\` first" >&2; exit 1; }
    config=$(cd "$zmk_config" && pwd)
    workspace=$(cd "$fw_dir" && pwd)
    # A config repository that is a Zephyr module itself (boards or code of its
    # own) is built in as one, as ZMK's GitHub workflow does.
    modules=/blueclaw
    if [ -f "$config/zephyr/module.yml" ]; then modules="/zmk-config;/blueclaw"; fi
    docker run --rm \
        -v "$workspace":/work -v "$config/config":/work/config:ro -v "$config":/zmk-config:ro -v "$repo":/blueclaw:ro -w /work \
        -e BOARD="$board" -e SHIELD="$shield" -e MODULES="$modules" -e OUT="$build_dir" \
        "$zmk_image" bash -eo pipefail -c '
            if [ "$(west manifest --path)" != /work/config/west.yml ] || ! west manifest --resolve | cmp -s .west/blueclaw-manifest.yml -; then
                echo "firmware manifest changed: run \`just firmware-setup\` for this config" >&2; exit 1
            fi
            west zephyr-export > /dev/null
            west build -p -s zmk/app -d "$OUT" -b "$BOARD" -- "$@" \
                "-DSHIELD=$SHIELD" -DZMK_CONFIG=/zmk-config/config "-DZMK_EXTRA_MODULES=$MODULES" \
                -DCONFIG_ZMK_BLUECLAW=y
        ' build "$@"
    options="$workspace/$build_dir/zephyr/.config"
    if grep -q '^CONFIG_ZMK_SPLIT=y' "$options" && ! grep -q '^CONFIG_ZMK_SPLIT_ROLE_CENTRAL=y' "$options"; then
        echo "note: $shield is a peripheral half, so the module is not in this firmware"
    fi
    image="$workspace/$build_dir/zephyr/zmk.uf2"
    [ -s "$image" ] || { echo "this target did not produce a UF2 image" >&2; exit 1; }
    printf 'firmware (%s, %s): %s\n' "$board" "$shield" "$image"

# Copy the last build of this target to its UF2 bootloader, after confirmation (macOS only).
[group('firmware')]
[macos]
flash:
    #!/usr/bin/env bash
    set -euo pipefail
    dir="$fw_dir/$build_dir/zephyr"
    [ -s "$dir/zmk.uf2" ] || { echo "no UF2 for $board, $shield: run \`just firmware\` first" >&2; exit 1; }
    image="$(cd "$dir" && pwd -P)/zmk.uf2"
    cd "$bootloader" 2>/dev/null || { echo "no bootloader mounted at $bootloader" >&2; exit 1; }
    destination=$(pwd -P)
    check_destination() {
        local mountpoint info
        mountpoint=$(diskutil info -plist "$destination" | plutil -extract MountPoint raw -o - -) || return 1
        [[ "$mountpoint" == "$destination" && -f INFO_UF2.TXT ]] || { echo "not a mounted UF2 bootloader: $destination" >&2; return 1; }
        for info in "${destination%/*}"/*/INFO_UF2.TXT; do
            [[ ! -f "$info" || "$info" -ef INFO_UF2.TXT ]] || { echo "more than one UF2 bootloader: leave only the intended half attached" >&2; return 1; }
        done
    }
    check_destination
    printf 'Image: %s\nTarget: %s, %s\nVolume: %s\n' "$image" "$board" "$shield" "$destination"
    grep -E '^(Model|Board-ID):' INFO_UF2.TXT || true
    read -r -p "Is this the physical half for $shield? Copy this image? [y/N] " answer || answer=
    case "$answer" in y|Y|yes|YES) ;; *) echo "not flashed"; exit 1 ;; esac
    check_destination
    if cp "$image" ./; then
        echo "UF2 copied. Verify the keyboard after it restarts."
    else
        status=$?
        echo "UF2 copy returned an error; installation is unverified. Check the keyboard before retrying." >&2
        exit "$status"
    fi
