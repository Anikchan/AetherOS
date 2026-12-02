# Typing, Escape, panel damage, launch freeze and the bottom flash

- Date: 2026-12-02 (round 3, session: senior-developer)
- Owner report (verbatim): "UI lags, mouse lags, … a flash comes up at the
  bottom and then the mouse gets stuck for a minute. Also not able to type in
  terminal. … Clicking any icon like file explorer or terminal make the system
  stuck for a second. wifi passwords are not typing. esc key does not close pop
  up/ modals."
- Territory: `shell/src/{keys,app,spawn,context,paint,wayland}.rs`,
  `shell/ui/surfaces.slint`, `ui/{design.slint,src/lib.rs}`, `shell/tests/*`.
  No `compositor/**` or `os-build/**` change.

## 1. Root causes (each with the measurement or test that proves it)

### 1.1 Typing: `dispatch` handed every key to the shell

`keys::dispatch` called `ShellController::handle_key` for every key no matter
whether a shell surface owned the keyboard. `handle_key` consumes Space, Enter,
Tab, the arrows and Esc (`_ => false` only for letters it does not know), so a
focused terminal lost exactly the keys that make a command: `ls -la⏎` typed as
`ls-la` with no Return, and Tab/Esc/arrows were eaten too.

`keys.rs` now routes on `ShellController::shell_owns_keyboard()` (an overlay is
open or a menu dropdown is open):

| shell state | routing |
| --- | --- |
| launcher / control centre / notifications / settings / overview / lock open | `handle_key` → panel, text field or navigation consumes it (`target=shell`) |
| menu dropdown open | `handle_key` → menu navigation (`target=shell`) |
| no shell surface | `handled=false`, `target=app` — the focused toplevel keeps Space/Enter/Tab/Esc/arrows/letters |
| Super+<key> | global shortcut in every state |

The `AETHER_SHELL_KEY` marker gained `target=shell|app|none`, so the journal
shows the decision. `target=app` is the exact line to look for while typing in
the terminal.

### 1.2 Escape: the fields and the fallback swallowed it

- The Wi-Fi passphrase branch returned after clearing `password_for`, so Esc
  closed the prompt but not the panel, and no other field path existed.
  It now clears the prompt **and** closes the panel (`request_overlay(None)`).
- The general fallback `escape => request_overlay(None)` already closed the
  launcher/control centre/notifications/overview/settings; the lock screen
  deliberately keeps its lock (`toggle_overlay` refuses to leave `Lock`).
- The menu dropdown and the context menu already closed on Esc; the context
  menu is now decided by a pure, tested helper
  (`context::escape_dismisses_context`) so it stays ahead of `dispatch`.
- Slint's `SearchField` text input now rejects Esc
  (`key-pressed(...) { if event.text == "\u{1b}" { root.escaped(); return reject; } }`)
  and bubbles `escaped` to the Launcher and the control centre. Even the
  composed (native keyboard) host path cannot eat Esc in the field.

### 1.3 Damage: every frame was the whole 1920×1080 canvas

`aether_ui::render` created the software window with
`RepaintBufferType::NewBuffer`, which tells Slint that each frame is a brand-new
buffer: **every** `draw_if_needed` reports the whole canvas. Measured on the
same `LayerPainter` the host uses, a single launcher keystroke damaged
**2,073,600 px** (the full canvas) before this change. This is the direct cause
of the 130 ms chrome frames and the mouse lag: a hover or a caret blink forced a
full software repaint.

The renderer now uses `ReusedBuffer` (the canvas the host keeps between frames)
and `render_rgb` (the evidence renderer, which gets a fresh buffer) explicitly
requests a full redraw. The host's damage clipping was already correct; it just
never received a partial region.

### 1.4 Damage, second source: `sync` replaced every model

`ShellController::sync` runs after every key and click and did
`set_menus(ModelRc::new(...))`, `set_apps(...)`, `set_results(...)`, … with a
**new** `VecModel` every time. Slint repaints every view bound to a replaced
model even when the data is identical, so one keystroke also invalidated the
menu bar and the dock. `SyncModels` now keeps the last `Vec` per property and
only pushes when it actually changed (menus compare the source `model::Menu`
table because the generated `MenuGroup` holds a `ModelRc` that compares by
identity). A redundant `sync()` now paints nothing.

