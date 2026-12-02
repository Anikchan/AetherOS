# Compositor runtime control channel — `/run/aether/agent.fifo`

- Date: 2026-12-02
- Owner demand: *"I want complete automated testing, autonomous development and
  agent in the OS for regression testing of both UI and backend along with
  features."* The on-device agent (`docs/2026/12/02/results/aether-agent.md`)
  drives the live desktop, so the compositor needs a **runtime** input channel;
  env-at-boot injection (`AETHER_COMPOSITOR_INJECT_*`) cannot move a pointer
  after the shell has mapped.
- Scope: compositor side only (this document). The agent runner, the image unit
  and `os-build/**` are owned by other sessions.

## 1. Enable and open

| Env | Meaning |
| --- | --- |
| `AETHER_COMPOSITOR_AGENT` | `1`/`true`/`yes`/`on` enables the channel. Unset/`0` = no FIFO, no event-loop source, zero cost. |
| `AETHER_COMPOSITOR_AGENT_FIFO` | FIFO path override. Default `/run/aether/agent.fifo`. |

On both backends (headless and DRM) with the variable set, the compositor:

1. creates the parent directory if needed and `mkfifo(3)`s the path when it is
   missing (an existing non-FIFO path is an error, not a crash);
2. opens it `O_RDWR | O_NONBLOCK` — a read-only open would block the compositor
   until an agent connected, and `O_RDWR` also means an empty FIFO answers
   `EAGAIN` instead of EOF;
3. inserts a calloop `Generic` source (`Interest::READ`, `Mode::Level`);
4. logs `AETHER_COMPOSITOR_AGENT: state=listening path=<path>`.

The headless backend also creates its synthetic `wl_seat` (keyboard + pointer)
when the channel is enabled, because `move`/`click`/`key` have no destination
otherwise. A channel failure (permission, path is not a FIFO) logs
`AETHER_COMPOSITOR_AGENT: state=error error=<text>` and the compositor keeps
running.

The agent runs as root (the FIFO lives under `/run/aether`, mode 0700). The
image's compositor unit must set `AETHER_COMPOSITOR_AGENT=1`; that file
(`os-build/**`) is owned by the image session and is **not** changed here.

## 2. Protocol

One command per line, arguments whitespace separated. Complete lines are
dispatched one at a time; a partial line stays buffered and a read that has no
data returns `EAGAIN`, so the event loop is never blocked.

| Command | Effect | Logged args |
| --- | --- | --- |
| `move <x> <y>` | absolute output-logical pointer move through `pointer_move_to` (the same `wl_pointer` motion + damage path libinput uses) | `x=<clamped>,y=<clamped>` |
| `click <1\|2\|3>` | press + release of `BTN_LEFT` / `BTN_MIDDLE` / `BTN_RIGHT` at the current pointer position; also click-to-focus | `button=<1\|2\|3>` |
| `key <evdev>` | press + release of one evdev keycode through the seat keyboard | `evdev=<n>` |
| `keydown <evdev>` | press only | `evdev=<n>` |
| `keyup <evdev>` | release only | `evdev=<n>` |
| `dump <path>` | one-shot PPM of the next presented frame (DRM: read back the composed scanout buffer; headless: CPU-composed frame) | `path=<path>` |
| `ping` | reply naming the focused surface | — |
| `sleep <ms>` | acknowledgement queued for the event-loop tick, after the delay | `ms=<n>` |

Markers, exactly one per command:

```
AETHER_COMPOSITOR_AGENT: cmd=<verb> args=<...> state=ok
AETHER_COMPOSITOR_AGENT: cmd=<verb> args=<...> state=error error=<reason>
```

`ping` is the one verb with two lines (the on-device runner gates its channel
check on `cmd=ping`; the reply carries the focus):

```
AETHER_COMPOSITOR_AGENT: cmd=ping args= state=ok
AETHER_COMPOSITOR_AGENT: state=ready focus=<label|none>
```

`sleep` logs nothing at dispatch time; the tick logs
`AETHER_COMPOSITOR_AGENT: cmd=sleep args=ms=<n> state=ok` once the delay elapsed.

