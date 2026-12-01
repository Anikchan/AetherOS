# Control centre networks, brightness, spotlight apps and click-outside (D6)

- Date: 2026-12-01 (work finished 2026-12-02 IST)
- Session: shell session (S-shell, control centre)
- Owner reports:
  1. *"Wifi button does not provide option to select wifi ssid to connect. Same
     for bt. Those two just gets turned on and off."*
  2. *"Brightness slider does not work."*
  3. *"Clicking outside the modal does not close this."*
  4. *"Clicking on Aetheros name in menu bar does not provide the options like
     macos."*
  5. *"When spotlight opens, all available apps also to be shown at least a few
     rows."*
- Scope: `shell/` only (`ui/surfaces.slint`, `src/app.rs`, `src/model.rs`,
  `src/lib.rs`, new `src/network.rs`, new `src/backlight.rs`, `tests/*`). No
  `compositor/**`, no `os-build/**`, no `shell/src/wayland.rs` and no
  `shell/src/layers.rs` change was needed.

## 1. What was wrong

| Symptom | Cause |
| --- | --- |
| Wi-Fi / Bluetooth "only turn on and off" | The tray items opened the control centre, whose two quick tiles only called `quick_toggle()`. Nothing listed a single SSID or device, and the tile subtitle was the hard-coded string `"Home-5G"` / `"2 devices"`. |
| The brightness slider moved but nothing changed | `apply_brightness()` called `brightnessctl` through `Services` (not installed on this image) and stored the value; the slider started at the *persisted* value, never at the panel's real level. There was no `/sys/class/backlight` path at all. |
| Clicking the wallpaper did nothing | Overlays had no dismissal path except Esc and a second click on the same tray item. The only "click outside" element was the scrim, which is not drawn in layer-host mode (each layer surface only covers its own rectangle), so the click landed on `aether-shell-background` and hit no handler. |
| The app name was dead | Only the 20 px logo glyph had a `TouchArea`; the `AetherOS` label next to it was a plain `Text`. |
| Spotlight opened empty | `ShellState::search_results` starts empty and was only filled by `set_search_query()`; opening the launcher never called it, so the panel showed "Type to search AetherOS" until a key was pressed. |

## 2. What works now

### 2.1 Wi-Fi: a real network list (no NetworkManager)

The Wi-Fi tray item (and the same item in the keyboard tray order) opens the
control centre **with the Wi-Fi section expanded**: `network_panel = Wifi`.

- Discovery is `iw` — the image has no NetworkManager. `network::scan_wifi()`
  reads the instant cached scan (`iw dev <iface> scan dump`) and only pays for a
  fresh bounded `iw dev <iface> scan` (2.5 s, interface brought up with
  `ip link set <iface> up` first) when the cache is empty. Output is parsed into
  `ssid + signal% + secure`, deduplicated per SSID (best BSS wins) and sorted
  strongest first.
- The panel shows the association line (`Connected to <ssid> · <signal>%` /
  `Disconnected` / `No wireless interface`), one row per SSID with its signal
  and a lock glyph for secured networks, and a `Scan for networks` refresh
  action.
- Clicking an **open** SSID logs
  `AETHER_SHELL_NET: ssid=<ssid> action=connect backend=<...> password=0 ...`
  and runs the join when a supplicant exists.
- Clicking a **secured** SSID opens a passphrase field inside the panel
  (`AETHER_SHELL_NET: ssid=<ssid> action=password`); Enter or `Connect` joins,
  and the marker carries `password=1`. The passphrase is never in a marker, an
  argv or the journal — it is written to a `0600` `wifi.conf` in the shell's
  state directory and the join script reads it from there.
- The join itself runs **detached** (`sh -c` with the sequence the on-device
  `os-build/board/aetheros/overlay/root/test.sh` already proves: stop a stale
  `wpa_supplicant`, start it with `-D nl80211` then `-D wext`, wait up to 20 s
  for `iw dev <iface> link` to report an association, then `udhcpc`), logging to
  `<state>/wifi.log`. The click never blocks the paint loop: the panel reads the
  outcome back from `iw link` on the next refresh.
- `iwd` images are supported the same way: `iwctl station <iface> connect
  <ssid>` with the passphrase on **stdin**, so it stays out of `ps`.

### 2.2 Bluetooth: the same shape

`network_panel = Bluetooth` lists `bluetoothctl devices` (name + MAC, MAC as the
row detail). Clicking a device runs `bluetoothctl pair <mac>` and logs
`AETHER_SHELL_BT: device=<mac> action=pair result=ok|failed reason=<...>`; the
periodic refresh runs `bluetoothctl --timeout 4 scan on` first when the list is
empty. The list marker is
`AETHER_SHELL_BT: action=list devices=<n> backend=bluetoothctl|none note=<...>`.