### 1.5 Hover: quick tiles had no hover state

`ControlCenter`'s `QuickTile` background did not read its own `TouchArea`, so
the only way to show hover would have been a panel-wide property change. It now
uses `ta.has-hover` explicitly, like the launcher and network rows (which were
already per-row `TouchArea`s). The tile's own 150×64 rect is the dirty region.

## 2. Before / after damage numbers

Measured with the new `shell/tests/damage.rs` (1920×1080, Minimal tier, same
`LayerPainter` as the device host):

| Frame | Before | After |
| --- | --- | --- |
| any keystroke / hover (NewBuffer) | **2,073,600 px** (whole canvas) | — |
| launcher search-field character | 2,073,600 px | **22,440 px** (561×40) |
| launcher query change that also changes the rows | 2,073,600 px (1,253,280 after ReusedBuffer, before the model cache) | **234,688 px** (launcher only) |
| control-centre quick-tile hover | 357,680 px (the whole 340×1052 control-centre surface) / 2,073,600 px before clipping | **9,600 px** (150×64, one dirty rect) |
| redundant `sync()` with no state change | 2,073,600 px | **0 px** (no paint) |

The test asserts the surface attribution too: a launcher edit does **not** touch
`menubar`, `dock`, `control-center` or `notifications`; a quick-tile hover does
**not** touch `menubar`, `dock` or `launcher`.

Remaining whole-panel repaint: opening the control centre still paints its panel
once (571,296 px in the probe, including merged neighbouring chrome rectangles).
That is a state change (the panel appears), not a hover/typing frame, and cannot
be avoided because the panel was not on screen before. Nothing on the
hover/typing path repaints a whole panel any more.

Launcher row hover note: rows inside a `Flickable` are per-row `TouchArea`s with
`row-ta.has-hover`, but Slint delays forwarding pointer moves through a Flickable
by its 300 ms drag threshold, so the row highlight lands slightly late; the
damage when it lands is the row, not the panel. Quick-tile hover (outside a
Flickable) is the measured 9,600 px proof.

## 3. App launch freeze

- `Spawner` gained `defers()`: only the real `ProcessSpawner` returns `true`.
  `spawn_if_enabled` then writes
  `AETHER_SHELL_SPAWN: id=<id> state=started argv=…` **before** starting a
  worker, and the worker does `Command::spawn` + freezer `adopt`/`active` and
  sends the existing `spawned <id> source=… argv=…` line back. `tick` appends it
  (`poll_spawn_reports`). Recording spawners in tests keep the synchronous path,
  so assertions stay deterministic.
- Nothing on the dock/menu launch path blocks the paint loop now: no
  `Command::spawn` wait, no freezer socket write, no synchronous repaint while
  the child starts.
- Device measurement (needs the Dell): compare the kernel timestamps of
  `AETHER_SHELL_SPAWN: id=… state=started` with
  `AETHER_COMPOSITOR_FOCUS: surface=window-… reason=new-toplevel` /
  `AETHER_COMPOSITOR_CLIENT_MAPPED`. The shell-side gap is now the worker
  scheduling only.

## 4. "Flash at the bottom": what it was

It was the **dock**. The dock is the 720×64 surface at y = output − 64 (bottom
edge). Two defects made it flash and hold the pointer:

1. `sync` replaced `apps` on every key/click, so the dock's repeater re-created
   its tiles even when the app list was identical;
2. with `NewBuffer`, the repaint was the whole 1920×1080 canvas, so the bottom
   strip changed together with everything else for ~130 ms per input.

Evidence for this identification (and against the other candidates):

- `panel_open` returns `true` for `dock` unconditionally, so the dock is never
  unmapped/remapped — the flash cannot be a dock map transition.
- The wallpaper surface is `layer == 0` and `present` skips it once mapped, so
  a wallpaper flash would need a first-map/reconnect; the background marker
  stops after boot.
- The menu/panel close path unmaps only the closing surface; the dock is not
  involved.
- After the fix a redundant `sync()` repaints **0 px**, and typing/hover do not
  touch `dock` (asserted in `damage.rs`). The device journal should show
  `AETHER_SHELL_DAMAGE: surface=dock` only when the app list changes.

Still needs the Dell: confirm the dock marker disappears during typing/hover and
appears only on launch/close, and confirm no `AETHER_SHELL_DAMAGE` line for
`background` after the first boot frames.

