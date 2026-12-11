# blueclaw plan

## Goal

The goal is a tray app that runs in the background and shows the left and right battery charge of a ZMK-based split keyboard (Ferris Sweep, Urchin and others) in two crab claws in the tray. With the optional firmware module, it also shows the current layer and the selected Bluetooth profile.

The target operating systems are macOS and Windows.

## Scope

Included:

- Show the charge of the left and right halves as the fill of the claws
- Tray menu: exact % for left and right, whether the keyboard is connected to this host, keyboard selection, launch at login, quit
- Firmware setup guidance when the other half's charge is not visible
- Keyboards with the optional firmware module: the icon shows the layer while input goes to this host, and the profile number when another profile is selected. The actual input path can be checked in the menu.
- Corrected actual charge: the value ZMK sends is corrected with a LiPo discharge curve before it is shown
- Days-left estimate and days since the last charge
- Charging indicator

Excluded:

- Window UI, charge history graph
- Linux
- Keyboards connected over USB only

## Assumptions

- The keyboard firmware is ZMK, and the keyboard is connected to the host over Bluetooth.
- Charge display works with stock ZMK alone. Layer and profile display work only on keyboards with the [optional module](#firmware-module-optional).
- The central half's charge is exposed by default in BLE builds.
- The peripheral half's charge is exposed only after the user adds the two lines below to `.conf` and reflashes ([ZMK docs](https://zmk.dev/docs/config/battery)).

  ```kconfig
  CONFIG_ZMK_SPLIT_BLE_CENTRAL_BATTERY_LEVEL_FETCHING=y
  CONFIG_ZMK_SPLIT_BLE_CENTRAL_BATTERY_LEVEL_PROXY=y
  ```

## Tech stack

| Role                     | Choice                                                               | Why                                                                                                             |
| ------------------------ | -------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| Language                 | Rust                                                                 | A background process that covers macOS and Windows from one codebase                                            |
| Tray, menu               | [`tray-icon`](https://github.com/tauri-apps/tray-icon)               | The same crate Tauri uses. Includes the menu (`muda`)                                                           |
| Event loop               | `winit`                                                              | Only a main-thread loop is needed, with no window                                                               |
| BLE                      | [`bluest`](https://docs.rs/bluest/latest/bluest/struct.Adapter.html) | Gets devices already connected to the OS without scanning                                                       |
| Async runtime            | `tokio` (BLE thread only)                                            | `bluest` has an async API                                                                                       |
| Icon rendering           | `tiny-skia`                                                          | Generates the bitmap at runtime from the charge                                                                 |
| Bundling                 | [`cargo-packager`](https://github.com/crabnebula-dev/cargo-packager) | `cargo build` produces only an executable. This builds the macOS `.app` and the Windows installer (NSIS)        |
| Launch at login          | `auto-launch`                                                        | Shared by macOS and Windows                                                                                     |
| Config file              | `serde` + `toml`                                                     | Stores per-keyboard settings in a file a person can edit                                                        |
| Config and history paths | `dirs`                                                               | Per-OS app data folder                                                                                          |

Considered and rejected:

- **Tauri:** Without a window UI, it only adds a webview and a JS toolchain. [zmk-battery-center](https://github.com/kot149/zmk-battery-center), which solves the same problem, uses Tauri but draws in the macOS menu bar directly with `objc2-app-kit` and does BLE directly with `bluest`.
- **btleplug:** The macOS backend stores services in a `HashMap<Uuid, ServiceInternal>` ([internal.rs](https://github.com/deviceplug/btleplug/blob/master/src/corebluetooth/internal.rs)). ZMK exposes two services with the same UUID (0x180F), so presumably one of them is overwritten.
- **Swift + C# native:** This makes two codebases.
- **Python (bleak + pystray):** The distributable is heavy.

## Design rationale

- ZMK exposes the peripheral half's charge as a second Battery Service (0x180F). Each Battery Level value carries a `"Peripheral N"` descriptor (0x2901), which identifies the half it belongs to ([central_bas_proxy.c](https://github.com/zmkfirmware/zmk/blob/main/app/src/split/bluetooth/central_bas_proxy.c)).
- The charge arrives by notify. The app reads it once at first and only subscribes after that. It does not poll.
- ZMK stays connected to several hosts at once, and only the host of the active profile receives keystrokes ([ZMK docs](https://zmk.dev/docs/features/bluetooth)). So the charge can be read even while input goes to another host.
- macOS requires `NSBluetoothAlwaysUsageDescription` from a process that uses Bluetooth. The distributable must be a `.app` bundle that contains this key. During development, the app works without a bundle when it is run from a terminal app that has Bluetooth permission ([btleplug README](https://github.com/deviceplug/btleplug#macos)).
- Stock ZMK does not report the layer or the profile to the host. Layer switching happens only inside the keyboard MCU, and ZMK Studio RPC has no query for it either ([zmk-studio-messages](https://github.com/zmkfirmware/zmk-studio-messages/tree/main/proto/zmk)).
- The values the module needs are in ZMK's internal API: `zmk_keymap_highest_layer_active()` ([keymap.h](https://github.com/zmkfirmware/zmk/blob/main/app/include/zmk/keymap.h)), and `zmk_ble_active_profile_index()` and `zmk_ble_profile_index()` ([ble.h](https://github.com/zmkfirmware/zmk/blob/main/app/include/zmk/ble.h)).
- The % that ZMK sends is a linear conversion of the voltage: `mv * 2 / 15 - 459`, with 0 at 3450mV and below and 100 at 4200mV and above ([battery_common.c](https://github.com/zmkfirmware/zmk/blob/main/app/module/drivers/sensor/battery/battery_common.c)). Voltages outside this range cannot be recovered.
- The LiPo curve is Table 1 of Maxim/ADI AN4189 (open-circuit voltage after a 60-minute rest). The values follow the table compiled in [battery-percent](https://github.com/AlixANNERAUD/battery-percent/blob/main/src/battery_percent.c).

## Architecture

```mermaid
flowchart LR
  P[Peripheral half] -->|split BLE| C[Central half]
  C -->|Battery Service x2, notify| B[ble thread: bluest + tokio]
  C -.->|optional module: layer, profile notify| B
  B -->|EventLoopProxy| M[main thread: winit]
  M --> R[icon::render]
  R --> T[tray-icon + menu]
```

```
src/main.rs     winit loop, tray, menu, launch at login
src/ble.rs      finds connected keyboards, reads the charge, subscribes to notify, probe command
src/model.rs    builds the icon and menu content from BLE events, config and history (pure)
src/icon.rs     render(icon, width, height) -> RGBA pure function
src/battery.rs  correction, days-left estimate, charging detection (pure functions)
src/history.rs  charge history file
src/config.rs   per-keyboard config
src/module.rs   decodes the firmware module values
examples/icons.rs   generates a sample of each icon state, the app icon and the README icons
assets/         app icon, README icons, approved tray designs
packaging/      macOS Info.plist entries, release archive and release scripts, Homebrew cask template
release-notes/  notes of each release, and the template they start from
flake.nix       Nix package of the macOS app
.github/workflows/  CI, and the release (see RELEASING.md)
zephyr/module.yml   ZMK module declaration, points to firmware/
firmware/       optional module: Kconfig, CMakeLists.txt, GATT service, example config
justfile        app and firmware build commands (run `just` to list them)
```

- The ble thread sends an event to the main thread only when the state changes.
- The main thread redraws the icon only when the displayed state has actually changed.

## Battery model

The value ZMK sends is a linear conversion of the voltage, so near the end of discharge it reads higher than the actual charge. For example, 40% in ZMK is about 3.74V, which is about 20% on the LiPo curve.

- **Correction:** The received % is converted back to a voltage, the charge is taken from the LiPo curve, and the result is rescaled so that 0% matches the voltage at which the board actually cuts out. 1% in ZMK is 7.5mV wide, so the midpoint of that interval (`(pct + 459) × 7.5 + 3.75`mV) is used.
  - The 0% voltage is a per-keyboard setting and the default is 3600mV. This value is based on a single report that one half of a Totem started cutting out at 3.61 to 3.64V ([zmk-next-battery](https://github.com/rleyvasal/zmk-next-battery)).
  - When ZMK sends 100, it is treated as 100%. When ZMK sends 0, the central half is treated as 0% and the peripheral half as "not received yet".
  - Correction can be turned off per keyboard, for boards that have a fuel gauge.
- **Days left:** The average daily drain is computed from the history since the last charge ended, and the remaining charge is divided by it. It is shown only when the history covers at least 24 hours and the charge has dropped by at least 3%.
- **Charging detection:** When the received % arrives twice in a row at 3 or more above the recent minimum, the half is treated as charging. Two readings are required because a single jump also appears when the load drops. When the value falls 2 or more below the peak seen while charging, charging is treated as finished. Only if the value rose 10 or more above the minimum in between is it recorded as "charged", and the days-left calculation starts over. Charging is not detected when the charge is already near 100%.
- **History:** Each time a value changes, the time, keyboard, half and received % are appended to a local file. No graph is drawn.

## Firmware module (optional)

Only users who want to see the layer and the profile add it. On keyboards without the module, only the charge is shown.

- The module lives in this repository. `zephyr/module.yml` at the root points to `firmware/`.
- What the user does: add this repository to `config/west.yml` and add the single line `CONFIG_ZMK_BLUECLAW=y` to `.conf`. This option also turns on the two battery lines (Kconfig `imply`).
- It goes into the central half's firmware only.
- It exposes one custom GATT service. The service can be read only over an encrypted connection. This is the same level of protection that ZMK puts on the HID service (keystrokes).

| characteristic | Properties   | Content                                                                                                      |
| -------------- | ------------ | ------------------------------------------------------------------------------------------------------------ |
| `state`        | read, notify | Format version, output path (none/USB/BLE), active profile number, highest active layer number (1 byte each) |
| `host_profile` | read         | Profile number of the host that reads this value                                                             |

- The output path and the profile come from the endpoint ZMK has selected (`zmk_endpoint_get_selected()`, the `zmk_endpoint_changed` event). This is because when the central half is plugged in over USB, the active BLE profile stays the same but input goes to USB.
- The layer is updated on the `zmk_layer_state_changed` event.
- Layer changes are notified only to the host that receives input, and endpoint changes to every connected host.
- The app treats the state as "input going to this device" only when the output path is BLE and the profile number equals `host_profile`.
- When the app receives an unknown format version, it turns off layer and profile display and shows only the charge.

## Building it yourself

- **Tray app:** With Rust and `just` installed, `just build` produces the executable in `target/release`. On Windows, run it from Git Bash. After `cargo install cargo-packager --locked`, `just bundle` builds the macOS `.app` or the Windows installer, and `just dist` builds the archive a release ships (on macOS, a universal `.app` in a zip). Building and running the app does not need Docker.
- **Ferris Sweep left half:** Put the canonical `zmk-urchin` config repository next to BlueClaw. On macOS or Linux with Docker running (on Windows, WSL with the Linux Docker CLI), run the following.

  ```sh
  just firmware-setup  # first time only, and when west dependencies are changed or updated
  just firmware        # nice_nano//zmk + cradio_left. Prints the path of the finished UF2.
  ```

- A different config repository is set with `BLUECLAW_ZMK_CONFIG`. If only the keymap or `.conf` changed, rerun only `just firmware`. The right half is `just shield=cradio_right firmware`. The Urchin left half also specifies the display and Studio options of the canonical config repository:

  ```sh
  just shield="urchin_left nice_view_adapter nice_view_gem" firmware -DSNIPPET=studio-rpc-usb-uart -DCONFIG_ZMK_STUDIO=y
  ```

- Building does not flash. To copy the image on macOS, connect **only one** target half in bootloader mode and run `just flash` with the same settings. It copies only after the image, board and mount location are checked, and building again with the same config/board/shield replaces the previous image.

## Icon rules

- The tray icon is only the two claws, left and right. The crab's body is not drawn. With a body, the claws get smaller and the charge is hard to read. The drawing of the whole crab is used only for the app icon.
- The fill rises from the bottom, measured against the height from the wrist to the tip of the claw. The transparent margin of the icon does not count toward the charge.
- The [final macOS design](assets/tray-designs/macos.png) draws two long, hook-shaped claws in 29×18pt (58×36px on Retina).
- The [final Windows design](assets/tray-designs/windows.png) is based on the 32px design. At 16 and 20px, the gap between the claws is widened and the small teeth and joint lines are left out. The claws are not stretched vertically to fill the square.
- Based on each half's displayed charge, the color is white normally, yellow at 20% or below, and red at 10% or below. Changing the two thresholds under **Battery colors** in the tray menu takes effect immediately and persists across restarts. While charging, the color still represents the charge, and the charging state is shown in the menu.
- A half whose charge has not been received is drawn as an outline only.
- When no keyboard is connected, the outlines of both claws are drawn semi-transparent so that the menu bar shows through. It is the same drawing as the white outline used when the keyboard is connected but has no value, dimmed.
- The border of a claw (the dark outer line and the light line on top of it) is drawn at the same brightness whether or not a charge is shown. This keeps the border of an outline-only claw from looking different from the border of a filled claw.
- The exact % goes in the tooltip and the menu.
- By default, the central half is the left claw and the value labeled `"Peripheral 0"` is the right claw. Other combinations (a keyboard whose central half is on the right, two halves behind a dongle) are chosen under "Claws" in the menu. ZMK also exposes values for peripheral positions that are not in use, so the app does not guess automatically.
- When two keyboards are connected at the same time, the app shows the one that connected last or sent a notify last, and the menu can pin one.
- Only ZMK keyboards are shown. A device is treated as ZMK if its manufacturer name is `ZMK Project`, or if it has a peripheral charge or the module. Devices such as a mouse with a battery are ignored.
- When the module is present and input goes to this device, a layer number badge is drawn over the space between the two claws whenever the layer is not the base layer. The badge takes no space of its own and covers only the inner edges of the claws.
- In the detail menu, layer and Bluetooth profile numbers count from 0, exactly as in the keymap. `Layer 0 (base)` is the base layer, and `profile 0` is the first slot, the one selected with `BT_SEL 0`. While this device receives BLE input, the highest active layer can be checked in the menu even when the layer badge in the icon is turned off.
- When **another profile** is selected while the BLE connection stays up, the fill of both claws is removed and the selected slot number is shown between the light borders. The number starts at 0 as in ZMK, and it is shown even when layer display is turned off. When the keyboard returns to this host's profile, the icon goes back to showing the charge.
- The selected slot and the actual input path can differ. USB input and no output are noted separately in the menu, and no layer is shown. When the module or this host's slot cannot be read, the app does not guess that another profile is selected and shows only the charge. When the app cannot subscribe to the module's change notifications, or the connection drops before a single notification arrives, it does not keep the first value it read as if it were the current value and shows only the charge. When the BLE connection itself drops, the last number is cleared as well.

## Steps

1. **Firmware preparation**
   - Turn on the two `.conf` lines and flash.
   - Done when: a BLE scanner app shows 2 services with 0x180F.
   - macOS caches the GATT table of a bonded keyboard, so if it is left as is after flashing, values are read from the wrong place. Remove the keyboard on the host, run `&bt BT_CLR`, pair again, and then check.
2. **BLE spike (CLI)**
   - Use `bluest` to find the connected keyboard and print the left and right %.
   - On macOS, run it from a terminal without a bundle. Allow the terminal app in use under System Settings → Privacy & Security → Bluetooth beforehand. This does not depend on the packaging in step 7.
   - If terminal permission does not work, try embedding `Info.plist` in the binary from `build.rs` with the linker argument `-sectcreate __TEXT __info_plist` (unverified).
   - Done when: the left and right values appear on both macOS and Windows, and charge changes arrive by notify.
   - This is the biggest risk, so it comes first.
3. **Battery model**
   - Implement correction, the days-left estimate and charging detection as pure functions, and attach the history file.
   - Done when: the unit tests pass. Plug a charger into a real keyboard and unplug it to check the charging detection thresholds.
4. **Icon renderer**
   - Implement `render(icon, width, height)`.
   - Done when: at Windows 16, 20, 24 and 32px and macOS 58×36px, the mouths of both claws are open, and the charge, the warning colors, and the layer and profile badges can be told apart. Compare the results on light and dark backgrounds with `just icons`.
5. **Tray shell**
   - Attach `winit` + `tray-icon` + the menu and connect them to the ble thread.
   - Done when: the charge of a real keyboard is reflected in the tray on both OSes.
6. **Optional module**
   - Build the ZMK module in `firmware/`, and have the app subscribe only when the service is present.
   - Done when: changing the layer changes the number in the icon, and changing the profile with `&bt BT_SEL` changes the menu and the icon. With firmware that lacks the module, only the charge is shown.
   - If the service does not appear after flashing, pair again as in step 1 and then check.
7. **Packaging**
   - macOS `.app` (`NSBluetoothAlwaysUsageDescription`, `LSUIElement`), Windows executable (no console window), launch at login.
   - Releases are cut from GitHub Actions: a workflow opens a pull request with the raised version and a release notes template, and merging it publishes the GitHub release, the Homebrew cask, the winget manifest and the Nix flake at the tag. RELEASING.md describes the process.
   - Done when: a fresh install of the release artifact works from the permission prompt through to the tray display.

## Risks

- **Whether `bluest` enumerates two services with the same UUID on both OSes:** This is checked in step 2. If it does not, use `objc2-core-bluetooth` and the `windows` crate directly.
- **Vectors may smear at 16px:** If the `tiny-skia` result is blurry, switch to compositing hand-drawn masks for each size.
- **macOS signing:** The app is not notarized, so Gatekeeper blocks a copy downloaded in a browser. The Homebrew cask clears the quarantine flag, and the README describes how to do it by hand.
- **Hidden Windows tray icon:** A new icon goes into the overflow area by default. The user has to pin it manually.
- **Firmware setup barrier:** The peripheral charge needs the two `.conf` lines. Even before setup, the central half's claw is filled, and the menu explains how to set it up.
- **Module maintenance:** When ZMK's internal API changes, the module build breaks. The endpoint function names changed as recently as February 2026 ([zmk-layer-hud docs](https://github.com/rafaelromao/zmk-layer-hud/blob/main/docs/zmk-setup.md)). Track ZMK `main` and build the module in CI.
- **Layer number flicker:** With a hold layer, the number changes only while the key is held. If that is distracting, it can be turned off in the menu.
- **Layer badge at 16px:** The 5×7px badge covers the inner 1 to 2px of the 7px-wide claw. The charge is read from the outer side.
- **Accuracy of the correction curve:** The curve is based on resting voltage and differs from cell to cell. In use, the voltage sags, so the reading can come out lower than the actual charge. Correction can be turned off, or the 0% voltage changed, per keyboard.
- **Charging detection:** It is an estimate from the rise in voltage and has not been verified on a real keyboard.
