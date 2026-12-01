# Handoff: cosmic-applet-launch-control

Host-side guide for Pop!_OS / COSMIC. Last updated 2026-12-01.

## What it is

A COSMIC panel applet plus a privileged D-Bus daemon that controls System76
keyboard LEDs:

- USB Launch keyboards (hidapi / `AccessHid`)
- internal laptop ECs (LPC / `AccessLpcLinux`)

The daemon owns all EC access. The applet is a D-Bus client; a future local web
server and PyEctool can be clients too.

## Architecture

```
crates/
  protocol/   launch-control-protocol: shared types + D-Bus wire type
  daemon/     launch-control-daemon: privileged D-Bus service, owns ECs
  applet/     cosmic-applet-launch-control: COSMIC applet, D-Bus client
```

- D-Bus bus name, object path, interface: `com.erinxocon.LaunchControl1`
- Methods: `ListDevices`, `GetDeviceInfo`, `GetLedState`, `SetLedMode`,
  `GetLedBrightness`, `SetLedBrightness`, `Save`
- Signals: `DeviceConnected`, `DeviceDisconnected`, `LedStateChanged`
- Detection: startup LPC probe + hidapi USB scan; hotplug via `tokio-udev`
  `hidraw` monitor as a trigger, 250 ms coalescing debounce, then hidapi
  rescan/diff. No polling.
- Identity: `usb:serial:<serial>` (preferred), `usb:path:<path>` (fallback),
  `lpc`.
- Capabilities: each device carries `LedCapabilities { mode, brightness, color,
  save }`. `mode`/`brightness`/`color` are probed read-only at startup and on
  each USB rescan; `save` is inferred from the device kind (`led_save` writes
  flash, so it is not probed). The daemon returns `Unsupported` for gated
  operations and sorts mode-capable devices first.
- LED speed is `u8` 0–255 (UI slider 0–255, default 128). `LedMode::Last` is a
  firmware sentinel and is excluded from the UI.

## Current state (verified on the host)

- Workspace restructured into `crates/{protocol,daemon,applet}`; daemon and
  applet both build and install.
- Daemon unit is **enabled and running** (`NRestarts=0`), started via
  `systemctl enable --now launch-control-daemon`.
- Startup probe finds both devices:
  - internal LPC EC: `system76/addw3 (2025-07-02_7c6225e)`
  - USB keyboard: `system76/launch_2 (0.7.104-188-g7a655e530b)`
- `busctl --system … ListDevices` returns both from an unprivileged user, with
  capabilities: USB = mode/brightness/color/save; LPC = brightness/color only.
- `GetLedState` works on USB (`mode 3, speed 98`); on LPC it now returns
  `Unsupported` instead of a raw `EC error: Protocol(1)`, and
  `GetLedBrightness` works on both.
- Applet runs and its popup works: it shows `system76/launch_2` and the speed
  slider drives the keyboard. On LPC it shows the brightness slider and muted
  "not supported" hints in place of the speed slider and mode list.
- Speed and brightness sliders are labelled and commit on release (one D-Bus
  call per drag); brightness uses the per-device EC index.
- Journal noise from zbus's INFO instrumentation is fixed (see "Logging").
- rust-analyzer is installed for the active `stable` toolchain (the LSP server
  was crashing because the component was missing).

## Host prerequisites (Pop!_OS / COSMIC)

```bash
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev \
  wayland-protocols libfontconfig1-dev libfreetype6-dev libexpat1-dev \
  libudev-dev libssl-dev libhidapi-dev libhidapi-hidraw0 just dbus
```

You need a Rust toolchain (`rustup` stable) and a COSMIC session.

## Build

```bash
cd cosmic-applet-launch-control
cargo build --release --workspace
```

Produces:
- `target/release/launch-control-daemon`
- `target/release/cosmic-applet-launch-control`

## Install (system service)

Run as your user, **not** `sudo just install` — the recipe uses `sudo`
internally so the release build doesn't run as root.

```bash
just install
```

This builds release and installs:

| Component | Destination |
|---|---|
| applet binary | `/usr/bin/cosmic-applet-launch-control` |
| desktop entry | `/usr/share/applications/com.erinxocon.LaunchControlApplet.desktop` |
| metainfo | `/usr/share/metainfo/com.erinxocon.LaunchControlApplet.metainfo.xml` |
| icons | `/usr/share/icons/hicolor/*/apps/com.erinxocon.LaunchControlApplet.svg` |
| daemon binary | `/usr/libexec/launch-control-daemon` |
| D-Bus service | `/usr/share/dbus-1/system-services/com.erinxocon.LaunchControl1.service` |
| systemd unit | `/etc/systemd/system/launch-control-daemon.service` |
| polkit policy | `/usr/share/polkit-1/actions/com.erinxocon.launch-control.policy` |
| D-Bus policy | `/etc/dbus-1/system.d/com.erinxocon.LaunchControl1.conf` |

