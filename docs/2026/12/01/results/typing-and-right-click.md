# Typing and right click (owner blockers, 2026-12-01)

- Date: 2026-12-01 (session: senior-developer, typing + context menu)
- Owner reports (verbatim):
  - "Typing does not work, tried opening terminal and type command. Terminal
    opened but no typing happened."
  - "Right click does not work."
- Territory: `compositor/**`, `shell/src/{context,wayland,host,runtime,main}.rs`,
  `ui/src/lib.rs`, `shell/tests/context_menu.rs`. `shell/ui/**`,
  `shell/src/app.rs` and `shell/src/model.rs` are owned by the in-flight
  menu-bar session and were **not** touched.

## 1. Root causes of the typing bug

Three defects in the keyboard-focus path, each proved by a headless test:

### 1.1 An `exclusive` layer surface never gave the keyboard back

`update_layer_focus` gave the launcher/settings/overview/lock their keyboard on
their first mapped commit, but there was no counterpart on unmap. Closing the
start menu left `wl_keyboard` focus on the now-unmapped launcher surface, so a
focused app window received nothing: every key went to a surface the user could
no longer see. This is the owner's path — open the launcher, launch/return to
the terminal, type: nothing happened.

`update_layer_focus` now tracks the map *transition* and, when an `exclusive`
surface detaches its buffer (or is destroyed), hands the keyboard back to the
last focused toplevel, then to the topmost mapped toplevel, else `none`:

```
AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=return
```

### 1.2 Focus was granted before the window existed

`new_toplevel` called `keyboard.set_focus()` when the client sent
`get_toplevel`, before it had committed a buffer. smithay sends
`wl_keyboard.enter` immediately; a winit/Slint client can drop an `enter` that
arrives before its window is mapped, and nothing re-sends it (the focus target
does not change), so the window could never type. The grant now happens in the
commit handler on the first mapped buffer:

```
AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=new-toplevel
```

### 1.3 Layer focus was granted once per surface object

The guard was `mapped_layer_surfaces.insert()` forever, so re-opening the
launcher (the same layer surface is unmapped and re-mapped) never took the
keyboard again and typing in the launcher search did nothing after the first
time. The guard is now a map-transition set: a re-map is a new grant, a repaint
frame of a mapped panel is not.

### Also fixed on the same path

- Click-to-focus on a layer surface now only steals the keyboard for
  `keyboard_interactivity = exclusive`. Clicking the notification column or the
  control centre (both `on_demand`, neither has text entry) no longer stops an
  app from typing; the dock and the menu bar (`none`) never did.
- Layer-surface margins are applied to placement (`layer_placement`): the
  compositor subtracted margins from the *size* but placed every surface at its
  anchored edge, so the `aether-shell-menu` dropdown and the right-hand panels
  were drawn 28 px too high. The same helper positions the context menu at an
  arbitrary `(x, y)`.

## 2. The test (fails before, passes after)

`compositor/tests/p4_typing_focus.rs`, test
`a_new_window_takes_typing_and_a_closed_overlay_gives_it_back`:

1. a test client's toplevel maps and receives injected key `30`;
2. a second client maps the launcher's `exclusive` layer surface and takes the
   keyboard (the toplevel gets `wl_keyboard.leave`);
3. the launcher detaches its buffer (closes);
4. the same toplevel must receive injected key `48` — **this is the assertion
   that failed before the fix**;
5. a third client opens a second toplevel; the first must get `leave` and must
   not receive the next key, the second must receive it.

Keys are paced by the new test-only
`AETHER_COMPOSITOR_INJECT_KEY_INTERVAL_MS` so the test can move focus between
two keys without racing the frame clock.

Failing-before evidence (the `return_focus_from_layer` call temporarily
disabled, everything else identical):

```
thread 'a_new_window_takes_typing_and_a_closed_overlay_gives_it_back' panicked at
compositor/tests/p4_typing_focus.rs:409:5:
after the exclusive overlay unmaps, the focused window must get the keyboard back;
terminal saw [(30, true), (30, false)], shell saw []
```

Passing-after:

```
test a_new_window_takes_typing_and_a_closed_overlay_gives_it_back ... ok
test right_click_is_forwarded_and_names_the_context_target ... ok
test result: ok. 2 passed; 0 failed
```

