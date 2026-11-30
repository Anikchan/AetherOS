# Dock icon contrast and the click → launch path (shell side)

- Date: 2026-11-30 (IST)
- Image under test: build `46310075408` (`beb051e`)
- Owner report: **"Icons are quite pale, click does not work, only some UI is
  there but nothing work."**
- Split of the report: the missing button events are the compositor's `libinput`
  side (`tap-to-click` disabled; see
  `docs/2026/11/30/results/lag-and-clicks.md` §1). This document covers the
  shell side: what the dock paints and what a click produces once it arrives.

## 1. Symptom: dock icons looked disabled

`shell/ui/surfaces.slint` drew every dock tile icon with

```
tint: app.running ? Tokens.text : Tokens.text-muted
```

On a fresh boot most tiles have not launched, so most icons were
`Tokens.text-muted` on the dark dock panel. Measured on the composed scene
(1920×1080, tile "AetherPad", not running):

| | token | hex | measured brightest icon luma |
| --- | --- | --- | --- |
| before | `Tokens.text-muted` | `#9AA4B2` | **162** |
| after | `Tokens.text` | `#F2F4F7` | **243** |

`#9AA4B2` on a `#1A1F27` panel is a mid grey with roughly 3.9:1 contrast — it
reads as a disabled control, not as an icon. `Tokens.text` gives roughly 15:1.
The running dot (`Tokens.accent-strong`, 4 px) stays the only "running"
indicator, as designed (F1 SHL-AC-02).

### The fix

- The icon is chrome, not status: it is always `Tokens.text`.
- `AppEntry` gained an explicit `available` field (`!app.exec.is_empty()`), so a
  tile with **no launch target** still gets a dimmed treatment that cannot be
  confused with "not running": `tint: Tokens.text-faint` (`#6B7684`) plus
  `opacity: 0.5` on the tile body. Hover and focus-ring treatments are unchanged.
- Accessibility text is unchanged (`Running` / `Not running`), so screen readers
  still hear the status the dot shows.

### Pinned by a test

`shell/tests/layer_pixels.rs` now samples the composed frame at the first
**not-running** dock tile's icon box and asserts
`brightest luma >= 200`:

```
dock tile 3 (AetherPad, not running): brightest icon luma 243   # after the fix
dock tile 3 (AetherPad, not running): brightest icon luma 162   # with the old tint
a not-running dock icon paints at Tokens.text contrast (tile 3 AetherPad:
brightest luma 162; text-muted #9AA4B2 tops out around 163)
```

The old expression fails this test, the new one passes it. No other golden or
snapshot test pinned the icon tint: `compositor_handshake.rs` only counts the
panel-body pixels (`#1A1F27` premultiplied) and explicitly avoids glyph pixels
("glyph antialiasing depends on the host's fonts").

## 2. Click → launch, proven at the shell boundary

The intended path:

```
libinput → compositor pointer.button → wl_pointer.button
  → shell/src/wayland.rs (Dispatch<wl_pointer>::event → take_pointers)
  → shell/src/pointer.rs (PointerRouter::route → PointerPressed/PointerReleased)
  → Slint item hit test → dock tile TouchArea.clicked
  → ShellRoot.dock-chosen → ShellController::dock_chosen
  → note_activation("dock", id)  +  activate_from_dock(id)  +  spawn_if_enabled(id)
```

`shell/tests/pointer_click.rs` already drove that router with a synthetic dock
click, but its outcome assertion was **tautological**: it compared
`active_app` to a non-empty string, and the state is `"AetherOS"` before the
click, so the test passed even if the click never reached the dock handler.

The test now asserts the outcome instead:

1. a recording `Spawner` is installed through `set_spawner`, so the **launch
   request** is observable (`spawn_if_enabled` is off by default in tests);
2. after press + release on tile 0's centre the shell log must contain exactly
   `AETHER_SHELL_ACTIVATE: surface=dock item=<tile id>` — the marker the host
   journal carries (printed by `ShellController::note_activation`);
