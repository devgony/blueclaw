# blueclaw

**Status dashboard for ZMK keyboards, especially split keyboards.**

blueclaw lives in the macOS menu bar and the Windows system tray and draws your
keyboard as a pair of crab claws. Each claw is one half of the keyboard and
fills from the bottom with that half's battery. With the optional firmware
module it also shows the active layer and the Bluetooth profile the keyboard is
typing on.

<p>
  <img src="assets/readme/charged.png" width="148" alt="Two white claws: the left one almost full, the right one half full">
  <img src="assets/readme/low.png" width="148" alt="A white left claw and a yellow, nearly empty right claw">
  <img src="assets/readme/layer.png" width="148" alt="Two white claws with the digit 2 between them">
</p>

- **Both batteries at a glance.** No clicking, no hovering; a half that runs
  low turns yellow, then red.
- **Stock ZMK is enough for batteries.** blueclaw reads the standard Bluetooth
  battery service, so a one-piece keyboard needs no firmware change and a
  split keyboard needs two lines of configuration.
- **Layer and Bluetooth profile, if you want them.** A small ZMK module adds
  them, without touching your keymap.
- **Small and native.** One Rust binary, no Electron, no dongle, no pairing of
  its own: it watches the keyboards your computer is already connected to.

## Contents

- [Getting started](#getting-started)
  - [1. Set up the keyboard firmware](#1-set-up-the-keyboard-firmware)
  - [2. Install blueclaw](#2-install-blueclaw)
  - [3. Run it](#3-run-it)
- [Reading the icon](#reading-the-icon)
- [The menu](#the-menu)
- [Settings and files](#settings-and-files)
- [Troubleshooting](#troubleshooting)
- [Building from source](#building-from-source)
- [How it works](#how-it-works)

## Getting started

You need a keyboard running [ZMK](https://zmk.dev) that is paired with your
computer over Bluetooth, and macOS 11 or later, or Windows 10 or 11 (x64).

### 1. Set up the keyboard firmware

What you add depends on what you want to see:

| You want                                   | Add to the firmware                                              |
| ------------------------------------------ | ---------------------------------------------------------------- |
| The battery of a one-piece keyboard        | Nothing.                                                         |
| The battery of both halves                 | [Two options](#battery-of-both-halves-stock-zmk) in the `.conf`. |
| The layer and the Bluetooth profile as well | The [blueclaw module](#layer-and-bluetooth-profile-the-blueclaw-module). |

Everything below is edited in your ZMK config repository, the one created from
[ZMK's template](https://zmk.dev/docs/user-setup) that GitHub Actions builds
your firmware from:

```
zmk-config/
├── build.yaml
└── config/
    ├── west.yml           ← where firmware modules are listed
    ├── <keyboard>.conf    ← where options are set, e.g. cradio.conf
    └── <keyboard>.keymap
```

`<keyboard>` is the keyboard's own name in the builds of your `build.yaml`: its
`shield:`, or the `board:` when the controller is built in, without `_left` or
`_right`, without add-on shields and without what follows the board's name.
`shield: cradio_left` and `shield: urchin_left nice_view_adapter nice_view_gem`
give `cradio.conf` and `urchin.conf`; `board: adv360pro_left//zmk` gives
`adv360pro.conf`. A `.conf` with that name applies to both halves. If your
repository has one `.conf` per half instead, edit the one of the central half.

#### Battery of both halves (stock ZMK)

A split keyboard talks to the computer through one half, the *central* half
(the left one unless you changed it). Out of the box that half reports only its
own battery. Add these two options to `config/<keyboard>.conf`:

```ini
# The central half asks the other half for its battery level...
CONFIG_ZMK_SPLIT_BLE_CENTRAL_BATTERY_LEVEL_FETCHING=y
# ...and passes it on to the computer.
CONFIG_ZMK_SPLIT_BLE_CENTRAL_BATTERY_LEVEL_PROXY=y
```

That is all blueclaw needs to fill both claws. Continue with
[Build and flash](#build-and-flash).

#### Layer and Bluetooth profile: the blueclaw module

The module adds one Bluetooth service to the keyboard, through which blueclaw
reads the highest active layer and the selected output and profile. It changes
nothing else: no behaviors, no keymap changes, no display code.

1. List the module in `config/west.yml`. The `devgony` remote and the
   `blueclaw` project are the two additions to the stock file:

   ```yaml
   manifest:
     remotes:
       - name: zmkfirmware
         url-base: https://github.com/zmkfirmware
       - name: devgony                              # added
         url-base: https://github.com/devgony       # added
     projects:
       - name: zmk
         remote: zmkfirmware
         revision: main
         import: app/west.yml
       - name: blueclaw                             # added
         remote: devgony                            # added
         revision: main                             # added
     self:
       path: config
   ```

   If your `west.yml` already lists other modules, keep them and add only the
   marked lines. `revision: main` follows the latest module; put a release tag
   there instead (for example `revision: v0.1.0`) to stay on one version.

2. Turn it on in `config/<keyboard>.conf`:

   ```ini
   CONFIG_ZMK_BLUECLAW=y
   ```

   This also turns on the two battery options above, so you do not need to add
   them yourself. On a split keyboard the service is built into the central
   half only; the option does nothing on the other half, which is why it can
   sit in the shared `.conf`.

`build.yaml` does not change. A complete example is in
[`firmware/example/config`](firmware/example/config).

The module follows ZMK's `main` branch, where `revision: main` in the manifest
above puts you. A ZMK pinned to a version from before February 2026 does not
have the functions the module calls and will not build with it.

#### Build and flash

1. Commit and push the changes. GitHub Actions builds the firmware as usual.
2. Download the firmware from the finished run and flash it the way you
   normally do. Only the central half has to be flashed; flashing both does no
   harm.

#### Pair the keyboard again

This step is easy to skip and is the usual reason for "nothing changed".
Computers remember which services a paired keyboard offers, and macOS in
particular keeps showing the old list after a firmware update.

1. On the computer, remove the keyboard from the Bluetooth settings
   ("Forget This Device" on macOS, "Remove device" on Windows).
2. On the keyboard, clear the pairing of the selected profile with the
   `&bt BT_CLR` key of your keymap.
3. Pair the keyboard with the computer again.

### 2. Install blueclaw

#### macOS

With [Homebrew](https://brew.sh):

```sh
brew install --cask devgony/tap/blueclaw
```

With [Nix](https://nixos.org) (flakes), on Apple silicon:

```sh
nix run github:devgony/blueclaw               # try it without installing
nix profile install github:devgony/blueclaw   # install it
```

The flake's package contains `bin/blueclaw` and `Applications/blueclaw.app`.
Append a tag to stay on one release: `github:devgony/blueclaw/v0.1.0`.

A Nix store path belongs to one version, so **Start at login** is not offered
for this install. Start blueclaw from your configuration instead, for example
with home-manager, `blueclaw` being this flake as an input:

```nix
launchd.agents.blueclaw = {
  enable = true;
  config = {
    ProgramArguments = [ "${blueclaw.packages.${pkgs.system}.default}/bin/blueclaw" ];
    RunAtLoad = true;
  };
};
```

By hand: download `blueclaw-<version>-macos-universal.zip` from the
[releases](https://github.com/devgony/blueclaw/releases), unzip it and move
`blueclaw.app` to Applications. blueclaw is not notarized by Apple, so macOS
refuses to open a copy downloaded in a browser until you clear its quarantine
flag (the Homebrew cask does this for you):

```sh
xattr -dr com.apple.quarantine /Applications/blueclaw.app
```

#### Windows

With [winget](https://learn.microsoft.com/windows/package-manager/winget/):

```powershell
winget install devgony.blueclaw
```

By hand, or if winget does not know the package yet: download
`blueclaw-<version>-windows-x64-setup.exe` from the
[releases](https://github.com/devgony/blueclaw/releases) and run it. The
installer is not code-signed, so SmartScreen asks for confirmation: choose
**More info**, then **Run anyway**.

### 3. Run it

1. Start blueclaw: from Applications or Spotlight on macOS (installed with Nix,
   run `blueclaw` in a terminal), from the Start menu on Windows. There is no
   window and no Dock icon; the claws appear in the menu bar or the tray.
2. On macOS, allow Bluetooth when asked. If you declined, turn it on under
   System Settings → Privacy & Security → Bluetooth.
3. On Windows, new tray icons start in the overflow area behind the **^**
   arrow. Drag the claws onto the taskbar to keep them visible.
4. Open the menu and tick **Start at login**. With Nix, use the launchd agent
   from [step 2](#2-install-blueclaw) instead.

The keyboard has to be connected to this computer: blueclaw shows the keyboards
the operating system is connected to, and does not scan for or pair with
keyboards itself.

## Reading the icon

| Icon | Meaning |
| :--: | ------- |
| <img src="assets/readme/charged.png" width="111" alt="Two white claws, partly filled"> | Each claw is one half and fills from the bottom with its battery: here the left half is at 90% and the right half at 55%. |
| <img src="assets/readme/low.png" width="111" alt="A yellow right claw"> | A half at or below 20% turns yellow. |
| <img src="assets/readme/critical.png" width="111" alt="A red right claw"> | A half at or below 10% turns red. Both limits can be changed under **Battery colors**. |
| <img src="assets/readme/layer.png" width="111" alt="The digit 2 between the claws"> | A layer other than the base layer is active, here layer 2. Needs the module, and shows only while the keyboard is typing on this computer. |
| <img src="assets/readme/other-profile.png" width="111" alt="Hollow claws with the digit 1"> | The Bluetooth profile selected on the keyboard, here profile 1, is not the one this computer is paired on. The menu tells where the keys are going. Profiles are numbered as in your keymap: `&bt BT_SEL 0` is the first. Needs the module. |
| <img src="assets/readme/no-reading.png" width="111" alt="Hollow white claws"> | A keyboard is connected, but there is no battery reading for it yet. |
| <img src="assets/readme/offline.png" width="111" alt="Dimmed hollow claws"> | No keyboard is connected. |

The icons are drawn here as on a dark menu bar, enlarged.

## The menu

The rows at the top show what the icon summarizes:

- the name of the keyboard;
- **Left** and **Right**: the charge of each half, with the value ZMK reported
  when it was corrected, whether the half is charging, and an estimate of the
  days left once enough history has been collected;
- with the module, **Selected Bluetooth profile** and where the keys are going
  (this device, another device, or USB), and the highest active **Layer**.

Below them:

| Item | What it does |
| ---- | ------------ |
| **Keyboard** | With several keyboards connected, which one the icon shows. **Most recently active** follows the keyboard that was last heard from. |
| **Claws** | Which battery is drawn as the left claw and which as the right. Use it when the central half is your right half, or with a dongle. |
| **Correct for the LiPo curve** | ZMK turns the battery voltage into a percentage along a straight line, which reads high towards empty. With this on, blueclaw shows the charge along a LiPo discharge curve instead. Turn it off for a board with a fuel gauge. |
| **Battery colors** | The levels at which a claw turns yellow and red. |
| **Show the layer on the icon** | Whether the layer number is drawn between the claws. |
| **Other half missing? Firmware setup…** | Shown while only one half reports a battery; opens ZMK's documentation of the two options from step 1. |
| **Start at login** | Starts blueclaw when you log in. Not offered when blueclaw runs from the Nix store. |

## Settings and files

The menu covers the settings; they are stored in a TOML file you can also edit.

|          | macOS                                               | Windows                                 |
| -------- | --------------------------------------------------- | --------------------------------------- |
| Settings | `~/Library/Application Support/blueclaw/config.toml` | `%APPDATA%\blueclaw\config.toml`        |
| History  | `~/Library/Application Support/blueclaw/history.tsv` | `%LOCALAPPDATA%\blueclaw\history.tsv`   |

The history is a log of battery readings, from which the days left are
estimated. Nothing leaves your computer: blueclaw makes no network connections.

## Troubleshooting

Start with the built-in diagnosis. Quit blueclaw, then run it with `probe` in a
terminal; it lists every connected keyboard with the battery levels and the
module state it reports, then watches them for 10 seconds:

```sh
/Applications/blueclaw.app/Contents/MacOS/blueclaw probe      # macOS, installed with Homebrew or by hand
blueclaw probe                                                # macOS with Nix
& "$env:LOCALAPPDATA\blueclaw\blueclaw.exe" probe             # Windows (PowerShell)
```

On macOS the terminal itself needs Bluetooth permission for this (System
Settings → Privacy & Security → Bluetooth).

**The claws stay dimmed although the keyboard works.**
The keyboard is connected by USB only, or blueclaw may not use Bluetooth:
check the permission from [step 3](#3-run-it). The keyboard must be connected
over Bluetooth, even if it is also plugged in.

**Only one claw fills.**
That is how a one-piece keyboard looks: it has one battery. On a split
keyboard, first switch the other half on and press a key on it; its claw stays
empty until the central half has heard from it. If it still does not fill, the
central half is not relaying that battery: add the
[two options](#battery-of-both-halves-stock-zmk), flash the central half and
[pair again](#pair-the-keyboard-again).

**The claws are swapped.**
Choose the other arrangement under **Claws**.

**No layer or profile after flashing the module.**
The computer is still using the service list it remembered.
[Pair the keyboard again](#pair-the-keyboard-again): remove it on the computer
*and* clear the profile on the keyboard. To check that the module is in the
firmware, look for `CONFIG_ZMK_BLUECLAW=y` in the "Kconfig file" output of the
GitHub Actions build.

**The firmware build fails in `blueclaw_gatt.c`.**
Your ZMK is older than the module expects. Set `revision: main` for `zmk` in
`west.yml`, or pin the module to a release that matches your ZMK.

**The layer does not show.**
The layer is reported only to the device the keyboard is typing on, and the
base layer (0) is never drawn. Check that **Show the layer on the icon** is
ticked.

## Building from source

```sh
git clone https://github.com/devgony/blueclaw
cd blueclaw
cargo run            # run the tray app
cargo run -- probe   # print what the connected keyboards report
cargo test
```

It builds with stable Rust. A [`justfile`](justfile) wraps the common tasks,
among them `just dist` for the archive a release ships (needs
[cargo-packager](https://github.com/crabnebula-dev/cargo-packager)) and
`just firmware` for building a keyboard's firmware with the module from this
checkout (needs Docker). `nix build` builds the macOS app from the flake.

[PLAN.md](PLAN.md) describes the design, and [RELEASING.md](RELEASING.md) how a
version is released.

## How it works

blueclaw asks the operating system for the Bluetooth LE devices it is already
connected to and reads those over GATT. It does not scan for devices and does
not pair.

- **Battery** comes from the standard Battery Service (`0x180F`). A split
  central with the two options above exposes one battery level per half, which
  blueclaw tells apart by their User Description descriptors.
- **Layer and profile** come from the module's service
  (`b1ec1a00-9f2e-4d6b-8c1a-6f3d2e5a7c90`): one characteristic that notifies
  the selected output, the Bluetooth profile and the highest active layer, and
  one that tells a computer which profile its own connection belongs to. Both
  require an encrypted link, like ZMK's keyboard service.

## License

[MIT](LICENSE)