The existing `p3_t12_seat_focus` suite (toplevel focus, `on_demand` panel must
not steal, `exclusive` overlay takes, `none` never takes) stays green.

## 3. Right click

### 3.1 Compositor

- Every `BTN_*` was already forwarded to the surface under the pointer; that is
  unchanged, and a test asserts the app receives `BTN_RIGHT` (273) and
  `BTN_MIDDLE` (274).
- `pointer_target` now also hit-tests `Background`/`Bottom` layers, after the
  windows, so a click on empty desktop space has a target (the shell's
  wallpaper surface). It never takes focus (`keyboard_interactivity = none`).
- On a right press it publishes what it hit, in output logical coordinates:

```
AETHER_COMPOSITOR_CONTEXT: target=<window|desktop|dock> x=<px> y=<py> surface=<label>
```

  `window` is a managed toplevel, `dock` is `aether-shell-dock`, `desktop` is a
  Background/Bottom layer surface; the menu bar and other chrome publish nothing.

Apps cannot see events on another client's surface, so the shell follows this
marker in the compositor journal (`--connect --journal <path>`, default
`/var/log/aether/compositor.log`; `FileJournal` now seeks instead of re-reading
the whole file every frame). The shell also opens the menu directly from its own
`wl_pointer` right click when no journal is configured. A left press on any
surface the shell sees, or `Esc`, dismisses. Test-only pacing:
`AETHER_COMPOSITOR_INJECT_KEY_INTERVAL_MS` and
`AETHER_COMPOSITOR_INJECT_POINTER_INTERVAL_MS` (the headless pointer default
stays 0; `AETHER_COMPOSITOR_INJECT_POINTER_AFTER` delays the first action).

### 3.2 Shell context menu

New `shell/src/context.rs` (model + marker lines + CPU painter) and a lazy
`aether-shell-context` layer surface created at the pointer (`top|left`
anchors, margins = pointer, `keyboard_interactivity = none`, explicit 240×240
buffer; the panel is only as tall as its rows). This is the
`aether-shell-menu` dropdown pattern, not the 28 px menu bar. Rows:

| target | rows |
| --- | --- |
| window | Close · Minimize · Maximize · About |
| desktop | Open Terminal · Settings |
| dock | Open · New Window |

Markers:

```
AETHER_SHELL_CONTEXT: target=dock action=open x=861 y=1016 rows=2
AETHER_SHELL_CONTEXT: target=dock item=Open
AETHER_SHELL_CONTEXT: target=dock action=dismiss
```

Choosing a row logs `item=<row>` and closes the menu; `Esc` or a left click
dismisses. The menu is painted from Rust with the design colours and 28 px rows
because `shell/ui/**` is owned by the in-flight menu-bar session; the state
machine and markers do not depend on the painter and can move to a Slint
`MenuSurface` afterwards without touching this contract.

### 3.3 Test

`compositor/tests/p4_typing_focus.rs`:
`right_click_is_forwarded_and_names_the_context_target` asserts the forwarded
`BTN_RIGHT`/`BTN_MIDDLE` on the dock, the desktop and a window, and the three
`AETHER_COMPOSITOR_CONTEXT` targets with the dock's pointer position.

`shell/tests/context_menu.rs` boots the real compositor and the real
layer-shell host, injects right-click → row-click on the dock and on the
desktop, and asserts both `action=open` lines, the `aether-shell-context`
surface bound and painted at 240×240, both `item=<row>` markers and the dismiss
markers.

## 4. Verification (this host, macOS dev, `LIBRARY_PATH=/opt/homebrew/lib`)

| Command | Result |
| --- | --- |
| `cargo test -p aether-compositor` | **126 passed, 0 failed** (+2 new `p4_typing_focus`, lib 106) |
| `cargo test -p aether-shell` | lib **181 passed, 0 failed**; all integration suites green, including new `context_menu` |
| `cargo test -p aether-ui` | **5 passed, 0 failed** (multi-window renderer change) |
| `cargo run -p aether-shell -- --host-check` path | unchanged; handshake `LAYER_HOST_OK` |
| `./compositor/scripts/check-linux-target.sh` | see below |
| `./compositor/scripts/kms-checklist.sh --selftest` | see below |