### 2.3 Honest limits (stated in the panel, not hidden)

The panel never pretends. `network::wifi_backend()` decides what the image can
actually do, and the note under the list says which one applies:

| Image state | Panel |
| --- | --- |
| `wpa_supplicant` on `PATH` (this image, per `os-build/test/capabilities.sh`) | Lists SSIDs, asks for the passphrase, joins. |
| `iwctl`/`iwd` only | Lists SSIDs, joins through `iwctl` (passphrase on stdin). |
| No supplicant | Lists SSIDs and says *"No Wi-Fi supplicant on this image: networks can be listed but not joined."*; the connect marker records `backend=none result=unavailable reason=no Wi-Fi supplicant on this image`. |
| No `bluetoothctl` | *"No Bluetooth backend on this image: bluetoothctl is not installed."*; no rows, no fake success. |
| No wireless interface | `wifi_state = "No wireless interface"`, empty list. |
| `iw scan` fails or times out | `note = "Scan failed: <reason>"` (or `scan timed out`). |

The Wi-Fi **switch** also stopped lying: `nmcli radio wifi on` cannot work on an
image without NetworkManager, so a failed `nmcli` call now falls through to
`ip link set <iface> up|down` and logs
`AETHER_SHELL_NET: action=radio iface=<iface> enabled=<0|1>`.

### 2.4 Brightness slider: sysfs, and disabled when there is no node

New `shell/src/backlight.rs`:

- `find()` scans `/sys/class/backlight/*` for a `max_brightness`/`brightness`
  pair, `read()` returns the current fraction, `write(fraction)` writes
  `round(fraction × max).max(1)` and returns the value the kernel kept (so the
  slider shows the hardware, not the request).
- Level 0 is clamped to one step: a raw 0 can be a black panel with no way back.
- The controller reads the real level at startup **and** every time the control
  centre opens, so the slider reflects the panel at open and stays live while
  the panel is open (each change writes sysfs and re-syncs).
- No backlight node → `brightness_available = false`: the slider is drawn with
  `enabled: false` and the panel says *"No backlight device: brightness is fixed
  on this display."* The marker is
  `AETHER_SHELL_BRIGHTNESS: value=<pct> result=no-backlight`.
- Markers: `AETHER_SHELL_BRIGHTNESS: value=<pct> raw=<n>/<max> device=<name>` on
  every write, and the same line on each open (a read, not a write).

### 2.5 A click outside closes everything

A full-window `TouchArea` is declared **first** in the scene, so every panel, the
menu bar and the dock win the hit test over it. It exists only while something
is open (`overlay != 0 || menu-open >= 0`) and calls the new
`dismiss-requested` callback → `ShellController::dismiss_overlays()`:

- closes the open dropdown (with the usual `AETHER_SHELL_MENU: ... action=close`
  line),
- closes the overlay unless it is the lock screen (which only the password may
  close),
- clears the network passphrase prompt,
- logs `AETHER_SHELL_DISMISS: source=desktop closed=<menu|overlay>=<name>[,...]`.

In layer-host mode the pointer event arrives on `aether-shell-background`
(placement `0,0`, covering the output), which the router already translates into
window coordinates — so the wallpaper is the click target on the device exactly
like the scrim in the composed scene. **No `wayland.rs` change was needed.**

### 2.6 The app name is the menu

The `AetherOS` label next to the logo is now a `Rectangle` + `TouchArea` whose
`clicked` fires the **same** `logo-clicked` callback as the logo glyph — one
code path, not a copy. Accessible label `AetherOS app name`, hover background
like the menu titles.

### 2.7 Spotlight lists the registry

Opening the launcher (logo, app name, Super+Space) resets the query to `""`,
which fills the results with the first rows of `aether-launcher-registry`
(`search::search("")` → up to 8 apps, each with `Running` / `Pinned` / `App` as
its subtitle). Typing filters as before, Backspace clears, Enter launches the
first row, Esc closes. The result count in the footer is live.

## 3. Markers added

| Marker | When |
| --- | --- |
| `AETHER_SHELL_NET: action=scan section=wifi networks=<n> state=<..> backend=<..> note=<..>` | Every Wi-Fi list refresh (open, refresh, after a join). |
| `AETHER_SHELL_NET: ssid=<ssid> action=password` | A secured SSID was clicked; the panel asks for the passphrase. |
| `AETHER_SHELL_NET: ssid=<ssid> action=connect backend=<..> password=<0\|1> result=started\|unavailable ...` | A join was started or refused. |
| `AETHER_SHELL_NET: action=radio iface=<iface> enabled=<0\|1>` | The Wi-Fi switch, when `nmcli` is not available. |
| `AETHER_SHELL_BT: action=list devices=<n> backend=<..> note=<..>` | Every Bluetooth list refresh. |
| `AETHER_SHELL_BT: device=<mac> action=pair result=ok\|failed reason=<..>` | A device row was clicked. |
| `AETHER_SHELL_BRIGHTNESS: value=<pct> raw=<n>/<max> device=<name>` | Every slider change and every panel open. |
| `AETHER_SHELL_BRIGHTNESS: value=<pct> result=no-backlight\|external\|failed` | No sysfs node / `brightnessctl` fallback / write error. |
| `AETHER_SHELL_DISMISS: source=desktop closed=...` | A wallpaper click closed a menu and/or an overlay. |