3. the spawner must have been called once with `launch_argv(<tile id>)`;
4. a second case repeats press + release on a **fresh router** with **no
   `enter` and no `motion`** (a touchpad tap generates no motion), and must
   produce a second launch request at the same coordinates.

Result on the current code, without touching `shell/src/pointer.rs`:

```
test a_socket_style_click_on_the_dock_activates_its_tile ... ok
```

So at the router boundary the shell's press/release composition is correct:
press and release keep the same window coordinates, no `PointerExited` is
emitted between them, and the release hit test is live (not stale). **No fix
was needed in `shell/src/pointer.rs`** — the shell-side gap was the missing
outcome coverage, which is exactly how a regression there would have gone
unnoticed. The reason the owner saw dead clicks is upstream of the shell: the
compositor forwarded zero button events (see the compositor document), and
without `wl_pointer.enter`/`motion` the shell has no surface position with
which to attribute a button (`wl_pointer.button` carries no coordinates).

## 3. Verification run in this session

```
LIBRARY_PATH=/opt/homebrew/lib cargo test -p aether-shell      # all suites green
LIBRARY_PATH=/opt/homebrew/lib cargo build -p aether-shell     # green
```

Suites: 160 lib tests, plus a11y(2), a11y_ui(1), compositor_handshake(7),
effects(6), effects_ui(1), features(1), focus_return(1), greeter(1), host(1),
host_ledger(1), interaction(1), keyboard_wire(1), keymap(1), launcher(4),
layer_host(6), layer_pixels(1), nohang(7), nohang_ui(1), pointer_click(1),
supervise(8) — 0 failed.

Icon-tint numbers came from the headless renderer (`LayerPainter`, 1920×1080,
software renderer), so the before/after values are measured pixels, not a
token comparison only.

## 4. Device acceptance (needs the Dell)

After the next image flash, tap the first dock tile and check, on the device:

```
journalctl -b | grep 'AETHER_SHELL_POINTER' | grep -E 'state=(press|release)'
journalctl -b | grep 'AETHER_SHELL_ACTIVATE: surface=dock'
journalctl -b | grep 'AETHER_SHELL_LAUNCH'
journalctl -b | grep -E 'spawned .* source=registry|spawn .* failed'
journalctl -b -u aether-shell | grep 'AETHER_SHELL_LAYER_FIRST_PAINT'
```

Expected for one tap on tile 0:

- one `state=press` and one `state=release` line on `surface=aether-shell-dock`
  with the **same** `x=`/`y=` and a `window=` position inside the dock;
- `AETHER_SHELL_ACTIVATE: surface=dock item=<id>`;
- the host's launch line for that id (`AETHER_SHELL_LAUNCH: …` in the host
  loop, `spawned <id> source=registry|exec argv=…` in the shell log);
- the app window appears and the tile gains the running dot.

To confirm the compositor produced the button at all:

```
journalctl -b | grep -c 'AETHER_COMPOSITOR_INPUT_BUTTON'
journalctl -b | grep 'AETHER_COMPOSITOR_PRESENT_SUMMARY' | tail -1   # buttons=
```

Visual check: screenshot the dock and sample a not-running tile icon — it must
read near `#F2F4F7`, not `#9AA4B2`.

Headless reproducer for the same tap (no physical input needed):

```
systemd.setenv=AETHER_COMPOSITOR_INJECT_POINTER=x=861,y=1048,button=1
```

which should emit the `state=press`/`state=release` pair and the launch marker
for the tile under the pointer.

## 5. Not verified here

- The physical tap, the compositor's `libinput` tap translation and the real
  launch of an app binary need the Dell; only the shell boundary and the
  rendered pixels were verified on the dev host.
- The dimmed treatment for an `available: false` tile has no tile in the
  shipping registry today (every dock entry has an `exec`), so it is covered by
  code only; there is no fixture with an exec-less app.