Timing note: the three socket tests in `compositor_handshake` are paced by the
compositor's frame clock; on a loaded dev host the first software-rendered canvas
takes ~2 s and the shell process startup ~8 s, so their `--hold-ms` was raised
and the paced run's grace follows it. No assertion was weakened (the same markers
are required).

## 5. Device greps (Dell, image with this commit)

```bash
# Typing: open the terminal (dock and launcher), type, close the launcher, type.
journalctl -b -u aether-compositor | grep -E 'AETHER_COMPOSITOR_FOCUS|AETHER_COMPOSITOR_KEY_INJECTED'
# Expected:
#   AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=new-toplevel
#   AETHER_COMPOSITOR_FOCUS: surface=aether-shell-launcher reason=layer
#   AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=return

# Right click: right-click desktop, dock tile, terminal window; click a row.
journalctl -b -u aether-compositor | grep AETHER_COMPOSITOR_CONTEXT
journalctl -b -u aether-shell      | grep -E 'AETHER_SHELL_CONTEXT|name=context'
# Expected compositor: target=desktop / target=dock / target=window with x,y
# Expected shell: action=open at the pointer, item=<row>, action=dismiss
```

Also useful:

```bash
journalctl -b -u aether-shell | grep -E 'AETHER_SHELL_LAYER_FIRST_PAINT: name=context|AETHER_SHELL_CONTEXT'
# AETHER_SHELL_LAYER_FIRST_PAINT: name=context mapped=true buffer=240x240
```

## 6. What still needs the Dell

1. **Typing with a real keyboard** after opening the terminal from the dock and
   from the launcher: the `reason=new-toplevel` focus line and the app actually
   echoing keys. Headless injection proves the seat/focus path, not the physical
   keyboard's `evdev` events (those were already proven by
   `AETHER_COMPOSITOR_INPUT_KEY`).
2. **Launcher close → type in the terminal** (`reason=return`), including the
   launcher re-opened twice (the map-transition fix).
3. **Right click with the touchpad** (two-finger tap on the Dell's clickpad,
   `click_method=clickfinger`): desktop, dock tile, terminal window; the menu at
   the pointer, a row action, Esc and left-click dismissal. The device's
   `AETHER_COMPOSITOR_INPUT_BUTTON: button=273` line confirms the right button.
4. Positions are asserted in output logical pixels on the 1920×1080 eDP-1 panel;
   a different mode only changes the clamping, not the markers.

## 7. Files changed

| File | Change |
| --- | --- |
| `compositor/src/lib.rs` | map-transition layer focus + return, toplevel focus on first buffer, click policy, `AETHER_COMPOSITOR_FOCUS`, desktop hit-test, `AETHER_COMPOSITOR_CONTEXT`, margin placement, key/pointer pacing envs, headless pointer lists |
| `compositor/src/inject.rs` | `INJECT_KEY_INTERVAL_ENV`, `INJECT_POINTER_INTERVAL_ENV` |
| `compositor/src/backend/drm.rs` | placement uses the shared margin-aware helper |
| `compositor/tests/p4_typing_focus.rs` (new) | failing-before typing test + right-click target test |
| `shell/src/context.rs` (new) | context-menu model, markers, CPU painter, unit tests |
| `shell/src/wayland.rs` | context surface/menu lifecycle, pointer/keys routing, journal polling, margins |
| `shell/src/host.rs` | `margin_left`, placement with margins |
| `shell/src/runtime.rs` | `FileJournal` seeks to the offset instead of reading the whole file |
| `shell/src/main.rs` | `--connect --journal` (default image path) for context markers |
| `shell/src/lib.rs` | `pub mod context` |
| `shell/tests/context_menu.rs` (new) | real compositor + real host right-click test |
| `shell/tests/compositor_handshake.rs` | hold/grace raised for the loaded host (same assertions) |
| `ui/src/lib.rs` | headless renderer keeps one window per component (needed for the per-component render path and future Slint menus) |

## 8. Owner acceptance

1. Open Terminal from the dock, type `ls` → the command text appears.
2. Open the launcher, close it, type in Terminal → still types.
3. Open a second window → typing follows the new window.
4. Right-click the desktop / a dock tile / a window → a menu appears at the
   pointer with the rows above; clicking a row and pressing Esc behave.