## 5. Wi-Fi/Bluetooth scans off the paint thread

`refresh_network` used to call `network::wifi_snapshot()` /
`bluetooth_snapshot()` inline; `wifi_snapshot` runs `iw … scan` through
`run_bounded(..., SCAN_TIMEOUT = 2.5 s)` (6 s for Bluetooth), so a tray click
could freeze the whole shell for up to 2.5 s. Now:

- `refresh_network` logs
  `AETHER_SHELL_NET: action=scan state=started section=…`, sets the panel note
  to `Scanning…`, and starts one worker (`NetworkJobs`); the existing completion
  line (`AETHER_SHELL_NET: action=scan section=wifi networks=…`) is unchanged.
- `poll_network` (called from `tick`, the host's one-second timer) applies the
  snapshot and `sync`s. If the user switched section while the worker ran, the
  result is dropped and the new section is rescanned.
- `ip link set <iface> up/down` (`set_radio`, 2 s) and
  `bluetoothctl pair` (4 s) were also synchronous in quick-tile and row
  handlers; both now use the same worker + `poll_network`. Markers:
  `AETHER_SHELL_NET: action=radio state=started …` then the existing
  `action=radio iface=… enabled=…` / `result=unavailable`;
  `AETHER_SHELL_BT: device=… action=pair state=started` then
  `result=ok|failed`.
- The control-centre test pumps `poll_network` (same function the host calls)
  until `network_idle`; its assertions (3 SSIDs, 2 devices, markers) are
  unchanged.

Remaining blocking exec on the UI thread (stated honestly, not moved in this
round): `services::CommandServices::run` uses `Command::output()` for
`nmcli`/`wpctl`/`loginctl`. The image has no NetworkManager or PipeWire tools,
so those calls return ENOENT immediately; brightness uses sysfs first and Wi-Fi
radio uses the worker. A services round should move them if a tool is ever
installed. `systemctl suspend|reboot|poweroff` already spawns and waits on a
thread (`app.rs::run_power`).

## 6. Tests and commands (this host, macOS dev, `LIBRARY_PATH=/opt/homebrew/lib`)

| Command | Result |
| --- | --- |
| `cargo test -p aether-shell` | **all suites green**: lib 184 passed; 25 integration binaries, including new `damage`, updated `keyboard_wire`, `control_center`, `compositor_handshake`, `context_menu`, `layer_pixels` |
| `cargo build -p aether-shell` | green |
| `cargo test -p aether-ui` | 5 passed |
| `cargo check --workspace` | green |

What each item's test proves:

1. **Typing routing** — `shell/tests/keyboard_wire.rs`
   `keys_reach_the_right_target_through_the_wire_path`: with no shell surface,
   Space (57), Enter (28), Tab (15), Esc (1) and letters are `handled=false`,
   `target=app`; with the launcher open the same keys change `search_query` and
   are `target=shell`; the passphrase field receives `hunt` and backspace; Esc
   closes the launcher, the control centre and the passphrase panel; an open menu
   closes on Esc; a panel without a text field still takes Tab.
2. **Esc per kind** — same test (launcher, control centre, passphrase field,
   menu dropdown) plus `context::tests::escape_dismisses_an_open_context_menu_before_any_overlay`
   for the context menu. `ShellRoot`'s `SearchField` rejects Esc and bubbles it.
3. **Damage** — `shell/tests/damage.rs`: launcher typing 234,688 px and launcher
   attribution only; quick-tile hover exactly one rect, 9,600 px; redundant sync
   0 px. `paint::tests::the_damage_marker_is_the_journal_contract` pins the
   `AETHER_SHELL_DAMAGE: surface=… rects=… px=…` format.
4. **Launch freeze** — `spawn::tests::only_the_real_process_spawner_defers_to_a_worker`
   (only `ProcessSpawner` may block, so it goes to a worker; recording spawners
   stay synchronous) plus the existing `launcher` spawn-seam tests. Device
   timing still needs the Dell.
5. **Flash** — `damage.rs` redundant-sync 0 px and no `dock` damage for typing or
   hover; attribution explained in section 4. Device confirmation still needed.
6. **Async network** — `shell/tests/control_center.rs` (pumped worker; same
   assertions) plus the `state=started` / completion markers. The 2.5 s scan no
   longer appears inside a paint tick.

## 7. Device greps (Dell, image with this commit)

```bash
# 1. Typing reaches the terminal: target=app from the shell, and no handled=true.
journalctl -b -u aether-shell | grep AETHER_SHELL_KEY | tail -20
#   while typing in Terminal:  … binding=space handled=false … target=app
#   while typing in launcher:  … binding=a handled=true … target=shell
#   while typing in the Wi-Fi field: … target=shell

# 2. Esc closes: follow the dismiss/close markers.
journalctl -b -u aether-shell | grep -E 'AETHER_SHELL_DISMISS|AETHER_SHELL_START_MENU: action=close|AETHER_SHELL_CONTEXT: .*action=dismiss'

# 3. Damage: one line per surface per second; hover/typing must be small.
journalctl -b -u aether-shell | grep 'AETHER_SHELL_DAMAGE:' | tail -40
#   expect on a quick-tile hover:  surface=control-center rects=1 px=9600
#   expect on typing in launcher:  surface=launcher rects=… px=<100k (not 357680)
#   expect NO surface=dock line while only typing/hovering

# 4. Launch gap: started marker → window first frame.
journalctl -b -u aether-shell | grep -E 'AETHER_SHELL_SPAWN|spawned '
journalctl -b -u aether-compositor | grep -E 'AETHER_COMPOSITOR_FOCUS: .*reason=new-toplevel|AETHER_COMPOSITOR_CLIENT_MAPPED'
#   compare timestamps: the shell marker is immediate; the toplevel line is the app's first frame

# 5. Wi-Fi scan is off the paint thread: state=started, then completion, with
#    paint/damage lines continuing between them.
journalctl -b -u aether-shell | grep -E 'AETHER_SHELL_NET: action=scan|AETHER_SHELL_LAYER_PAINT|AETHER_SHELL_DAMAGE'
```

## 8. What still needs the Dell

1. A real keyboard: open Terminal and type `ls -la⏎`; the journal must show
   `target=app` for Space/Enter/letters and the app must echo them.
2. Launcher and Wi-Fi passphrase typing with the real keyboard, then Esc: the
   panel closes and the passphrase never appears in a marker.
3. Esc on every context menu/dropdown with the touchpad.
4. Timing of a dock click (`AETHER_SHELL_SPAWN` → `reason=new-toplevel`) and that
   the desktop remains responsive during it.
5. Confirm the bottom flash is gone and that `surface=dock` damage lines only
   appear on app start/stop.
6. The Wi-Fi tray click: `state=started` must be immediate and the shell must
   keep painting/damaging until `networks=…` arrives ~2.5 s later.

## 9. Files changed

| File | Change |
| --- | --- |
| `shell/src/keys.rs` | routing gate (`shell_owns_keyboard`), `target=` in `KeyEvent`/marker, tests |
| `shell/src/app.rs` | `shell_owns_keyboard`, Esc closes prompt+panel, model cache (`SyncModels`), async network jobs + `poll_network`/`network_idle`, async spawn reports, `prompt_password` |
| `shell/src/spawn.rs` | `Spawner::defers`; `ProcessSpawner` defers to a worker |
| `shell/src/context.rs` | `escape_dismisses_context` + test |
| `shell/src/paint.rs` | `damage_line` + test |
| `shell/src/wayland.rs` | rate-limited `AETHER_SHELL_DAMAGE` per surface paint; context Esc uses the tested helper. No paint scheduling/present change |
| `shell/ui/surfaces.slint` | quick-tile hover, `escaped` wiring for launcher/control centre, `dismissed` callbacks |
| `ui/design.slint` | `SearchField.escaped`; text input rejects Esc |
| `ui/src/lib.rs` | `RepaintBufferType::ReusedBuffer`; `render_rgb` requests a full frame |
| `shell/tests/keyboard_wire.rs` | typing target + Esc routing, one per kind |
| `shell/tests/damage.rs` (new) | before/after damage assertions |
| `shell/tests/control_center.rs` | pump async scans/pair (assertions unchanged) |
| `shell/tests/compositor_handshake.rs` | expected marker line gains `target=shell` |
| `shell/tests/layer_pixels.rs` | tier change may correctly repaint nothing in layer-host mode (partial renderer) |