It then runs `systemctl daemon-reload`, reloads dbus, and updates the desktop
database.

The daemon can be D-Bus-activated on first call (the `.service` file has
`SystemdService=launch-control-daemon.service`), or started explicitly:

```bash
sudo systemctl enable --now launch-control-daemon
```

Then restart the COSMIC panel (log out/in, or restart `cosmic-panel`) and add
the applet from the panel's applet picker.

**Security note:** the installed D-Bus policy is permissive for the MVP (any
local user may call the service), and the daemon does not enforce polkit yet.
Tighten `/etc/dbus-1/system.d/com.erinxocon.LaunchControl1.conf` to your
user/group before shipping.

## Uninstall

```bash
just uninstall
```

Stops/disables the daemon, removes the applet and daemon files, the D-Bus
service/policy, the systemd unit, and the polkit policy, then reloads
systemd/dbus.

## Dev loop without installing

Use a private session bus; no root, no system policy, no install:

```bash
dbus-run-session -- bash -c '
  LAUNCH_CONTROL_BUS=session LAUNCH_CONTROL_NO_UDEV=1 ./target/debug/launch-control-daemon &
  sleep 1
  LAUNCH_CONTROL_BUS=session ./target/debug/cosmic-applet-launch-control
'
```

- Both processes honor `LAUNCH_CONTROL_BUS=session`.
- `LAUNCH_CONTROL_NO_UDEV=1` skips the udev watcher (useful in containers or
  when you only want the startup scan).
- The applet needs a COSMIC session/compositor. For daemon-only testing, use
  `dbus-send` (below) instead of launching the applet.
- LPC needs root; for a session-bus LPC test, run the daemon with
  `sudo -E` so it inherits `DBUS_SESSION_BUS_ADDRESS`, or use the system
  service. USB-only can run unprivileged with a udev rule (not set up yet).

## Testing on the host

Daemon:

```bash
busctl --system introspect com.erinxocon.LaunchControl1 /com/erinxocon/LaunchControl1
busctl --system call com.erinxocon.LaunchControl1 /com/erinxocon/LaunchControl1 \
  com.erinxocon.LaunchControl1 ListDevices
busctl --system call com.erinxocon.LaunchControl1 /com/erinxocon/LaunchControl1 \
  com.erinxocon.LaunchControl1 GetLedState s usb:path:/dev/hidraw6
busctl --system call com.erinxocon.LaunchControl1 /com/erinxocon/LaunchControl1 \
  com.erinxocon.LaunchControl1 GetLedBrightness s usb:path:/dev/hidraw6
journalctl -u launch-control-daemon -f
```

Private-bus daemon:

```bash
dbus-send --session --print-reply \
  --dest=com.erinxocon.LaunchControl1 \
  /com/erinxocon/LaunchControl1 \
  com.erinxocon.LaunchControl1.ListDevices
```

Applet: add it to the panel, open the popup, select the keyboard, change the
mode/speed. Running the binary standalone also works (it opens a small window
with the `display-symbolic` icon); it needs the COSMIC session env
(`WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`).

## Completed (2026-12-01)

Items 1–3 from the previous handoff are done:

- **Speed slider debounced.** `on_change` (`Message::SpeedChange`) only updates
  local state; `on_release` (`Message::SpeedCommit`) sends `SetLedMode`. One
  D-Bus call per drag.
- **Sliders labelled.** `speed`/`brightness` keys added to the en/nl Fluent
  files; labels render above each slider.
- **Brightness slider.** `LedState` now carries `brightness`/`brightness_max`;
  new D-Bus methods `GetLedBrightness`/`SetLedBrightness`; `DeviceBackend`
  gained `get_brightness`/`set_brightness`; `EcBackend` picks the EC index by
  device kind (`0xF0` USB, `0xFF` LPC). The applet loads brightness in
  `load_state` and commits it on release.

Daemon-side write coalescing (old option D) remains a good future safety net
for all clients.

- **LPC capability probing.** `LedCapabilities { mode, brightness, color, save }`
  lives in the protocol crate and is carried by `DeviceInfo`/`DeviceInfoDbus`.
  `mode`/`brightness`/`color` are probed read-only at startup and on each USB
  rescan (`probe_capabilities` in `crates/daemon/src/device.rs`); `save` is
  inferred from the device kind because `led_save` writes flash. The daemon
  gates `GetLedState`/`SetLedMode`/`Get|SetLedBrightness`/`Save` on
  capabilities and returns `Unsupported`, and `list()` sorts mode-capable
  devices first. The applet loads only supported values in `load_state` and
  replaces unsupported sliders and the mode list with muted hints.

