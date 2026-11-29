# D6 — Shell pointer completeness (hover / click / drag) and overlay focus return

- Date: 2026-11-29
- Session: `shell` (territory `shell/**`, this file)
- Crate: `aether-shell`
- Status: **implemented and verified locally** on the macOS dev host with the
  headless compositor (211 tests green). The device checks in §5 remain.

## 1. Gap 1 — pointer semantics

Before this round a `wl_pointer` press/release pair activated a tile and
`enter`/`motion` were forwarded as `PointerMoved` (driving the scene's
`has-hover` styles), but there was no gesture logic: a click-and-move still
activated, and nothing prevented a press on one surface from clicking when the
release arrived on another. The decision now lives in one pure state machine,
`pointer::PointerGesture`, and the router only translates its decisions into
Slint events.

### 1.1 State machine (`shell/src/pointer.rs`)

`DRAG_THRESHOLD = 4.0` window logical pixels.

```text
Idle    --enter----------------------> Hover
Idle    --motion (no press)----------> Hover
Hover   --press (surface/origin/btn)-> Press
Press   --motion, distance <= 4 px---> Hover   (hand jitter; the click stands)
Press   --motion, distance >  4 px---> Cancel  (drag: one PointerExited)
Press   --release on the press surface and button--> Release
Press   --release anywhere else, or another button--> Cancel
Press   --leave----------------------> Leave   (PointerExited, hover cleared)
Cancel  --motion---------------------> Hover   (hover may follow the drag)
Cancel  --release--------------------> Ignore  (a drag never activates)
```

- `Cancel` is dispatched as **`PointerExited`**: Slint's own docs call it the
  teardown event that "clears hover/grab state", so the pressed widget is
  released without a `clicked`. No `PointerReleased` reaches the scene for a
  drag.
- A fast flick that produces no motion event is still a drag: the release
  distance from the press origin is checked too
  (`a_fast_release_far_from_the_press_is_a_drag`).
- A release over a *different* surface (press on the dock, release on the menu
  bar) is a `Cancel`; the scene never sees a release that could pair with the
  press (`a_release_over_another_surface_does_not_click`).
- Within one surface, an off-tile release is still handed to Slint, whose hit
  test only clicks the widget that was pressed; the existing
  `a_socket_style_click…` test asserts a click on transparent dock area
  activates nothing.
- Release with no press is `Ignore`; leave clears the press so a late release
  cannot resurrect it (`leave_abandons_the_press_and_late_events_are_ignored`).

Hover is the scene's `has-hover`: every `Hover` decision dispatches
`PointerMoved`, which is what the dock tiles/tray buttons read
(`shell/ui/surfaces.slint` — `ta.has-hover`). The gesture machine keeps a press
from turning hover into activation.

### 1.2 Socket hook limitation (reported, not changed)

`AETHER_COMPOSITOR_INJECT_POINTER` (`compositor/src/inject.rs`) parses **one**
action per run — `x=..,y=..[,button=..]` — and `enable_headless_input` stores a
single `PointerAction` that is taken once. There is no list/sequence form, so a
motion-then-press-then-release run cannot be injected over the socket. The
socket test therefore stays at the one-click level
(`compositor_handshake.rs::an_injected_click_on_the_dock_activates_its_tile`),
and the full state machine is covered at the router boundary
(`shell/tests/pointer_click.rs`, `pointer::tests`).

## 2. Gap 2 — overlay focus return

Settings, overview and lock are full-screen `Overlay` layer surfaces with
`keyboard: Exclusive` (`shell/src/layers.rs`). The shell's ring used to be
parked on the menu bar when they closed, losing the surface the overlay was
opened from.

### 2.1 Bookkeeping (`shell/src/kbdnav.rs`, `shell/src/app.rs`)

- `kbdnav::FocusReturn` stores the `Focus { surface, index, visible }` an
  overlay replaced; `restore()` consumes it exactly once.
- `ShellController::focus_return` is the one instance.
- `request_overlay` compares the overlay before/after the toggle:
  - overlay appears / is replaced → remember the current focus, then
    `focus_overlay()` moves the ring onto the new surface;
  - overlay closes (`after == None`) → `return_focus()`.
- `return_focus()` restores the saved `Focus`, or falls back to the menu bar
  when nothing was remembered, and logs
  `AETHER_SHELL_FOCUS_RETURN: to=<surface|none>` (surface names are the
  `kbdnav::Surface` names: `menubar`, `dock`, `launcher`, `control-center`,
  `notifications`).
- Paths that close the overlay by writing state directly use the same helper
  (`note_overlay_closed`): `submit_unlock` (lock → previous surface),
  `activate_window` (overview → previous), `launch_app` (launcher → previous).

