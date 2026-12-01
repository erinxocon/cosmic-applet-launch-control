# COSMIC Applet Launch Control

A COSMIC panel applet for controlling System76 keyboard LEDs, backed by a
privileged D-Bus daemon.

It supports USB Launch keyboards (via hidapi) and internal laptop keyboards
exposed through the System76 EC (via LPC). The daemon owns all hardware access;
the applet is just one client of it, so a future local web UI or scripting
client can drive the same hardware without duplicating the privileged code.

## Components

```
crates/
  protocol/   launch-control-protocol: shared types and D-Bus wire types
  daemon/     launch-control-daemon: privileged D-Bus service, owns the ECs
  applet/     cosmic-applet-launch-control: COSMIC panel applet, D-Bus client
```

- **`launch-control-daemon`** runs as a system service, detects keyboards, and
  exposes LED control over the system bus. It probes the internal EC at startup,
  scans for USB Launch keyboards with hidapi, and watches `hidraw` with
  `tokio-udev` for hotplug (debounced, then rescanned — no polling).
- **`cosmic-applet-launch-control`** adds a panel icon whose popup lists the
  connected keyboards and shows mode, speed, and brightness controls for the
  selected one. Controls are shown only for capabilities the device reports.
- **`launch-control-protocol`** holds the types shared by both, including the
  `zvariant` wire representation used on D-Bus.

## D-Bus API

Bus name, object path, and interface are all `com.erinxocon.LaunchControl1`.

| Methods | Signals |
|---|---|
| `ListDevices`, `GetDeviceInfo` | `DeviceConnected` |
| `GetLedState`, `SetLedMode` | `DeviceDisconnected` |
| `GetLedBrightness`, `SetLedBrightness` | `LedStateChanged` |
| `Save` | |

Devices are identified by serial when available (`usb:serial:<serial>`),
falling back to the hidraw path (`usb:path:<path>`); the internal EC is `lpc`.

## Requirements

Pop!\_OS / COSMIC, a Rust toolchain (`rustup` stable), and:

```sh
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev \
  wayland-protocols libfontconfig1-dev libfreetype6-dev libexpat1-dev \
  libudev-dev libssl-dev libhidapi-dev libhidapi-hidraw0 just dbus
```

## Build

```sh
cargo build --release --workspace
```

This produces `target/release/launch-control-daemon` and
`target/release/cosmic-applet-launch-control`.

## Install

Run as your user, **not** `sudo just install` — the recipe uses `sudo`
internally so the release build does not run as root.

```sh
just install
```

This installs:

| Component | Destination |
|---|---|
| applet binary | `/usr/bin/cosmic-applet-launch-control` |
| desktop entry, metainfo, icons | `/usr/share/{applications,metainfo,icons}` |
| daemon binary | `/usr/libexec/launch-control-daemon` |
| D-Bus service | `/usr/share/dbus-1/system-services/` |
| systemd unit | `/etc/systemd/system/launch-control-daemon.service` |
| polkit policy | `/usr/share/polkit-1/actions/` |
| D-Bus policy | `/etc/dbus-1/system.d/` |

The daemon is D-Bus-activatable, or can be started explicitly:

```sh
sudo systemctl enable --now launch-control-daemon
```

Then restart the COSMIC panel (log out and back in, or restart
`cosmic-panel`) and add the applet from the panel's applet picker.

To remove everything:

```sh
just uninstall
```

## Development

Run both processes on a private session bus, with no root and no install:

```sh
dbus-run-session -- bash -c '
  LAUNCH_CONTROL_BUS=session LAUNCH_CONTROL_NO_UDEV=1 ./target/debug/launch-control-daemon &
  sleep 1
  LAUNCH_CONTROL_BUS=session ./target/debug/cosmic-applet-launch-control
'
```

- `LAUNCH_CONTROL_BUS=session` makes both processes use the session bus.
- `LAUNCH_CONTROL_NO_UDEV=1` skips the udev watcher, which is useful in
  containers or when only the startup scan is needed.
- LPC access needs root; run the daemon with `sudo -E` to inherit the session
  bus address, or use the installed system service.

See [`HANDOFF.md`](HANDOFF.md) for a fuller host guide, testing commands, and
troubleshooting.

## Security

The daemon is the only component that touches the EC. The installed D-Bus
policy is permissive for the MVP (any local user may call the service) and
polkit is not enforced yet; tighten the policy before shipping.

## License

GPL-3.0-only. See [`LICENSE`](LICENSE).