## Remaining work

See "Known MVP gaps" below. The next meaningful items are polkit enforcement, a
`Save` UI, color UI (the capability is already probed), and the deferred
libcosmic upgrade.

## Firmware reference (verified 2026-12-01)

- `system76/ec` `src/common/include/common/command.h` — `enum Result`:
  `RES_OK = 0`, `RES_ERR = 1`.
- `system76/ec` `src/app/main/smfi.c` — LPC command dispatch. Missing LED
  mode/save cases; value/color only for index `0xFF`.
- `system76/qmk_firmware` `keyboards/system76/system76_ec.c` — Launch keyboard
  EC handler. Implements value/color/mode/save; value and color accept
  `0xF0 | layer` (color also accepts a per-key index); `GET_VALUE` returns
  `(hsv.v, RGB_MATRIX_MAXIMUM_BRIGHTNESS)`; mode/speed per layer.
- Fetch these with `curl` / `WebFetch`. **Do not use `gh`** (not authenticated;
  the user asked to avoid it for now).

## Logging

zbus instruments internal fns with `#[instrument]` (INFO), and the tracing→log
bridge is enabled by the applet's `calloop` dependency, leaking into the daemon
via the workspace build's feature unification. Fixed two ways:

- `crates/daemon/src/main.rs` default filter:
  `warn,launch_control_daemon=info`.
- `crates/daemon/data/launch-control-daemon.service`:
  `Environment=RUST_LOG=warn,launch_control_daemon=info`.

Deferred root-cause alternative: build the daemon in its own
`cargo build -p launch-control-daemon` invocation so `tracing/log` isn't
enabled — but any later `--workspace` build reintroduces it, so it's fragile.

## Troubleshooting

- **`ListDevices` is empty:** check `udevadm info -q property /dev/hidrawN` for
  `ID_VENDOR_ID=3384`, a Launch `ID_MODEL_ID` (`0001/0005/0006/0007/0009/000a`),
  and `ID_USB_INTERFACE_NUM=01`. The daemon uses hidapi; the EC interface must
  be interface 1.
- **Daemon won't start:** `journalctl -u launch-control-daemon`; check for a
  D-Bus name conflict or missing `libhidapi-hidraw.so.0`.
- **Journal is noisy with `zbus::…` / `tracing::span` INFO lines:** see
  "Logging" above.
- **`Unsupported` from `GetLedState`/`SetLedMode` on the LPC device:** expected —
  the laptop EC has no LED mode/speed commands. Brightness works via
  `GetLedBrightness`/`SetLedBrightness`.
- **Applet can't connect:** verify the D-Bus policy and that `busctl --system`
  as your user can call `ListDevices`.
- **Applet doesn't appear in the panel:** check `X-CosmicApplet=true` in the
  desktop file, the `Exec` path, and that the icons are installed; restart the
  panel.
- **Popup is empty:** the applet's `ListDevices` call failed — check the daemon
  and bus policy.
- **Applet behaves oddly / panel rejects it:** the applet is pinned to
  libcosmic `9ff208e`. It statically links its own copy, but if the host's
  modern panel is incompatible, the deferred libcosmic migration is the next
  step.
- **LSP (`rust-analyzer`) crashes:** install the component for the active
  toolchain: `rustup component add rust-analyzer`.

## Known MVP gaps

- Polkit is not enforced; access is governed only by the permissive D-Bus
  policy.
- `save` is inferred from the device kind (USB true, LPC false) rather than
  probed, and the applet does not call `Save`; mode changes are live but not
  persisted.
- The applet opens a new D-Bus connection per call; fine for an MVP.
- No color/layer UI yet (the `color` capability is probed and carried).
- libcosmic upgrade deferred.

## File map

- `crates/protocol/src/lib.rs` — shared types, `DeviceInfoDbus`, tests.
- `crates/daemon/src/{main,lib,device,dbus,watcher}.rs` — daemon.
- `crates/daemon/tests/dbus.rs` — D-Bus integration test.
- `crates/daemon/data/` — D-Bus service, systemd unit, polkit policy, D-Bus
  policy.
- `crates/applet/src/{main,app,dbus,i18n}.rs` — applet.
- `crates/applet/i18n/` — en/nl strings.
- `crates/applet/res/` — desktop, metainfo, icons.
- `justfile` — build/install/uninstall.
- `REVIEW.md` — original review (pre-restructure).