### 2.2 Compositor-side request (not edited here)

The compositor owns the seat. `AetherCompositor::update_layer_focus`
(`compositor/src/lib.rs:1037`) gives an `exclusive` layer surface the keyboard
on first map, but nothing restores focus when that surface is unmapped or its
overlay closes. Required change, in the compositor's territory:

> When an `exclusive` layer surface takes `wl_keyboard` focus, remember the
> previously focused `WlSurface`. When that layer surface is unmapped (no
> buffer / surface destroyed), call `keyboard.set_focus(previous)` if the
> previous surface is still alive; otherwise focus the topmost toplevel on the
> active workspace. Log the transition again through
> `AETHER_COMPOSITOR_SEAT_FOCUS` so the device journal shows
> `surface=yes`/`surface=none` after the overlay closes.

Until that lands, the shell's ring returns (this commit) but the seat can stay
on the now-unmapped layer surface or become `none`, so typing after closing
Settings/overview/lock may not reach the previously focused app on the device.

## 3. Files changed

| File | Change |
| --- | --- |
| `shell/src/pointer.rs` | `DRAG_THRESHOLD`, `PointerDecision`, pure `PointerGesture`; the router forwards decisions (`PointerMoved`/`Pressed`/`Released`/`Exited`); six new unit tests. |
| `shell/src/kbdnav.rs` | `FocusReturn` and `focus_return_line`; unit test for restore-once and the marker. |
| `shell/src/app.rs` | `focus_return` field, remember/restore in `request_overlay`, `return_focus`, `note_overlay_closed` in unlock/window-activation/launch. |
| `shell/tests/pointer_click.rs` | Hover moves, 4 px drag (release does not activate), release over another surface (already in the shared history: `768ca12`). |
| `shell/tests/focus_return.rs` | Controller-level test: Settings/overview return to the opening surface, lock returns after unlock, `to=none` fallback. |
| `shell/tests/compositor_handshake.rs` | The paced click test accepts `paints >= 2` for the dock as well: press and release can land in separate frames (observed `paints=3` under load), matching the existing run-summary allowance. |

## 4. Verification

```text
$ cargo check --workspace
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.15s

$ cargo test -p aether-shell -p aether-ui
running 154 tests   ... 154 passed; 0 failed   (lib, includes 8 pointer tests)
running 7 tests     ...   7 passed; 0 failed   (compositor_handshake, 27.7 s)
running 2 tests     ...   2 passed; 0 failed   (compositor_handshake support)
...
every suite: ok. Total 211 passed, 0 failed.
```

Targeted:

```text
$ cargo test -p aether-shell --lib pointer::
running 8 tests ... test result: ok. 8 passed; 0 failed
  a_clean_press_and_release_is_a_click ... ok
  movement_past_the_threshold_turns_the_press_into_a_drag ... ok
  a_fast_release_far_from_the_press_is_a_drag ... ok
  a_release_over_another_surface_does_not_click ... ok
  releasing_a_different_button_does_not_click ... ok
  leave_abandons_the_press_and_late_events_are_ignored ... ok

$ cargo test -p aether-shell --test focus_return
running 1 test
test closing_an_exclusive_overlay_returns_the_keyboard_focus ... ok

$ cargo test -p aether-shell --test pointer_click
test a_socket_style_click_on_the_dock_activates_its_tile ... ok
```

The focus test asserts the marker text, the restored `Surface`/index and the
scene property (`focus-surface`), so both the Rust model and the Slint push are
covered.

## 5. Device-gated remainder

1. **Seat focus after closing an overlay** — needs the compositor change in
   §2.2. On the Dell: open Settings from an app window, close it, type; the app
   must receive the keys. Watch the journal for the `SEAT_FOCUS` line after the
   unmap.
2. **Drag with a real pointer** — press a dock tile, move > 4 px, release on
   another tile: no app activates; a plain click still does.
3. **Release outside** — press a tile and release over the menu bar or desktop:
   no activation.
4. **Hover** — moving over tray buttons/tiles shows the hover tint without
   activating (visual check; `has-hover` is font/GPU dependent, so no pixel
   assertion).

The two `CI`-guarded handshake assertions (font-dependent dock layout) are
unchanged and still skip on CI by design.

## 6. Notes

- The compositor's pointer hook is single-action; extending it to
  `x=..,y=..,button=..;x=..,y=..` (a comma/semicolon list) is the compositor
  territory change that would let a full drag run over the socket.
- `AETHER_SHELL_FOCUS_RETURN` is emitted on every overlay close, including the
  `to=none` fallback, so the device journal can distinguish "restored" from
  "no remembered surface".