`dump` additionally logs the shared PPM writer's
`AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path=<path> frame=<n> size=WxH bytes=<n>`.
A failed readback logs `AETHER_COMPOSITOR_AGENT: cmd=dump args=path=<path>
state=error error=<reason>` (DRM only: a frame that was scanned out directly
from the client buffer has no composed slot to read).

Validation rules:

- arguments are parsed strictly; `move one two`, `click 9`, `key 0`,
  `key 99999`, `sleep soon` and a bare `dump` log `state=error` with the reason;
- an unknown verb logs `cmd=<verb> args=<rest> state=error error=unknown verb "…"`;
- an empty line is ignored; a line longer than 64 KiB without a newline is
  dropped and reported (`error=line-too-long no-newline`);
- coordinates are clamped to the union of the outputs' logical rectangles
  (headless: `0..3840 × 0..1200`; DRM: the connector's logical mode) **before**
  the move and before the marker is printed, so the marker states what was
  applied;
- nothing panics; the compositor survives any line.

## 3. Focus visibility

`AETHER_COMPOSITOR_FOCUS: surface=<label> reason=<click|new-toplevel|layer|return|focus>`
is logged on every keyboard focus change (the label is the layer namespace or
`window-<id>`). It is emitted from `SeatHandler::focus_changed`, so a change
smithay makes on its own is reported too (with `reason=focus`); focus cleared by
the compositor logs `surface=none reason=<return>`.

This is what lets the agent assert typing: after `click`, `ping` replies
`AETHER_COMPOSITOR_AGENT: state=ready focus=window-3`, and the following
`key` events are delivered to that surface.

## 4. Slow-frame diagnosis

The DRM backend's slow-frame marker now names the layer surfaces whose damage
the frame carried:

```
AETHER_COMPOSITOR_FRAME_SLOW: n=842 elements_ms=12.4 render_ms=118.9 queue_ms=0.7 total_ms=132.0 damage_px=746496 tier=full layers=aether-shell-control-center,aether-shell-menubar
```

`layers=none` means the damage came from windows, the cursor or whole-output
damage, not from a layer surface. Layer namespaces are recorded where
`record_layer_damage` queues their rects and drained into the frame in
`begin_frame`, so the list describes that frame, not the whole session.

## 5. Verification (host, no device)

```
$ LIBRARY_PATH=/opt/homebrew/lib cargo test -p aether-compositor
   Running unittests src/lib.rs … 111 passed; 0 failed
   Running tests/agent_fifo.rs …  1 passed; 0 failed
   Running tests/chrome_layer_damage.rs … 2 passed
   Running tests/p3_t02_headless.rs … 1 passed
   Running tests/p3_t03_xwayland.rs … 1 passed
   Running tests/p3_t05_t06_effects_frames.rs … 2 passed
   Running tests/p3_t07_scanout.rs … 1 passed
   Running tests/p3_t08_no_hang.rs … 1 passed
   Running tests/p3_t09_backend_selection.rs … 9 passed
   Running tests/p3_t12_seat_focus.rs … 1 passed
   Running tests/p3_t13_frames_pointer.rs … 1 passed
   Running tests/p3_t14_layer_content.rs … 1 passed
   Running tests/p4_typing_focus.rs … 2 passed

$ ./compositor/scripts/check-linux-target.sh
    Finished dev [unoptimized + debuginfo] target(s)
    → the DRM backend (agent source, FRAME_SLOW layers, dump readback) type-checks
      for x86_64-unknown-linux-gnu

$ ./compositor/scripts/kms-checklist.sh --selftest
    …
    SELFTEST: PASSED
```

`compositor/tests/agent_fifo.rs` boots the real binary with
`AETHER_COMPOSITOR_AGENT=1` and a private FIFO, maps one xdg toplevel, and
asserts both sides for every command:

- `ping` → `cmd=ping` + `state=ready focus=window-0`;
- `move 500 300` → `cmd=move args=x=500,y=300 state=ok`,
  `AETHER_COMPOSITOR_POINTER: surface=window-0 … event=enter`, and the client's
  `wl_pointer.enter` at surface-local `(116, 84)` (the window rect starts at
  384,216);
- `click 1` → `wl_pointer.button` `BTN_LEFT` press then release;
- `key 30`, `keydown 31`, `keyup 31` → `wl_keyboard.key` evdev `30` press/release
  and evdev `31` press then release, through the seat keyboard;
- `move -50 5000` → `cmd=move args=x=0,y=1199 state=ok` (clamped);
- `click 9`, `move one two`, `teleport 1 2` → `state=error` lines, and the next
  `ping` still answers (the channel survived them);
- `sleep 1500` → no marker within 100 ms (queued, not blocking), then the
  acknowledgement;
- `dump <path>` → `cmd=dump … state=ok`, `DUMP_FRAME_WRITTEN`, and the file is a
  `P6 1920 1080 255` PPM of exactly `1920*1080*3` payload bytes.

## 6. Exact on-device commands

```bash
# The image side (other session): the compositor unit must export
# AETHER_COMPOSITOR_AGENT=1. Then:
ls -l /run/aether/agent.fifo                    # prw-rw-r-- … agent.fifo
printf 'ping\n'        > /run/aether/agent.fifo
printf 'move 960 540\n' > /run/aether/agent.fifo
printf 'click 1\n'     > /run/aether/agent.fifo
printf 'key 28\n'      > /run/aether/agent.fifo  # evdev 28 = Enter
printf 'dump /tmp/desktop.ppm\n' > /run/aether/agent.fifo
printf 'sleep 200\n'   > /run/aether/agent.fifo
```

Read the markers from the compositor's log (the agent uses
`journalctl -b -o cat`, so on the device):

