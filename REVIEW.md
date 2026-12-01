# Review: cosmic-applet-launch-control

Status: compiles (`cargo check --all-targets` passes, warnings only). No runtime
testing possible in this VM (no compositor); the host runs COSMIC.

Reference implementation used for comparison:
[`pop-os/keyboard-configurator`](https://github.com/pop-os/keyboard-configurator)
(the full GTK app). Paths below prefixed `kc/` refer to that repo.

## Intent

A COSMIC panel applet that controls a System76 Launch keyboard's LED **mode +
animation speed** over the EC via HID.

- `src/launch.rs` — wrapper over `system76_ectool` (`Ec` + `AccessHid`): open a
  hidraw path, read board/version/current mode/speed, set mode+speed.
- `src/device_listener.rs` — `tokio-udev` monitor on `hidraw`: enumerate existing
  devices, watch hotplug, emit `DeviceConnected`/`DeviceDisconnected`.
- `src/app.rs` — panel icon → popup with device info, speed slider, mode list.
- `src/main.rs` — `cosmic::applet::run::<LaunchControl>(())`.

Current state: the plumbing compiles, but `DeviceEvent`, `SpeedChange`, and
`ChangeLedMode` are empty, so the applet shows "Disconnected" and writes nothing.

## Decisions recorded

- Canonical app ID: **`com.erinxocon.LaunchControlApplet`**.
- **Restore i18n**.
- Speed range: investigated — see below.

---

## Findings

### A. Correctness (blocks the applet working)

1. **Filter uses `&&` instead of `||`** — `src/device_listener.rs:135`. As written
   it accepts any device with vid `0x3384` *or* any device with a PID in
   `0x0001..=0x000A`.
2. **PID range too broad** — the reference accepts only Launch PIDs
   `0x0001, 0x0005, 0x0006, 0x0007, 0x0009, 0x000A`
   (`kc/backend/src/daemon/server.rs:311-340`). The range also admits `0x0002`
   (launch-nelson), `0x0003`, `0x0004`, `0x0008`.
3. **EC interface filter lost** — the old code required `interface_number() == 1`;
   the reference's `is_qmk_raw_interface` is `interface == 1` on Linux
   (`kc/backend/src/daemon/server.rs:421-427`). The listener now emits for any
   matching hidraw node, so `LaunchKeyboard::try_new` may open the wrong interface
   and fail the `Ec::new` probe.
4. **`ID_VENDOR_ID`/`ID_MODEL_ID` on `hidraw` is not guaranteed** —
   `src/device_listener.rs:123-124`. These are reliable on the `usb` subsystem
   (what the old code used); on `hidraw` they may be absent, in which case
   `extract_info` returns `None` and the listener silently never fires. Verify on
   the host with `udevadm info -q property /dev/hidrawN`.
5. **Debounce keyed on `vid:pid`** — `src/device_listener.rs:139`. Multiple hidraw
   nodes share that key, so the EC-interface event can be swallowed by another
   interface. Key on `path`.
6. **`DeviceDisconnected` has no identity** — `src/device_listener.rs:21,86`. Any
   matching remove clears the keyboard. Carry `path` and only clear if it matches.
   `should_fire` also runs before the event-type match (`:77`), so a Remove within
   the 250 ms window is dropped; skip debounce for removes.
7. **All handlers empty** — `src/app.rs:209-215`.
8. **Blocking HID I/O on the UI thread** — `LaunchKeyboard::try_new` /
   `set_led_mode` are synchronous (up to 10×100 ms retries). Calling them from
   `update()` stalls the applet. Use `Task::perform` + `spawn_blocking`, or a
   worker thread owning the keyboard.
9. **`LedMode::Last` is a sentinel, not a mode** — `src/launch.rs:58`, iterated at
   `src/app.rs:156`. Selecting it sends mode 15, which QMK rejects
   (`mode < MODE_LAST`), so the click silently does nothing.
10. **Speed range wrong** — `src/app.rs:187` uses `0..=10`; see below.
11. **`set_led_mode` never persists** — `src/launch.rs:177-185`. No `led_save`;
    changes are lost on replug.

### B. Device detection design

12. **`DeviceInfo` fields private** — `src/device_listener.rs:12-16`; `app.rs`
    can't read `path` to open the device.
13. **`try_new(pid, path)` ignores `pid`** — `src/launch.rs:119`.
14. **Timeout 100 ms vs reference 1000 ms** — `src/launch.rs:123`.
15. **Listener thread never shuts down** — `src/device_listener.rs:98-120`.
16. **`should_fire` before event-type match** — `src/device_listener.rs:77`;
    Remove events may lose `devnode()`.

### C. UI / behavior

17. **Speed slider always enabled** — several modes have no speed
    (`SOLID_COLOR`, `PER_KEY`, `ACTIVE_KEYS`, `DISABLED`, `RAINDROPS` per
    `kc/backend/src/mode.rs:68-100`).
18. **`current_mode` fallback misleading** — `src/app.rs:148-153`:
    `map_or(Some(LedMode::CycleAll), …)` always returns `Some`, so "Cycle All" is
    bolded even when disconnected.
19. **Slider fires per drag tick** — `src/app.rs:186-190`; each tick would issue a
    HID write.
20. **Mode ordering/names differ from reference** — see comparison §6.

### D. Packaging / naming (makes `just install` fail)

21. **justfile binary name wrong** — `justfile:1` `name :=
    'cosmic-applet-launchControl'`, but Cargo builds `cosmic-applet-launch-control`;
    `bin-src` (`:13`) points at a nonexistent path.
22. **justfile APPID mismatch** — `justfile:2` vs `src/app.rs:76`.
23. **Resource filenames don't match** — `res/com.example.CosmicAppletTemplate.*`
    and all icons; justfile expects `res/{{APPID}}.*` (`:17-22,73`).
24. **metainfo `<id>`/`<launchable>` mismatch** — still
    `com.erinxocon.CosmicAppletLaunchControl`.
25. **metainfo icon URL points at the template repo** and a nonexistent file.
26. **Leftover template fields** — desktop `MimeType=inode/directory`,
    `Keywords=Folder;Manager;`, `Exec=… %F`; metainfo `<provides><mimetypes>text/plain`.
27. **`Cargo.lock` gitignored** (`.gitignore:8`) but this is a binary; convention
    is to commit it. `.vscode/` is untracked and not ignored.
28. **libcosmic git dep unpinned** — `Cargo.toml:16-19`; lock pins rev `9ff208e`,
    but `cargo update` will move it.

### E. i18n restore

29. **Recover `src/localization.rs` from `git show HEAD:src/localization.rs`**, but
    fix the macro path: it references `$crate::core::localization::LANGUAGE_LOADER`,
    stale since commit `0b7b966` flattened `src/core/`. Change to
    `$crate::localization::LANGUAGE_LOADER`. (It compiles today only because `fl!`
    is unused — macro bodies aren't expanded until used.)
30. Re-add `mod localization;` in `main.rs`, `i18n-embed-fl = "0.8"`,
    `rust-embed = "8.3.0"`, and `i18n.toml`.
31. **Strings are a stub** — `i18n/en/…ftl` only has `example-row`. Need
    Connected/Disconnected, Model, Firmware, Speed, and mode names (nl too).

### F. Cleanup

32. `example_row` / `ToggleExampleRow` dead (`src/app.rs:25,34,211`).
33. Lifetime warnings (`src/app.rs:118,126`) — add `'_`.
34. `LaunchError::DeviceNotFound` unused (`src/launch.rs:25`); `return Ok(…)`
    (`:152`).
35. `README.md` still template text.
36. `tokio` `features = ["full"]` and `system76_ectool` default features (pulls
    `clap`) are heavier than needed.

---

## Speed range (investigated)

The EC speed is a full **`u8` (0–255)**.

- Reference UI: `gtk::Scale::with_range(…, 0., 255., 1.)`
  (`kc/src/backlight.rs:61`), default **128** (`kc/src/backlight.rs:374`).
- QMK stores it directly (`system76_ec.c:370-373`) and its default step is 16
  (`quantum/rgb_matrix.c:91-92` in the System76 QMK fork).

So `0..=10` only reaches the slowest ~4% of the range. Recommend `0..=255`
(optionally step 16, default 128).

---

## Where this implementation differs from `keyboard-configurator`

Each entry separates **evidence** (what the source shows) from **inference**
(why, when the source does not say). Where there is no evidence for a rationale,
it says so rather than guessing.

### 1. Device discovery: udev vs. hidapi polling

- **Applet:** `tokio-udev` `Enumerator` + `AsyncMonitorSocket` on `hidraw`
  (`src/device_listener.rs:43-94`).
- **Reference:** `hidapi::device_list()` enumeration + `api.refresh_devices()`,
  polled every **1 second** (`kc/backend/src/daemon/server.rs:307-340`,
  `kc/src/main_window.rs:275-281`). No `udev` references anywhere in the repo.
- **Evidence:** the reference has macOS/Windows branches (`kc/src/configurator_app.rs:170,209`,
  `kc/backend/src/daemon/server.rs:422`, `Cargo.toml:34` `winreg`), and `udev` is
  Linux-only. `hidapi` gives vid/pid/interface/usage/path directly.
- **Why (evidence):** cross-platform support. `udev` would not build/run on
  macOS or Windows, so they chose the portable `hidapi` enumeration and a timer.
  The 1 s poll is the portable substitute for hotplug events.

### 2. Privilege model: user process vs. root daemon

- **Applet:** opens `/dev/hidraw*` directly as the user.
- **Reference:** if not root, spawns itself with `pkexec` as a daemon
  (`kc/src/main_window.rs:533-545`, `kc/backend/src/daemon/client.rs:18-45`,
  `kc/debian/com.system76.pkexec.keyboardconfigurator.policy`).
- **Evidence:** the reference also drives **internal laptop ECs** via
  `AccessLpcLinux` (`kc/backend/src/daemon/server.rs:2,46`), which needs
  privileged port/memory access; and the polkit policy requires `auth_admin`.
  The README says it targets "internal and external" keyboards.
- **Why (evidence):** the reference needs root for LPC EC access on laptops, and
  the same root daemon conveniently covers hidraw access. This is the biggest
  architectural difference: **the applet targets only USB Launch keyboards, so it
  may be able to avoid root via a udev rule** — but plain user access to
  `/dev/hidraw*` is not guaranteed, so this needs a decision (see open questions).

### 3. EC I/O threading

- **Applet:** synchronous `Ec` calls, intended to run inside `update()`.
- **Reference:** a dedicated daemon thread with `futures::executor::LocalPool`
  and mpsc/oneshot IPC (`kc/backend/src/daemon/daemon_thread.rs:1-30`,
  `kc/backend/src/daemon/client.rs`).
- **Evidence:** the daemon thread exists specifically to own the EC and serialize
  commands; the GTK UI talks to it through channels.
- **Why (evidence):** blocking HID/EC calls would freeze the GTK main loop, and
  the root daemon must be a separate process anyway. The applet has the same
  blocking-I/O problem and should use a worker thread or `spawn_blocking`.

### 4. Liveness and connect confirmation

- **Applet:** trusts the udev `Add` event and sets `launch_keyboard` without
  probing; trusts `Remove` to clear.
- **Reference:** prunes boards when `ec.probe().is_err()` on each refresh
  (`kc/backend/src/daemon/server.rs:298-303`), and only adds a board after
  `Ec::new` succeeds (`server.rs:342-360`).
- **Evidence:** `Ec::new` probes the protocol version; the reference logs
  "Failed to probe USB HID EC" and skips the device on failure.
- **Why (evidence):** probe-based liveness works cross-platform and catches
  silent disconnects; confirming the probe avoids showing a device that cannot
  actually be driven. The applet can keep udev for responsiveness but should
  probe before declaring "Connected".

### 5. Speed range

- **Applet:** `0..=10` (`src/app.rs:187`).
- **Reference:** `0..=255`, default 128 (`kc/src/backlight.rs:61,374`).
- **Evidence:** QMK stores speed as `uint8_t` and its step is 16
  (`quantum/rgb_matrix.c:91-92`); the EC passes `data[4]` straight through
  (`system76_ec.c:370-373`).
- **Why (evidence):** the hardware range is 0–255; 128 is the midpoint default.
  The applet's 0–10 is a UI simplification that under-uses the range.

### 6. Mode list and capability flags

- **Applet:** iterates `LedMode::iter()` in firmware order, includes `Last`,
  generic names, no capability flags (`src/app.rs:156`, `src/launch.rs:40-59`).
- **Reference:** curated `MODES` list, `Disabled` first, themed names, with
  `has_hue` and `has_speed` per mode (`kc/backend/src/mode.rs:66-101`); the speed
  row is gated on `mode.has_speed` (`kc/src/backlight.rs:298`).
- **Evidence:** firmware index 15 is `MODE_LAST`, a sentinel rejected by
  `mode < MODE_LAST`; `RAINDROPS` is explicitly `has_speed: false`
  (`kc/backend/src/mode.rs:98`); `SOLID_COLOR`/`PER_KEY`/`ACTIVE_KEYS` are
  `has_hue: true, has_speed: false`.
- **Why (evidence):** not every mode uses speed or hue, and index 15 is not a
  real mode. The reference encodes those facts to disable irrelevant controls and
  avoid sending rejected values. The applet should at minimum skip `Last` and
  disable the slider for modes without speed.

### 7. Persistence (`led_save`)

- **Applet:** never calls `led_save`.
- **Reference:** calls `led_save` on widget dispose and every 10 s, and only when
  `leds_changed` is set (`kc/src/backlight.rs:176-178,248-258`,
  `kc/backend/src/board.rs:190-200`). It also probes support with
  `has_led_save = daemon.led_save(board).is_ok()` (`kc/backend/src/board.rs:104`).
- **Evidence:** `leds_changed` is an `AtomicBool` set by every setter and cleared
  after a successful save; the README notes LED settings are not persisted on
  internal keyboards, matching the `has_led_save` probe.
- **Why (evidence):** avoid EEPROM wear by writing only when something changed,
  and tolerate boards that don't support saving. The applet should add a `save()`
  and call it on popup close / periodically, guarded by a changed flag.

### 8. Layer support

- **Applet:** always layer 0 (`src/launch.rs:144-147,177-185`).
- **Reference:** per-layer modes when the layout declares `has_per_layer`
  (`kc/backend/src/layer.rs:15-35`, `kc/backend/src/layout/meta.rs:18`).
- **Evidence:** QMK stores `layer_rgb[DYNAMIC_KEYMAP_LAYER_COUNT]`
  (`system76_ec.c:120-175`); the EC command takes a layer index.
- **Why (evidence):** Launch keyboards support per-layer LED settings; the
  reference exposes layer selection. The applet's single-layer scope is a
  deliberate simplification (or an unfinished feature) — worth confirming.

### 9. Scope: brightness and color

- **Applet:** mode + speed only.
- **Reference:** brightness, hue, saturation, per-key color, keymap editing
  (`kc/src/backlight.rs`, `kc/backend/src/layer.rs`).
- **Evidence:** separate scales and daemon commands for brightness/color
  (`kc/backend/src/daemon/mod.rs:90-94`).
- **Why (evidence):** the reference is the full configurator; the applet is a
  quick panel control. Scope difference, not a defect.

### 10. Error reporting

- **Applet:** `eprintln!` (`src/device_listener.rs:66,92,108`).
- **Reference:** `log` macros plus a modal error dialog
  (`kc/src/error_dialog.rs:5`).
- **Evidence:** `show_error_dialog` is used for user-facing failures; the daemon
  logs with `error!`.
- **Why (evidence):** a desktop app's stderr is invisible; errors need to reach
  the user. The applet should surface at least device-open failures in the popup.

### 11. Internationalization

- **Applet:** i18n removed in the working tree (being restored).
- **Reference:** `i18n-embed` + `rust-embed`, many locales
  (`kc/src/localize.rs`, `kc/i18n/`).
- **Evidence:** the reference ships ~20 language directories and a translator
  workflow in its README.
- **Why (evidence):** System76 ships the configurator broadly; the applet is
  restoring i18n per your decision.

### 12. Multiple boards

- **Applet:** single `Option<LaunchKeyboard>` (`src/app.rs:27`).
- **Reference:** `HashMap<BoardId, (Ec, Option<DeviceInfo>)>` plus Nelson support
  (`kc/backend/src/daemon/server.rs:23-31,370-400`).
- **Evidence:** `BoardId(Uuid)` and a `board_ids` list; the UI can switch boards.
- **Why (evidence):** the configurator supports multiple attached keyboards and
  the Nelson accessory. Single-board is a reasonable applet scope.

### 13. HID timeout

- **Applet:** 100 ms (`src/launch.rs:123`).
- **Reference:** 1000 ms (`kc/backend/src/daemon/server.rs:342`).
- **Evidence:** same `AccessHid::new(device, 10, 1000)` for EC and Nelson.
- **Why:** **no direct evidence for the value** — there is no comment explaining
  it. Inference only: the reference uses one access path for all EC commands and
  1000 ms is simply more forgiving. Do not treat this as a required change.

### 14. Dependency features

- **Applet:** `system76_ectool = "0.3.8"` with default features, which include
  `clap` (`~/.cargo/registry/.../system76_ectool-0.3.8/Cargo.toml:53-55`).
- **Reference:** `features = ["hidapi", "std"]` (`kc/backend/Cargo.toml`).
- **Evidence:** the explicit feature list omits `clap`.
- **Why (evidence):** avoid pulling the CLI parser into a GUI binary. The applet
  can do the same.

---

## Open questions

1. **Permissions** — how should the applet get hidraw access? A udev rule for the
   System76 nodes, a polkit helper, or document running privileged? The reference
   uses root via pkexec because it also drives LPC laptop ECs; the applet only
   needs USB, so a udev rule may suffice, but this is unverified.
2. **Scope** — mode + speed only, or also brightness/color?
3. **Mode names** — keep generic names or adopt the reference's themed names?
4. **Persistence** — `led_save` on popup close, every N seconds, or both?
5. **Discovery** — keep udev hotplug (needs correct hidraw properties/interface)
   or switch to hidapi polling like the reference?
6. **Repo hygiene** — commit `.vscode/` and `Cargo.lock`?

## Suggested order of work

1. Fix the listener: `||` filter, explicit Launch PIDs, EC-interface filter,
   path-keyed debounce, identity on disconnect.
2. Probe before declaring connected; add `path` accessors.
3. Wire handlers through a worker thread (no blocking in `update`).
4. Correct speed range (0–255, default 128) and skip `Last`; gate speed by mode.
5. Add `led_save` with a changed flag.
6. Unify APP_ID + rename resources + fix justfile.
7. Restore i18n (fix the stale macro path) and fill in strings.
