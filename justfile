# Tasks for blueclaw: the tray app, and keyboard firmware built with its module.
# `just` lists them. Settings are overridden per run (`just shield=corne_left
# firmware`) or, for the two paths, with the environment variables named below.

# ZMK config repository of the keyboard to build firmware for.
zmk_config := env("BLUECLAW_ZMK_CONFIG", "../zmk-urchin")
# West workspace of the firmware builds. ZMK and Zephyr are fetched into it once.
fw_dir := env("BLUECLAW_FW_DIR", home_directory() / ".cache/blueclaw-fw")
# The half the computer connects to (the central one): the only half that takes the module.
shield := "cradio_left"
board := "nice_nano//zmk"
# Where a nice!nano in bootloader mode is mounted on macOS.
bootloader := "/Volumes/NICENANO"
zmk_image := "zmkfirmware/zmk-build-arm:stable"

[private]
default:
    @just --list --unsorted

# Run the tray app from source.
[group('app')]
run:
    cargo run

# Print what the connected keyboards report, then watch them for SECONDS.
[group('app')]
probe seconds="10":
    cargo run -- probe {{seconds}}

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
    cargo run --example icons -- sheet {{out}}

# Build the app to install (needs `cargo install cargo-packager --locked`).
[group('app')]
bundle:
    cargo build --release
    cargo packager --release {{ if os() == "macos" { "--formats app" } else { "" } }}

# The firmware is built in ZMK's own build container, so Docker must be running.
[private]
docker:
    @docker info > /dev/null 2>&1 || { echo "Docker is not running: start it, then run this again" >&2; exit 1; }

# Fetch ZMK and Zephyr into the firmware workspace: once, and again to move to the latest ZMK.
[group('firmware')]
firmware-setup: docker
    #!/usr/bin/env bash
    set -euo pipefail
    [ -f "{{zmk_config}}/config/west.yml" ] || { echo "no ZMK config repository at {{zmk_config}}: pass zmk_config=<path> or set BLUECLAW_ZMK_CONFIG" >&2; exit 1; }
    config=$(cd "{{zmk_config}}" && pwd)
    mkdir -p "{{fw_dir}}/config"
    workspace=$(cd "{{fw_dir}}" && pwd)
    # West takes the list of repositories to fetch from the keyboard's own manifest.
    cp "$config/config/west.yml" "$workspace/config/west.yml"
    docker run --rm -v "$workspace":/work -w /work {{zmk_image}} bash -ec '
        [ -d .west ] || west init -l config
        west update --fetch-opt=--filter=tree:0
    '

# Build the central half's firmware with the blueclaw module. CMAKE_ARGS are passed on, e.g. -DCONFIG_ZMK_USB_LOGGING=y.
[group('firmware')]
firmware *cmake_args: docker
    #!/usr/bin/env bash
    set -euo pipefail
    [ -d "{{fw_dir}}/.west" ] || { echo "no firmware workspace at {{fw_dir}}: run \`just firmware-setup\` first" >&2; exit 1; }
    [ -d "{{zmk_config}}/config" ] || { echo "no ZMK config repository at {{zmk_config}}: pass zmk_config=<path> or set BLUECLAW_ZMK_CONFIG" >&2; exit 1; }
    config=$(cd "{{zmk_config}}" && pwd)
    workspace=$(cd "{{fw_dir}}" && pwd)
    shield="{{shield}}"
    out="build/${shield%% *}"
    # A config repository that is a Zephyr module itself (boards or code of its
    # own) is built in as one, as ZMK's GitHub workflow does.
    modules=/blueclaw
    if [ -f "$config/zephyr/module.yml" ]; then modules="/zmk-config;/blueclaw"; fi
    docker run --rm \
        -v "$workspace":/work -v "$config":/zmk-config:ro -v "{{justfile_directory()}}":/blueclaw:ro -w /work \
        -e BOARD="{{board}}" -e SHIELD="$shield" -e MODULES="$modules" -e OUT="$out" \
        {{zmk_image}} bash -ec '
            west zephyr-export > /dev/null
            west build -p -s zmk/app -d "$OUT" -b "$BOARD" -- \
                "-DSHIELD=$SHIELD" -DZMK_CONFIG=/zmk-config/config "-DZMK_EXTRA_MODULES=$MODULES" \
                -DCONFIG_ZMK_BLUECLAW=y "$@"
        ' build {{cmake_args}}
    echo "firmware: $workspace/$out/zephyr/zmk.uf2"

# Copy the built firmware to a board in bootloader mode (double-tap its reset button).
[group('firmware')]
[macos]
[confirm("Flash the board in bootloader mode? It must be the central half: the firmware of one half does not work on the other. [y/N]")]
flash:
    #!/usr/bin/env bash
    set -euo pipefail
    shield="{{shield}}"
    firmware="{{fw_dir}}/build/${shield%% *}/zephyr/zmk.uf2"
    [ -f "$firmware" ] || { echo "no firmware at $firmware: run \`just firmware\` first" >&2; exit 1; }
    [ -f "{{bootloader}}/INFO_UF2.TXT" ] || { echo "no board in bootloader mode at {{bootloader}}" >&2; exit 1; }
    # The board restarts the moment the last block arrives, which cp reports as
    # an I/O error. What tells success is the volume going away.
    cp "$firmware" "{{bootloader}}/" 2> /dev/null || true
    for _ in $(seq 20); do
        [ -d "{{bootloader}}" ] || { echo "flashed: the board restarted with the new firmware"; exit 0; }
        sleep 0.5
    done
    echo "the board is still in bootloader mode: the firmware was not taken" >&2
    exit 1