## 4. Verification

### 4.1 Tests (this repository, macOS dev host)

- **New** `shell/tests/control_center.rs` (1 test, everything one function because
  the renderer platform and the environment seams are process-wide). It drives
  the real scene through `PointerRouter` with the surface placements from
  `host::plan()` and the kernel seams faked with the documented overrides:
  - brightness starts at the fake sysfs value (`value=50 raw=500/1000`), a click
    at 25 % of the slider writes `250/1000` to the fake node and the state
    follows the value the kernel kept; removing the node disables the slider and
    logs `result=no-backlight`;
  - the Wi-Fi tray item opens the control centre with `network_panel = Wifi` and
    three parsed SSIDs; the `Home-5G` row is inside the `aether-shell-control-center`
    surface rectangle and its pixel is painted;
  - with `AETHER_SHELL_WIFI_BACKEND=none`, clicking `Open Lobby` logs
    `action=connect backend=none ... result=unavailable`; with
    `wpa_supplicant` forced, clicking `Cafe Guest` opens the passphrase field,
    typed keys (and Backspace) edit it, Enter logs
    `action=connect backend=wpa_supplicant password=1` and the passphrase appears
    in **no** log line;
  - the refresh action rescans; the Bluetooth tray item lists the two fake
    devices and a row click reports the missing BlueZ honestly; removing the
    backend switches the note to "No Bluetooth backend";
  - the logo opens the spotlight with `>= 6` app rows and an empty query, the
    first row is inside the launcher surface, typing `cal` filters to
    `Calculator`, three Backspaces restore the list;
  - a click on `aether-shell-background` at `200,400` closes the launcher and
    logs `AETHER_SHELL_DISMISS: source=desktop closed=overlay=launcher`.
- **Extended** `shell/tests/menubar_actions.rs`: the `AetherOS app name` label
  opens the start menu with the same markers as the logo and lists the registry;
  a click on the wallpaper closes the start menu (`closed=overlay=launcher`) and
  a dropdown (`closed=menu=View`).
- **Unit tests** in the new modules: `iw scan` parsing (best BSS per SSID,
  strongest first, RSN/Privacy ⇒ secured), dBm → percent, `iw link` parsing,
  `wpa_conf` quoting, the connect script (no passphrase inside), `bluetoothctl
  devices` parsing; backlight read/write/`max_brightness`, the 0 % clamp and the
  missing-node path.

Commands and results (2026-12-01/02 IST, this worktree):

```
cargo test -p aether-shell --test control_center     # 1 passed
cargo test -p aether-shell --test menubar_actions    # 1 passed
cargo test -p aether-shell --test layer_pixels       # 1 passed
cargo test -p aether-shell --lib                     # 181 passed (7 new unit
                                                     # tests: network + backlight)
cargo build -p aether-shell                          # green
```

21 of the 22 integration suites are green (the 21 run together, ~60 tests).
`compositor_handshake` is the exception — see §6.5.

