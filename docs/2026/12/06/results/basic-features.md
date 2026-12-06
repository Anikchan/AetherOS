# Basic features round: browser, terminal, Alt+Tab, lid resume

- Date: 2026-12-06
- Machine: Dell, AetherOS. The fixes below were verified bind-mounted and then
  baked into image `47613109082` (sha256 `4dd7aaf2…`), deployed
  2026-12-06T07:00:20Z, 18/18 acceptance checks.
- Owner report: browser cannot open websites, terminal does not work at all,
  basic shortcuts like Alt+Tab do not work, and the OS becomes unresponsive
  after the lid is closed and opened.

## Browser: the app is chrome-only; the image has no web engine

`apps/browser/src/engine.rs` documents the decision: the default engine is
WebKitGTK 6.0, but the embedding "arrives with the hardware session"; today the
seam has `ExternalEngine` (spawns `AETHER_BROWSER_ENGINE` or `xdg-open`) and
`NullEngine`. `open_window()` uses the **demo** controller with `NullEngine`,
so a URL load is recorded and nothing renders.

The image has **no engine**: no `libwebkit2gtk`, no WPE, no `xdg-open`, no
Chromium. This is not a regression; it is an unfinished feature.

Options (owner decision):

1. **Bundle WebKitGTK/WPE** and embed the surface (large: roughly +100 MB,
   over the 150 MB P1 budget; the GL image is already 211 MB).
2. **Hand URLs to an external browser** via `AETHER_BROWSER_ENGINE` (requires
   that external browser to exist in the image).
3. **Defer** the browser and remove it from the dock so it does not look broken.

A text-only HTTP fallback was rejected: it is not a browser and would hide the
gap.

## Terminal: fixed (real PTY)

Root cause: `open_window()` used `TerminalController::with_demo` and the
built-in command demo (`help`, `ls`, `cd`, ...), so no shell was ever spawned.
The PTY/VT modules and `spawn_pty`/`pump`/`write_pty` existed but were not
wired.

Fix (`apps/terminal/src/main.rs`, `lib.rs`, `ui/app.slint`):

- `open_window` uses `TerminalController::new`, calls `spawn_pty(124, 32)`,
  and starts a 16 ms `slint::Timer` that calls `pump(0)`.
- `submit()` writes the prompt line to the PTY when one is open (the demo
  shell is only the fallback).
- The prompt `TextInput` has `focus: true`, so typed/injected keys reach the
  shell.

Device evidence:

```
ps: 21683 /usr/bin/aether-terminal --launch aether-terminal
    21687 /bin/sh
AETHER_TERMINAL_EDIT: touch /tmp/aether-tty-ok
AETHER_TERMINAL_SUBMIT: touch /tmp/aether-tty-ok
AETHER_TERMINAL_PTY: bytes=34
-rw-r--r-- 1 root root 0 /tmp/aether-tty-ok
```

The injected keystrokes reached the prompt, the Enter submitted the line to the
PTY, and the shell created the file. The terminal is real; the first attempt
failed because my test key sequence had a space instead of the second `/`
(`touch /tmp aether-tty-ok`), which the markers showed immediately.

## Alt+Tab: implemented in the compositor

With no shell surface focused, `wl_keyboard` never delivers Alt+Tab to the
shell, so the compositor owns it (`compositor/src/lib.rs`,
`backend/drm.rs`): Alt (evdev 56/100) + Tab cycles focus across the mapped
toplevels, Shift reverses, the key is consumed, and the marker is
`AETHER_COMPOSITOR_ALT_TAB` plus a `reason=alt-tab` focus line.

Device evidence: **PASS**
`AETHER_AGENT: R24 alt-tab switches the focused window switched focus=window-0 windows=2`.

## Lid close/open: session restart on resume

The session unit was `Restart=on-failure`. On suspend the compositor exits
cleanly (status 0), so systemd never restarted it; the shell then looped with
no Wayland socket, which is the "unresponsive after the lid".

Fix:

- `aether-session.service`: `Restart=always`, `RestartSec=1`.
- `usr/lib/systemd/system-sleep/aether-session.sh`: on `post` (resume),
  `systemctl restart aether-session aether-shell`.

Device evidence (manual resume simulation): `systemctl restart aether-session
aether-shell` → new MainPID, both active, `NRestarts=0`, `/run/aether/wayland-0`
and `agent.fifo` recreated, compositor `minimal` + `HW_CURSOR: state=ready`.