```bash
journalctl -b -u aether-desktop -f | grep -E 'AETHER_COMPOSITOR_(AGENT|FOCUS|FRAME_SLOW)'
```

Expected tail:

```
AETHER_COMPOSITOR_AGENT: state=listening path=/run/aether/agent.fifo
AETHER_COMPOSITOR_AGENT: cmd=ping args= state=ok
AETHER_COMPOSITOR_AGENT: state=ready focus=window-0
AETHER_COMPOSITOR_AGENT: cmd=move args=x=960,y=540 state=ok
AETHER_COMPOSITOR_AGENT: cmd=click args=button=1 state=ok
AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=click   # only when the click changes focus
AETHER_COMPOSITOR_AGENT: cmd=key args=evdev=28 state=ok
AETHER_COMPOSITOR_AGENT: cmd=dump args=path=/tmp/desktop.ppm state=ok
AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path=/tmp/desktop.ppm frame=… size=1920x1080 bytes=…
AETHER_COMPOSITOR_AGENT: cmd=sleep args=ms=200 state=ok
```

The full agent run is `aether-agent` (see `aether-agent.md`).

## 7. Deviations and residuals (stated loudly)

1. **`ping` logs two lines.** The demand specifies the `state=ready` reply only;
   the already-shipped `aether-agent` detects the channel with
   `grep 'AETHER_COMPOSITOR_AGENT: cmd=ping'`. Both consumers are satisfied, but
   a parser that assumes exactly one line per command must allow the extra
   `cmd=ping` line (or gate on `state=ready`).
2. **`dump` on a DRM frame scanned out directly** from a client buffer has no
   composed slot to read back; that request reports `state=error` instead of
   writing a wrong image. With shell chrome on screen the frame is composed and
   the dump is written.
3. **Channel enablement is an image-unit change.** The compositor honours
   `AETHER_COMPOSITOR_AGENT=1`; until the unit sets it, `/run/aether/agent.fifo`
   does not exist and the agent reports `channel=absent`. `os-build/**` is owned
   by another session and is untouched here.
4. **`FRAME_SLOW` layer attribution** is populated by layer-surface damage only.
   Window, cursor and whole-output damage report `layers=none`.
5. The headless `dump` composes on the CPU from the same element plan as the
   boot-time diagnostic dump; it is a regression aid, not a pixel-exact
   screenshot of a GPU frame.