Two pre-existing red assertions were fixed because the suite has to be green and
they were pinned to superseded behaviour (both were red on `HEAD` before this
session's changes, from the 2026-12-01 "power rows run" and "dock icons are
distinguishable" commits):

- `menubar_actions.rs` asserted `Sleep`/`Restart…`/`Shut Down…` are *disabled*;
  they now run through `systemctl`, so the test asserts they are live and
  resolve to `Sleep`/`Restart`/`PowerOff`.
- `layer_pixels.rs` and `compositor_handshake.rs` asserted a dock glyph paints
  at white-ish contrast (all channels > 120 / luma ≥ 200). Since the per-tile
  icon colours (`accent`/`success`/`warning`/`#8B6CFF`) the dimmest glyph is
  luma ≈ 134, so the assertions now require "far above the panel body and not
  the dimmed no-launch-target treatment" (luma ≥ 120 / max channel > 180).

### 4.2 What is NOT verified here

- **The join itself never ran on a radio**: this host has no `wlan0` and no
  `wpa_supplicant`, so the sysfs backlight, the SSID/device lists and the
  passphrase flow are proven against fakes, and the join path is proven only up
  to `result=started` (the script and its argv are unit-tested; the detached
  `sh` runs for real in the test and fails harmlessly on the missing tools).
- Nothing below was executed on the Dell — see §7 for the exact device checks.

## 5. Environment seams (tests and dry runs)

All optional, all read at call time, none set by the shipped units:

| Variable | Effect |
| --- | --- |
| `AETHER_SHELL_BACKLIGHT_ROOT` | Fake `/sys/class/backlight` tree. |
| `AETHER_SHELL_WIFI_IFACE` | Interface name instead of scanning `/sys/class/net`. |
| `AETHER_SHELL_WIFI_SCAN_FILE` | File with `iw dev <iface> scan` output instead of running `iw`. |
| `AETHER_SHELL_WIFI_LINK_FILE` | File with `iw dev <iface> link` output instead of running `iw`. |
| `AETHER_SHELL_BT_DEVICES_FILE` | File with `bluetoothctl devices` output. |
| `AETHER_SHELL_WIFI_BACKEND` | `none` / `wpa_supplicant` / `iwd` instead of probing `PATH`. |

## 6. Known limitations and hand-offs

1. **The device's `iw scan` needs the shell's privileges.** `aether-shell.service`
   runs as root (no `User=`), so `iw scan`, `/sys/class/backlight/*` writes and
   `bluetoothctl` are all permitted. If the session is ever started as a user,
   Wi-Fi scanning and brightness will report `result=unavailable`/`no-backlight`
   instead of failing silently — that is the intended behaviour.
2. **Keyboard navigation inside the network list.** The Tab order of the control
   centre is still the 10 fixed controls (`kbdnav::CONTROL_CENTER_COUNT`); the
   SSID/device rows are pointer targets plus the passphrase field is typeable.
   Rows in the Tab order is the obvious follow-up (it changes `kbdnav` counts and
   the a11y contract).
3. **Bluetooth discovery cadence.** `bluetoothctl --timeout 4 scan on` runs on an
   explicit refresh only; there is no background discovery loop.
4. **`AETHER_SHELL_NET_CONNECT` outcome** lives in `<state>/wifi.log`, not in the
   panel: the panel reads the association back from `iw link`, which is the same
   signal the device test script uses.
5. **`compositor_handshake` is red in this worktree for reasons outside this
   change.** Final state at hand-off: `4 passed; 3 failed`, and the three are the
   event-injection tests (`an_injected_click_on_the_dock_activates_its_tile`,
   `injected_keys_reach_the_shell_and_move_the_ring`,
   `frames_follow_the_compositor_and_idle_shell_does_nothing`) — the shell's run
   summary shows `keys=0 pointers=0`, i.e. the compositor never delivers the
   injected event, while the seat is bound (`seat=keyboard+pointer`) and every
   surface paints. At the time of writing `compositor/src/{lib.rs,inject.rs,
   backend/drm.rs}` and `shell/src/{wayland.rs,host.rs,main.rs}` carry another
   session's uncommitted keyboard-focus/pointer-injection work, which is exactly
   that path. The dock-pixel assertion in the same file *was* stale (see §4.1),
   is fixed here, and that test now passes. Re-run
   `cargo test -p aether-shell --test compositor_handshake` once their edit
   lands; nothing in this change touches event delivery.

## 7. What still needs the Dell

Run these on the flashed image and attach the journal grep:

```
journalctl -b -u aether-shell --no-pager | grep -E 'AETHER_SHELL_(NET|BT|BRIGHTNESS|DISMISS)'
```

1. Click the Wi-Fi tray item → the panel lists the real SSIDs (`action=scan
   networks=<n> backend=wpa_supplicant`); click an open SSID → `action=connect
   ... result=started`, then `wifi.log` and `iw dev wlan0 link` show the
   association; the next refresh says `Connected to <ssid>`.
2. Click a secured SSID → type the passphrase → `password=1 result=started`;
   confirm `udhcpc` got a lease (`wifi.log`).
3. Confirm the Wi-Fi switch logs `action=radio iface=wlan0 enabled=1` (nmcli is
   not on the image, so the `ip link` fallback is the real path).
4. Click the Bluetooth tray item → the list shows discovered devices, or the
   note says `bluetoothctl is not installed`/no backend. `bluetoothctl devices`
   from a root shell for comparison.
5. Drag the brightness slider → `raw=<n>/<backlight max>` changes and the panel
   actually dims (the Dell's `intel_backlight` max is 96000, per the P2 run).
6. With the control centre, the start menu and a dropdown each open: click the
   wallpaper → the panel closes and the journal shows
   `AETHER_SHELL_DISMISS: source=desktop closed=...`.
7. Click the `AetherOS` label next to the logo → the start menu opens with at
   least six app rows already listed, before typing anything.