## Regression coverage

- **R24** added: Alt+Tab focus cycle (`docs/REGRESSION.md`, 24 rows).
- The agent self-check passes with `skipped=9` for the live-only rows.

## Image `47613109082`

The deployed image carries `Restart=always` and the executable
`/usr/lib/systemd/system-sleep/aether-session.sh`, the Alt+Tab cycle, the real
PTY terminal and R24. The full R01-R24 suite runs on it; the result is appended
below.

## Still open

- Browser engine decision (above).

## Deployed suite on `47613109082`: 22/24

| Row | Result |
| --- | --- |
| R01-R15 | PASS (R03 typing `focus=window-0`, R10 power rows, R12 `full=0`) |
| R16 app open | 398.8 ms — software rasteriser (GL) |
| R17 spotlight open | 397.4 ms — software rasteriser (GL) |
| R18 pointer with panel | PASS `acks=20 presents=11 worst<40 hw_cursor=yes` |
| R19 soak | PASS `cycles=176 windows=2->2 rss=38696->38912K` |
| R20 idle | PASS `present=3 full=0 slow=0` |
| R21 window entry | PASS `worst_frame_ms=375.6` |
| R22 menu open | PASS `marker=600ms painted=620ms` |
| R23 dismiss | PASS `marker=390ms painted-away=410ms` |
| R24 Alt+Tab | PASS `focus=window-0 windows=2` |

The only red rows are the large-surface paint cost that the hardware-GL image
(artifact `47556709623`, 211 MB) removes.

## Owner re-test, 2026-12-06 (evening): three findings

The owner re-tested the deployed image and reported three behaviours that the
suite above does **not** catch. They are recorded here as bugs, not fixed in
this pass (the request was documentation only).

### 1. A dock tile does not bring a running app back

The dock click reaches the shell (`AETHER_SHELL_ACTIVATE: surface=dock
item=<id>`), `activate_from_dock` returns `true` (the `launched` set), and
`dock_chosen` skips the spawn. But the window is **not raised**: the shell only
changes its own `active_app`, and the compositor is never asked to restack the
window. The window stays behind whatever app is on screen.

Root cause: `AetherCompositor::focus_surface` (`compositor/src/lib.rs`) only
calls `keyboard.set_focus`; there is no `raise`/`restack` in the compositor or
`wm.rs`. A dock click is a layer-surface click, which by design does not take
keyboard focus (`pointer_button_at`), so nothing moves the window forward.

### 2. Alt+Tab does not visibly switch

The compositor's focus cycle runs and logs the markers:

```
AETHER_COMPOSITOR_ALT_TAB: surface=window-1 count=3
AETHER_COMPOSITOR_FOCUS: surface=window-1 reason=alt-tab
```

but the same missing raise means the newly focused window can stay behind the
old one. The keyboard focus moves; the screen does not.

**The R24 check is too weak.** It asserts the focus marker, not the visible
stacking. A pass from R24 therefore does not mean "Alt+Tab works" to the user.
R25 (docs/REGRESSION.md) records the missing raise as a GAP; R24 is marked
focus-only.

### 3. Browser

Unchanged: `open_window()` is the demo controller with `NullEngine`, and the
image has no WebKitGTK/WPE/`xdg-open`. A website cannot render. This needs the
engine/size decision already listed above.

## Where we stand

| Area | State |
| --- | --- |
| Mouse lag / pointer entry | **Fixed and visible** (hardware cursor, tier pinned; R01/R18/R21 pass) |
| Context menu open/dismiss | **Fixed and visible** (R22/R23, 180-620 ms) |
| Dock duplicate windows | **Fixed** (176-cycle soak stays at 2 windows) |
| Terminal | **Fixed and verified end-to-end** (real PTY; file created from a typed command) |
| Lid close/open | **Fixed in the image** (`Restart=always` + sleep hook; restart path verified) |
| Menu keyboard (R10), dock icons (R11), idle (R12/R20) | **Pass** |
| **Dock bring-to-front** | **Broken** — focus set, no raise (this section) |
| **Alt+Tab visible switch** | **Broken** — focus set, no raise; R24 too weak |
| **Browser** | **Not implemented** (no engine) |
| App/spotlight open latency | R16/R17 ~398 ms on softpipe; GL artifact built (211 MB, budget decision) |

Deployed image: `47613109082`, sha256 `4dd7aaf2…`, 22/24 on the automated
suite (the two red rows are R16/R17).
