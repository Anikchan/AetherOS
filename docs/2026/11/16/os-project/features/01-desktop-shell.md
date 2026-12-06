# F1 — Desktop Shell

Owner component: `kuttu-shell` (menu bar, dock, launcher, control center, notifications, lock screen, file manager, overview) on top of `kuttu-compositor`.

Priority key: MVP (needed for the first daily-driver build), v1 (needed for release), Later (after release).

## 1. Feature List

| ID | Feature | Priority | Description |
| --- | --- | --- | --- |
| SHL-01 | Menu bar | MVP | Top bar with the active app name, its menus, system tray, clock, and a status menu. Height 28 px (see D1). |
| SHL-02 | Dock | MVP | Bottom or side dock with pinned and running apps, running indicators, drag to reorder, badge counts, auto-hide. |
| SHL-03 | Launcher and search | MVP | Full-screen or panel launcher. Search apps, files, settings, and simple calculations. Keyboard-first. |
| SHL-04 | Control center | MVP | Quick panel for Wi-Fi, Bluetooth, sound, brightness, Focus, and display settings. |
| SHL-05 | Notification center | MVP | Grouped notifications by app. Focus modes that mute notifications by schedule or by app. |
| SHL-06 | Window management | MVP | Window controls (close, minimize, maximize), drag to snap to halves and quarters, double-click title bar to maximize. |
| SHL-07 | Tiling mode | v1 | Per-workspace tiling layout with keyboard shortcuts. Windows can float or tile per app. |
| SHL-08 | Spaces and overview | v1 | Multiple workspaces. Overview shows all windows and workspaces. Three-finger swipe to switch. |
| SHL-09 | Glass material system | MVP (prototype), v1 (full) | Translucent panels with blur, tint, and edge highlight. Effect tiers in F6 and D1. |
| SHL-10 | Lock screen and login | MVP | Password or PIN unlock. Fast user switching later (v1). |
| SHL-11 | Settings app | MVP | Categories: display, sound, network, power, keyboard, mouse and touchpad, apps, privacy, appearance, about. Each change writes to config (F4). |
| SHL-12 | File manager | MVP | List, column, and icon views. Basic copy, move, rename, trash. Tags and quick preview later. |
| SHL-13 | Quick preview | Later | Press Space on a file to preview it. |
| SHL-14 | Gestures | v1 | Touchpad: three-finger swipe (spaces), four-finger pinch (overview), two-finger scroll. |
| SHL-15 | Multi-monitor and HiDPI | MVP | Different scales per monitor. Arrangement and mirroring. |
| SHL-16 | Appearance | v1 | Light, dark, and automatic (time-based) themes. Accent color. Wallpaper. |
| SHL-17 | Screenshot and recording | MVP | Area, window, and full-screen capture. Screen recording to a file. |
| SHL-18 | Accessibility | MVP (base), v1 (full) | Screen reader via AT-SPI, keyboard navigation for all shell features, high contrast, reduce transparency, reduce motion, text scaling. |

## 2. Window Controls and Behavior

- Window buttons are an original design (see D1). They are placed at the left of the title bar by default. Position is configurable (F4).
- Double-click on a title bar toggles maximize.
- Dragging a window to a screen edge shows a snap preview. Release snaps to the half or quarter.
- Windows of the same app group in the dock and in the overview.

## 3. Glass Material Behavior

- Glass applies to panels, menus, the dock, the control center, and notifications. It does not apply to document content.
- The compositor provides the blurred background. The shell provides the tint and highlight.
- Effect tiers:
  - Full: blur, saturation, tint, edge highlight, subtle edge refraction.
  - Reduced: blur at half resolution, no refraction.
  - Minimal: solid tinted panels with a border (used on low-end GPUs and when "reduce transparency" is on).
- Tier is chosen at startup from a GPU capability check and can be changed in settings (F4).

## 4. Dependencies

- P3 compositor (windows, layer shell, effects pipeline).
- F2 process manager (app state for the dock and overview).
- F4 configuration (all settings).

## 5. Acceptance Criteria

| ID | Criterion | Result |
| --- | --- | --- |
| SHL-AC-01 | Menu bar shows the active app menu and updates within 100 ms of focus change | Implemented, headless-verified (2026-11-23) — menus are property-driven; the 100 ms figure needs compositor focus events (P3-T02) |
| SHL-AC-02 | Dock shows running indicators; a closed app's indicator disappears within 1 s | Implemented, headless-verified — indicator is bound to `App.running`; live timing needs the session |
| SHL-AC-03 | Launcher opens by keyboard shortcut within 200 ms and finds apps by partial name | Implemented, headless-verified — Super+Space opens it, ranking is a pure function (no I/O) and partial names rank above substrings |
| SHL-AC-04 | Control center changes Wi-Fi, Bluetooth, volume, and brightness | Implemented, headless-verified with mock services — nmcli/bluetoothctl/wpctl/brightnessctl adapters exist; 2026-11-27 adds the Full/Reduced/Minimal effects-tier switch (persisted, published to the compositor, verified by `kuttu-shell --effects-check`); on-device confirmation pending |
| SHL-AC-05 | Focus mode hides notifications during the scheduled time and shows them after | Implemented, headless-verified — the daily window comes from `notifications.toml` (`focus-start`/`focus-end`, overnight supported), manual Focus runs two hours, the minute tick expires it and refreshes cards and badge; the settings pane edits the keys |
| SHL-AC-06 | Snap to halves and quarters works with a mouse drag and a keyboard shortcut | Not tested — compositor work (P3-T04) |
| SHL-AC-07 | Glass tiers switch without restart; Minimal tier used when reduce transparency is on | Implemented, headless-verified (2026-11-27) — the control centre's Full/Reduced/Minimal switch writes `theme.effects-tier` through kuttu-config, every panel re-renders at the resolved tier, and `theme.reduce-transparency` forces Minimal (D1 §9). The running compositor reads `KUTTU_COMPOSITOR_EFFECT_TIER` at startup, so a tier change applies to the next compositor start; `kuttu-shell --effects-check` reads the compositor's own markers and reports the mismatch instead of claiming a live switch. Live full→reduced switch on the Dell is the remaining on-device step |
| SHL-AC-08 | Lock screen rejects a wrong password and accepts the right one | Implemented, headless-verified (2026-11-26) — the screen is modal (scrim, Escape and shortcuts cannot dismiss it), five wrong attempts rate-limit the surface, and authentication goes through an `Authenticator` backend: greetd + PAM for login, `libpam` (`kuttu-lock` service) for the in-session lock, with the salted-digest prototype as the development fallback. PAM FFI is type-checked (`cargo check --features pam`); on-device PAM confirmation pending the image build |
| SHL-AC-09 | Every settings category opens and every change is written to the config file | Implemented, headless-verified — categories switch the page (clicked in the test), rows are generated from the F4 schema, each shows file+key, and writes are atomic and read back from disk |
| SHL-AC-10 | Two monitors with different scales work without restart | Partially verified (headless, 2026-11-26) — the compositor's `p3_t02_headless` test asserts two outputs at 1× and 1.5× including the logical layout, and the shell verifies the configure size per output with `kuttu-shell --host-check` (menubar 1920×28 on a 1.5×/1920-logical panel). Live re-scale on a real second monitor pending the on-device run |
| SHL-AC-11 | Screen reader announces menu bar items and launcher results | Partially verified — every interactive element sets an accessible role/label (asserted by the headless tests); AT-SPI session pending |
| SHL-AC-12 | Reduce motion, reduce transparency and text scale apply to every shell surface; every shell surface is reachable by keyboard and the focus indicator is always visible | Implemented, headless-verified (2026-11-27) — `theme.reduce-motion` collapses slides to a 120 ms fade, `theme.reduce-transparency` forces Minimal (SHL-AC-07) and `theme.text-scale` (100–200 %) scales the font tokens, menu bar and row heights; Tab/Shift+Tab reach the menu bar, dock, launcher, control centre and notifications with a 2 px accent ring. On-device visual confirmation and AT-SPI announcement pending |

Evidence: `docs/2026/11/23/results/p4-shell-and-apps.md` and
`docs/2026/11/23/results/screenshots/`. As of 2026-11-29 the shell binds and
paints its eager surfaces on the Dell panel (§9.1) and the boot/failsafe chain
is exercised (§17); none of the rows above has been re-graded on the device.

Status values: Not tested, Pass (date and evidence), Fail (ticket ID).

## 6. Open Questions

- Dock position default: bottom (macOS-like) or side. Decide with the owner (Q1 relates to the visual reference). **Status: the implementation ships a bottom dock; the config key `shell/dock.toml: position` is accepted by the schema but only `bottom` is rendered so far.**
- Whether to include a start-menu-style layout as an option (Windows-friendly users). Proposed: yes, as a launcher layout option in v1. **Status: the launcher is the macOS-like centred panel; the start-menu layout remains a v1 option.**

## 7. Implementation Notes (2026-11-23)

- The shell is `shell/` (Rust + Slint); the visual language, widgets and icons
  live in the shared `ui/` crate so the default apps match.
- Every surface is rendered headlessly in CI-able form; screenshots are the P4
  evidence.
- Keyboard shortcuts: Super+Space (launcher), Super+A (overview), Super+N
  (notifications), Super+C (control centre), Super+L (lock), Super+F (Focus),
  arrows + Enter in the launcher, Esc closes any overlay. Names match the
  `input/keybindings.toml` keys.
- Keyboard navigation (SHL-18): Tab/Shift+Tab move between the menu bar, dock,
  launcher, control centre and notifications; arrows wrap inside a surface;
  Enter/Space activate; the focused item shows a 2 px accent ring (see §13).
- The on-device gate for this document's acceptance table was the layer-shell
  host from P3-T02 plus greetd/PAM for the lock screen. The host landed
  (2026-11-28: it binds, configures and paints its surfaces on the real output,
  §9), so what is left is a clean on-device session and the PAM build (§8,
  §18).

## 8. Login and Lock Screen (P4-T06, 2026-11-26)

Two surfaces share one protocol implementation:

- **Login (before a session exists).** `kuttu-greeter` runs as the unprivileged
  `greeter` user under greetd. It speaks the documented greetd IPC protocol
  (`shell/src/greetd.rs`: native-endian `u32` length prefix + JSON, requests
  `create_session` / `post_auth_message_response` / `start_session` /
  `cancel_session`, replies `auth_message` / `success` / `error`). greetd runs as
  root and executes PAM itself, so **the greeter holds no credentials logic**.
  The login state machine (`shell/src/greeter.rs`) answers `info`/`error`
  messages with no response, returns the first `visible`/`secret` prompt to the
  UI, counts `auth_error` failures and cancels the session after
  `max_attempts`. `GreeterController` (`shell/src/greeter_app.rs`) drives the
  `GreeterRoot` surface: one "Sign in" press performs create-session, the typed
  password response and start-session.
- **Lock (inside a running session).** There is no greetd to ask, so the lock
  screen uses the `Authenticator` trait (`shell/src/auth.rs`). With
  `--features pam` the shell authenticates against the `/etc/pam.d/kuttu-lock`
  service through a small `libpam` binding (`pam_start` / `pam_authenticate` /
  `pam_acct_mgmt` / `pam_end`, plus one conversation callback) — but that
  feature is opt-in and the image does not pass it (2026-11-29: `post-build.sh`
  builds `cargo build --release -p kuttu-shell`), so the image currently runs
  the prototype (§18). Only `PAM_SUCCESS` unlocks; `auth_error`, `maxtries`
  and account states show a specific message; service errors show "unavailable"
  and do not count as a wrong password. The FFI compiles only with the feature,
  so the macOS development host and default CI builds use the salted-digest
  prototype (the demo account `kuttu`/`kuttu`).

Deployment files live in `shell/greetd/`:

| File | Installed as | Purpose |
| --- | --- | --- |
| `greetd-config.toml` | `/etc/greetd/config.toml` | terminal VT and `default_session` = `kuttu-greeter` |
| `greeter.toml` | `/etc/kuttu/greetd/greeter.toml` | pre-filled user, attempt budget, session command and environment |
| `kuttu-lock.pam` | `/etc/pam.d/kuttu-lock` | auth/account only, no session or password change |

Behaviour and evidence:

- `kuttu-greeter --status` reports the socket, session command and whether the
  build links PAM; `--render <dir>` writes `greeter-login.png` and
  `greeter-denied.png`; `--stdin` logs in on a terminal (usable in the QEMU
  image before the layer-shell host lands).
- Tests: greetd framing and every response variant; request JSON exactly as
  documented; a real UNIX-socket round-trip; login flow (prompt, info skipping,
  denial with attempts left, lockout, missing greetd, refused start); greeter
  controller (single-press login, retry, visible prompt, lockout, backend
  unavailable); PAM status mapping and conversation; lock-screen rate limit and
  backend selection.
- Remaining on-device step: build the image with `--features pam`, install the
  three files and confirm SHL-AC-08 against the real account.

## 9. Layer-shell host contract (P3-T02 → P4, 2026-11-26)

The shell's nine layer surfaces (background, menu bar, dock, launcher,
notifications, control centre, and the three full-screen overlays settings,
overview and lock) are described once, in `shell/src/layers.rs`.
`shell/src/host.rs` is the shell-side half of the contract with the compositor:

- `plan()` turns each descriptor into the exact `zwlr_layer_surface_v1` request
  (namespace, layer enum, anchor bitfield, requested size, exclusive zone,
  keyboard interactivity), so the device host has nothing to decide.
- `negotiate()` mirrors the compositor's size rules, so the shell draws a
  surface at the size it will be configured to.
- `BindingReport::scan()` reads the compositor's markers
  (`KUTTU_COMPOSITOR_OUTPUT`, `..._LAYER_SURFACE`, `..._LAYER_CONFIGURE`) and
  fails when a surface never bound, bound without a configure, moved layer or
  was configured at a different size.

```sh
kuttu-shell --host-plan                      # requests the host sends
kuttu-shell --host-check /tmp/compositor.log # exit 0 only when all bind+configure
cargo test -p kuttu-shell --test layer_host  # 6 tests, drives the real binary
```

### 9.1 Nine surfaces, three of them lazy (2026-11-29)

The table below is `layers.rs` as it ships, at 100 % text scale on a 1920×1080
output (`keyboard` is the `zwlr_layer_surface_v1.keyboard_interactivity` value:
0 none, 1 exclusive, 2 on_demand):

| # | name | namespace | layer | anchors | size (logical) | zone | margin top | keyboard | created |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | background | `kuttu-shell-background` | Background (0) | all four (15) | 0×0 → fills 1920×1080 | −1 | — | none | boot |
| 2 | menubar | `kuttu-shell-menubar` | Top (2) | top+left+right (13) | 0×28 | 28 | — | none | boot |
| 3 | dock | `kuttu-shell-dock` | Top (2) | bottom (2) | 720×64 | 0 | — | none | boot |
| 4 | launcher | `kuttu-shell-launcher` | Overlay (3) | none (0) | 640×420 | 0 | — | exclusive | boot |
| 5 | notifications | `kuttu-shell-notifications` | Top (2) | top+bottom+right (11) | 360×0 → 1052 | 0 | 28 | on_demand | boot |
| 6 | control-center | `kuttu-shell-control-center` | Top (2) | top+bottom+right (11) | 340×0 → 1052 | 0 | 28 | on_demand | boot |
| 7 | settings | `kuttu-shell-settings` | Overlay (3) | all four (15) | 0×0 → fills 1920×1080 | −1 | — | exclusive | **lazy** |
| 8 | overview | `kuttu-shell-overview` | Overlay (3) | all four (15) | 0×0 → fills 1920×1080 | −1 | — | exclusive | **lazy** |
| 9 | lock | `kuttu-shell-lock` | Overlay (3) | all four (15) | 0×0 → fills 1920×1080 | −1 | — | exclusive | **lazy** |

- **Background.** A full-output `Background`-layer surface so the first boot
  shows the design wallpaper instead of the compositor's clear colour;
  `exclusive_zone: -1` reserves nothing and `keyboard: none` means it never
  takes input.
- **Text scale.** The menu bar is `28 × text-scale`, the two right-hand panels
  widen by 140 px per extra scale step, the launcher grows by 100 px of height
  per step (`specs_at()`), clamped to 100–200 %.
- **Lazy overlays.** Settings, Overview and Lock are created the first time
  their panel opens (`ensure_overlays` in `shell/src/wayland.rs`) and unmapped
  when it closes; the boot journal therefore has six surfaces, and a boot does
  not pay for three full-output buffers nobody opened. An overlay is kept after
  its first use rather than destroyed (§18).

The two commands are the acceptance contract:

- `--host-plan` always lists **all nine** `LAYER_REQUEST` lines
  (`name namespace layer anchors size exclusive_zone keyboard`) and ends with
  `KUTTU_SHELL_LAYER_PLAN_OK`.
- `--host-check <log|->` scans a compositor log and prints one
  `LAYER_SURFACE name=… namespace=… bound=… lazy=… configured=… expected=WxH ok=…`
  line per planned surface, then `KUTTU_SHELL_LAYER_HOST_OK` (exit 0) or
  `KUTTU_SHELL_LAYER_HOST_PROBLEM: …` lines and
  `KUTTU_SHELL_LAYER_HOST_FAILED` (exit 1). An unbound *lazy* surface is
  `ok=true` (expected later); an unbound eager surface, a missing configure, a
  different layer or a different size is a failure.

Connect-side markers on a fresh session (`--connect`), six created of nine
planned:

```
KUTTU_SHELL_LAYER_PLANNED: name=background … layer=Background lazy=false created=true
KUTTU_SHELL_LAYER_PLANNED: name=settings … layer=Overlay lazy=true created=false
KUTTU_SHELL_LAYER_HOST_READY: planned=9 created=6 configured=6 mapped=3 painted=3
```

with `--act settings` (or `overview`/`lock`) the same run reports
`planned=9 created=7` and a `KUTTU_SHELL_LAYER_PAINT: name=settings
mapped=true buffer=1920x1080` line. The compositor answers with
`KUTTU_COMPOSITOR_LAYER_SURFACE: namespace=… layer=…` and
`KUTTU_COMPOSITOR_LAYER_CONFIGURE: namespace=… size=…` for every bound
surface, which is exactly what `--host-check` consumes.

Status: verified on the development host (headless compositor, 2026-11-27/28)
**and against the real hardware log**. `--host-check` on the 2026-11-28
deployment round's compositor log exits 0:

```
$ kuttu-shell --host-check docs/2026/11/28/results/deploy-20261128T172608Z/compositor-live.log
LAYER_HOST output=eDP-1 logical=1920x1080
LAYER_SURFACE name=background namespace=kuttu-shell-background bound=true lazy=false configured=1920x1080 expected=1920x1080 ok=true
LAYER_SURFACE name=menubar namespace=kuttu-shell-menubar bound=true lazy=false configured=1920x28 expected=1920x28 ok=true
LAYER_SURFACE name=dock namespace=kuttu-shell-dock bound=true lazy=false configured=720x64 expected=720x64 ok=true
LAYER_SURFACE name=launcher namespace=kuttu-shell-launcher bound=true lazy=false configured=640x420 expected=640x420 ok=true
LAYER_SURFACE name=notifications namespace=kuttu-shell-notifications bound=true lazy=false configured=360x1052 expected=360x1052 ok=true
LAYER_SURFACE name=control-center namespace=kuttu-shell-control-center bound=true lazy=false configured=340x1052 expected=340x1052 ok=true
LAYER_SURFACE name=settings namespace=kuttu-shell-settings bound=false lazy=true configured=none expected=1920x1080 ok=true
LAYER_SURFACE name=overview namespace=kuttu-shell-overview bound=false lazy=true configured=none expected=1920x1080 ok=true
LAYER_SURFACE name=lock namespace=kuttu-shell-lock bound=false lazy=true configured=none expected=1920x1080 ok=true
KUTTU_SHELL_LAYER_HOST_OK
```

Evidence: `docs/2026/11/26/results/p3-t02-layer-host-wiring.md`,
`docs/2026/11/27/results/shell-overlays-pacing.md` and
`docs/2026/11/28/results/deploy-20261128T172608Z/compositor-live.log`.

## 10. Effect-tier control (P4-T04 ↔ P3-T05, 2026-11-27)

The control centre's effects row is the user-facing half of the compositor's
glass tiers. The whole contract is one environment variable plus the
compositor's markers, so neither side needs a new protocol:

| Side | Interface |
| --- | --- |
| Shell → compositor | `KUTTU_COMPOSITOR_EFFECT_TIER=full\|reduced\|minimal` (read once at startup) |
| Shell → config | `theme.effects-tier` and `theme.reduce-transparency` in `~/.config/kuttu/theme/tokens.toml` |
| Compositor → shell/harness | `KUTTU_COMPOSITOR_EFFECT_TIER`, `..._EFFECT_TIER_SWITCH`, `..._EFFECT_SUMMARY`, `..._FRAME`, `..._FRAME_CALLBACKS`, `..._IDLE`, `..._FRAME_STATS` |

Rules (`shell/src/effects.rs`):

- Full is the default; Reduced is half-resolution blur without refraction;
  Minimal is solid tinted panels (D1 §4).
- `reduce-transparency = true` always resolves to Minimal, whatever tier is
  requested — an accessibility override, not a preference.
- The settings app's Appearance page and the control centre write the same key,
  so both paths agree and a fresh shell instance sees the persisted tier.
- The running compositor keeps its tier until restart (runtime switches come
  from its own frame-budget policy), so the shell never claims a live switch;
  `--effects-check` compares the log with the setting and names the mismatch.

```sh
kuttu-shell --effects-tier                     # effective tier, one word
eval "$(kuttu-shell --effects-env)"            # export the compositor env
kuttu-shell --effects-check /tmp/compositor.log # exit 0 only when tier+frames+idle agree
cargo test -p kuttu-shell --lib effects         # 8 unit tests
cargo test -p kuttu-shell --test effects        # 6 command tests
cargo test -p kuttu-shell --test effects_ui     # control-centre switch
```

Evidence: `docs/2026/11/27/results/p4-t04-t18b-effects-and-browser-security.md`.

## 11. No-hang dialog, shell watchdog and safe mode (G-NH2, 2026-11-27)

The compositor never waits for an app (P3-T08): it pings each client, logs a
frame gap and watches the shell's commits. The shell's half is the user
decision and the restart policy, and it needs no new protocol — only the
compositor's journal:

| Signal (compositor) | Shell action (`shell/src/nohang.rs`) |
| --- | --- |
| `KUTTU_COMPOSITOR_APP_STATE: client=… state=not_responding after_ms=…` | raise `NotRespondingDialog` for that client (app name from the dock/`.desktop` registry) |
| `KUTTU_COMPOSITOR_APP_STATE: client=… state=responsive recovered=true` | close the dialog; the app recovered on its own |
| `KUTTU_COMPOSITOR_SHELL_WATCHDOG: state=timeout timeouts=…` | count a restart; three stalls arm safe mode on the next start |

Rules:

- One dialog at a time (FIFO by client id); other hung apps queue behind it.
- **Wait** closes the dialog for 15 s and re-offers it while the app is still
  hung, so the user is never trapped in a modal loop.
- **Force Quit** closes it and emits `KUTTU_SHELL_NOHANG_TERMINATE: client=…`;
  the host/compositor ends the client (xdg unresponsive error). Windows of every
  other app are untouched.
- The dialog is drawn above every overlay, including the lock screen: a hung app
  must never hide the user's way out.
- Safe mode counts **consecutive starts that never reached "session ready"**
  (`~/.config/kuttu/shell/session.json`): three in a row, or three shell-watchdog timeouts,
  set it. It resolves the glass tier to Minimal (G-NH2 "reduced session") and
  shows an amber banner with **Reset**; `--start-confirm` clears the count but
  keeps the banner until that reset.

```sh
kuttu-shell --nohang-check /tmp/compositor.log  # exit 0 only for a hang ≤ 6 s
kuttu-shell --start-begin [journal]             # count a start (arms safe mode)
kuttu-shell --start-confirm                     # the session bound its surfaces
kuttu-shell --safe-mode-reset                   # leave safe mode (banner Reset)
kuttu-shell --interactive [--journal <log>]     # run the shell host (see §12)
cargo test -p kuttu-shell --lib nohang           # 12 unit tests
cargo test -p kuttu-shell --test nohang          # 7 command tests
cargo test -p kuttu-shell --test nohang_ui       # dialog + banner
```

Status: dialog state machine, safe-mode ledger and marker contract verified
headlessly; on-device steps are in §1c of
`docs/2026/11/26/results/on-device-acceptance-harness.md`. Evidence:
`docs/2026/11/27/results/g-nh2-shell-nohang.md`.

## 12. Interactive shell host (`shell/src/runtime.rs`, 2026-11-27)

The state machines above only matter if something runs them. `kuttu-shell
--interactive` is that host:

- **Journal in.** `Journal` is a trait: `FileJournal` follows the compositor log
  by byte offset (complete lines only; a rotated file restarts from zero) and
  `MemoryJournal` is the test/fixture source. Nothing in the shell speaks a new
  protocol to the compositor.
- **Timer out.** Each 250 ms step reads the new journal lines, applies every
  `KUTTU_COMPOSITOR_APP_STATE` decision with `observe_health`, folds
  `KUTTU_COMPOSITOR_SHELL_WATCHDOG` into the ledger, and (once per second) ticks
  the wait grace with `tick_dialog`, so a **Wait** re-offers on its own.
- **Surfaces presented.** Every step shows the Slint `ShellRoot`, pumps timers
  and animations and requests a redraw. `--frames-out <dir>` captures PNG frames
  as evidence on the software renderer; on an image with a display backend the
  capture is skipped, not fatal.
- **Markers published.** Everything the controller logs — dialog raised,
  Wait/Force Quit, recovery, `KUTTU_SHELL_NOHANG_TERMINATE`, safe mode, reset —
  is printed to the shell's own journal, so the supervisor/compositor consumes
  the terminate intent from there. `ShellHost::take_terminations` also hands the
  client ids to an in-process supervisor.
- **Session ledger handshake.** `start()` counts the launch before any surface
  exists (`--start-begin`), folding the previous run's watchdog markers first;
  the first presented frame confirms it (`--start-confirm`). A crash between the
  two is a failed start, which is exactly what safe mode counts.

```sh
kuttu-shell --interactive --journal /var/log/kuttu-compositor.log   # on the image
kuttu-shell --interactive --journal fixture.log --frames 4 \
    --act force-quit --frames-out /tmp/shots                          # harness form
cargo test -p kuttu-shell --test host          # journal → dialog → action → terminate
cargo test -p kuttu-shell --test host_ledger   # start/confirm/safe mode through the host
```

`--act wait|force-quit` presses the dialog button once when a dialog is on
screen; it calls the same `dialog_action` the Slint callbacks do, so a scripted
press and a click are indistinguishable in the journal. `--frames 0` (the
default) runs until the service manager stops the process.

Hardware-gated: the layer-shell `Platform` that maps these surfaces on a real
output landed on 2026-11-28 (it maps and paints on the image, §9); the
compositor's side of the terminate intent
(`KUTTU_SHELL_NOHANG_TERMINATE`) is still not consumed by anything, so a
Force Quit is published and logged but no client is ended by it yet. The loop
itself, the ledger and every marker are covered headlessly. Evidence:
`docs/2026/11/27/results/g-nh2-shell-host.md`.

## 13. Accessibility: motion, transparency, text scale, keyboard (SHL-18, 2026-11-27)

Design D1 sections 8–9 define the contract; `shell/src/a11y.rs` resolves it and
`shell/src/kbdnav.rs` owns keyboard navigation. Three settings keys, all in
`theme/tokens.toml`, drive the surfaces:

| Key | Values | Effect |
| --- | --- | --- |
| `theme.reduce-motion` | `true` / `false` | Slides and spring-like moves collapse to `0 ms`; every remaining transition is a **120 ms fade** (`motion-slide`, `motion-base`, `motion-fade` in `ui/design.slint`) |
| `theme.reduce-transparency` | `true` / `false` | Forces the **Minimal** glass tier over any requested tier (SHL-AC-07, D1 §9) |
| `theme.text-scale` | `100%` … `200%` (25 % steps, arbitrary values clamped) | Scales every font token, the menu bar height and the row heights the shell owns |

- **One token binding.** `ui/design.slint` computes `font-*` and
  `menubar-height` from `Tokens.text-scale` and `motion-*` from
  `Tokens.reduce-motion`; `ShellController::sync` sets both globals
  (`ui.global::<Tokens>()`), so no surface threads accessibility properties by
  hand. A fresh shell reads the persisted values before the first frame (within
  a boot: on the image `/home` and `/var` are tmpfs, so nothing survives a
  reboot — §18).
- **Settings app.** `Appearance` gains a "Text scale" select row next to
  "Reduce motion"; both write the same keys the control centre and the CLI read,
  so the settings app, the session environment and the harness agree.
- **Keyboard navigation.** Tab / Shift+Tab move between the menu bar, dock,
  launcher, control centre and notifications (empty surfaces are skipped); the
  arrows move and wrap inside one surface; Enter/Space activate the focused item
  through the same handler as a click; Escape closes the overlay. In the
  launcher the arrows move the search selection and the focus ring follows it.
  Enter on a notification marks it read (the dismiss button stays the mouse
  path); Enter on a settings value cycles it; Enter on a slider nudges it 10 %.
- **Focus indicator.** Exactly one item is focused; the focused widget draws the
  D1 §9 outline — `Tokens.focus-ring` (2 px) in `Tokens.focus-ring-color`
  (`#4C8DFF`) — and exposes `accessible-description: "Focused"` so AT-SPI and
  the headless tests see the same state. The shell reports
  `focus-ring-width` / `focus-ring-color` on `ShellRoot` so the harness can
  assert the contract without reading pixels.

```sh
kuttu-shell --a11y-status                     # resolved settings + keyboard plan
eval "$(kuttu-shell --a11y-env)"              # export KUTTU_SHELL_* for apps
kuttu-shell --render-a11y <dir>               # 150 %/200 % and focus-ring evidence
cargo test -p kuttu-shell --lib a11y          # 6 unit tests (settings, clamp, markers)
cargo test -p kuttu-shell --lib kbdnav        # 5 unit tests (order, wrap, skip)
cargo test -p kuttu-shell --test a11y         # 2 command tests (status + env)
cargo test -p kuttu-shell --test a11y_ui      # settings + keyboard + focus ring in the widget tree
```

Environment contract for apps (the shell publishes, the app honours):

| Variable | Meaning |
| --- | --- |
| `KUTTU_SHELL_REDUCE_MOTION` | `1` when motion is reduced |
| `KUTTU_SHELL_REDUCE_TRANSPARENCY` | `1` when panels must be solid |
| `KUTTU_SHELL_TEXT_SCALE` | factor, `1.00`–`2.00` |
| `KUTTU_SHELL_MOTION_MS` / `_FADE_MS` | resolved durations |
| `KUTTU_SHELL_FOCUS_RING_PX` | always `2` |

Status: headless-verified on the development host at 100–200 % and with motion
reduced. Hardware-gated: the visual check of the ring and the 2× layout on the
Dell panel, plus the AT-SPI announcement of the focused item (needs the image's
AT-SPI session). Evidence: `docs/2026/11/27/results/shl-18-accessibility.md`.

## 14. Rendering path: Slint scene into the layer buffers (2026-11-29)

The shell does not emulate a desktop window: it renders one composed Slint scene
and cuts it into the nine layer surfaces.

```
ShellRoot (layer-host: true)                  one logical-size canvas
        │  Slint software renderer, dirty-region aware
        ▼
LayerPainter canvas (premultiplied ARGB)  ──crop──►  per-surface Argb8888
                                                     wl_shm buffer
        │  damage_buffer + attach + wl_surface.frame + commit
        ▼
compositor (composites the surfaces, no client-side window)
```

- **One render, one crop per surface.** `shell/src/paint.rs` keeps one canvas;
  `ui/src/lib.rs::render::render_argb_into` paints into a caller-owned
  `&mut [PremultipliedRgbaColor]` and returns the painted `DirtyRect`s, or
  `None` when Slint has nothing to redraw. Each layer surface gets its rectangle
  cropped (and upscaled by `wl_output.scale`) into an `Argb8888` `wl_shm`
  buffer. Premultiplied ARGB is what carries the alpha of the gaps between
  panels, the rounded corners and the empty part of the notification column.
- **Change-driven.** A commit happens only for surfaces whose rectangle
  intersects a region Slint painted, at most once per surface per frame. The
  wallpaper is a `Background`-layer surface painted once (the `layer 0`
  short-circuit); an idle shell renders nothing.
- **Frame pacing.** `wl_surface.frame` is requested immediately before each
  commit, and `wl_callback.done` (matched by object id, so a stale callback
  cannot unlock a newer frame) is what allows the next paint of that surface.
  The loop polls every 2 ms while a callback is outstanding and every 16 ms
  (100 ms with reduce-motion) when idle. `FRAME_FALLBACK` (50 ms) paints anyway
  if no callback arrives, so a compositor that is not presenting frames cannot
  freeze the shell.
- **Two buffers per surface.** `wl_buffer.release` marks a buffer free and the
  next frame writes into it; if both are still held the frame is skipped and the
  work stays pending, so no commit is queued that the compositor would drop.

Measured on the headless compositor (2026-11-27/28):

```
idle, 400 ms:        KUTTU_SHELL_LAYER_RUN: paints=1 commits=3 … focus=none
                     KUTTU_COMPOSITOR_FRAME_STATS: frames=1 … buffers_released=0
one dock click:      paints=2 commits=5 pointers=3, buffers_released=2
three injected keys: paints=3 commits=10 keys=3, six releases
```

A steady frame costs about 0.32 ms of rendering at 1920×1080 (release build;
0.56 ms worst case) plus the per-surface crop, so the 16.7 ms budget is not the
constraint on this class of hardware — which is why the image ships release
binaries. Evidence: `docs/2026/11/27/results/shell-slint-layer-pixels.md` and
`docs/2026/11/27/results/shell-overlays-pacing.md`.

Hardware caveat: the headless compositor answers frame callbacks from its own
60 Hz scheduler, so the numbers above are not vsync latency. On the image the
DRM backend does answer them (`KUTTU_COMPOSITOR_FRAME` n=1, n=2 and
`KUTTU_COMPOSITOR_FRAME_CALLBACKS` n=3 in the 2026-11-28 boot log), but a
cadence measurement with two buffers on real page flips is still open (§18).

## 15. Keyboard, pointer and focus on the device (2026-11-29)

`wl_keyboard` and `wl_pointer` are bound per seat and both feed the same Slint
scene as the rendering path.

- **Keycodes are evdev.** `wl_keyboard.key.key` carries the evdev code; the
  shell used to subtract 8 and every key was wrong (Tab arrived as 7, Enter as
  20, Escape as 0). `XKB_KEYCODE_OFFSET = 8` now exists only as
  `xkb_keycode(evdev) = evdev + 8`, which is what a keymap is indexed with:
  `keysym = keymap(xkb_keycode(evdev))`. Unit tests pin
  `keysym(15) = 0xff09` (Tab), `keysym(28) = 0xff0d` (Enter),
  `keysym(1) = 0xff1b` (Escape) and `xkb_keycode(15) = 23`.
- **Keymap.** The table is the built-in `us` layout, so layout-independent keys
  (Tab, Enter, Escape, arrows, Space, Super) are correct everywhere; the letter
  shortcuts (Super+A/C/F/L/N) are not on a non-`us` layout.
- **Focus policy per surface.** Each surface requests its
  `keyboard_interactivity` (§9.1): `none` for the background, menu bar and dock;
  `exclusive` for the launcher and the three overlays (an explicit modal
  overlay); `on_demand` for the notification centre and the control centre,
  which are always mapped and must never take typing away from the focused
  window. The compositor grants focus on map; the shell tracks
  `wl_keyboard.enter`/`leave` per slot and reports which surface received the
  key, separately from its own focus ring:

  ```
  KUTTU_SHELL_KEY: evdev=15 keysym=0xff09 binding=tab handled=true \
    focus=kuttu-shell-launcher ring=control-center
  ```

  `focus=` is the layer surface holding keyboard focus (it matches the
  compositor's `KUTTU_COMPOSITOR_SEAT_FOCUS … layer=<namespace>`); `ring=` is
  `kbdnav::Surface` after the event.
- **Pointer into the scene.** `PointerRouter` (`shell/src/pointer.rs`) turns
  `enter`/`motion`/`button`/`leave` into Slint `PointerMoved` / `PointerPressed`
  / `PointerReleased` / `PointerExited` at `placement + surface-local`, maps
  `BTN_*` to Slint buttons, and logs
  `KUTTU_SHELL_POINTER: surface=… x=… y=… button=… state=…`, so a click runs the
  same handler as Enter (`KUTTU_SHELL_ACTIVATE: surface=… index=…`).
- **End to end.** `KUTTU_COMPOSITOR_INJECT_KEYS` and
  `KUTTU_COMPOSITOR_INJECT_POINTER` are the compositor's test hooks
  (`KUTTU_COMPOSITOR_KEY_INJECTED`, `…_POINTER_INJECTED`,
  `KUTTU_COMPOSITOR_SEAT_FOCUS`). Three injected keys reach the shell as
  evdev 15/15/28, move the ring launcher → control centre → notifications and
  activate the focused item; an injected click at `x=861,y=1048` (surface-local
  `261,32` on the dock) activates `kuttu-files`.

Still hardware-gated: the real libinput → xkbcommon path into `wl_keyboard`, the
cursor image and drag semantics, focus return after an overlay unmaps, and a
device check that opening an `on_demand` panel over a focused terminal does not
steal typing. Evidence: `docs/2026/11/27/results/shell-keyboard-pointer.md`.

## 16. App windows, launch and the launcher registry (2026-11-29)

A launched app can now create a Wayland window of its own.

- **Window backend per crate.** The eleven GUI app crates (`archive`, `browser`,
  `calculator`, `calendar`, `documents`, `files`, `images`, `player`,
  `taskmanager`, `terminal`, `text`) enable Slint's `backend-winit` +
  `backend-winit-wayland` in their own `Cargo.toml`. The app then renders with
  softbuffer into `wl_shm` — a real `wl_surface`, still no GPU. `--render` is
  unchanged: `kuttu_ui::render::init()` installs the headless
  `MinimalSoftwareWindow` platform before any component exists, so the winit
  backend is never selected on that path.
- **Launch contract.** `kuttu-launcher-registry` owns it: `launch_argv(id)` is
  `<exec> --launch <id>`, `handle_launch_arg` strips the flag and the app
  continues into its window, `--launch-check <id>` is the dry handshake (prints
  `KUTTU_LAUNCH <id>` and exits 0), and a wrong id or mismatched executable
  exits 2 naming `apps/launcher-registry`.
- **The shell uses it.** `shell/src/spawn.rs` spawns the registry argv and falls
  back to `sh -c "exec …"` only for installed `.desktop` entries the registry
  does not own; the launcher model is generated from the registry (eleven app
  entries plus the shell-owned Settings, which is handled without a process:
  `KUTTU_SHELL_LAUNCH: id=… handled=shell`).
- **Activity Manager.** `kuttu-taskmanager` has a window path too: a bare
  launch opens `ActivityManagerWindow` on the Processes tab with a one-second
  refresh (`KUTTU_TM_WINDOW: refresh=<n> rows=<n>`), while any flag
  (`--tab`, `--render`, `--pack-d-history`, `--service-action …`) keeps the CLI
  contract.
- **Scoping.** `cargo tree -p kuttu-shell -i winit` prints nothing: the shell
  and `ui` compile without a window backend. A `--workspace` build unifies
  `slint`'s features and links winit into the shell binary as well, so the image
  and the shell's tests build with `-p`.

Status: the Linux runtime proof is `apps/files/tests/window_wayland.rs` (boots
the headless compositor, launches `kuttu-files` with no arguments and waits for
`KUTTU_COMPOSITOR_XDG_TOPLEVEL`, `..._WM_WINDOW`, `..._CLIENT_MAPPED`); it
skips with a printed line on macOS and has not been executed on the Dell yet.
Evidence: `docs/2026/11/28/results/app-window-backend.md` and
`docs/2026/11/27/results/apps-launcher-and-gaps.md`.

## 17. Boot, failsafe and recovery on the image (2026-11-29)

The image is a USB-bootable squashfs system that must never leave the machine
unbootable.

- **One-shot boot switching.** `kuttu-boot-switch kuttu` (run on Ubuntu)
  writes the UEFI `BootNext` variable only, and the firmware consumes and
  deletes it, so the worst case is one unexpected boot. `kuttu-boot-return.service`
  runs on Kuttu-OS after `local-fs.target` and sets `BootNext` to Ubuntu, so the
  loop is: Ubuntu → `kuttu-boot-switch kuttu` → reboot → Kuttu-OS → reboot →
  Ubuntu, with nothing to run after the first command. `BootOrder` is never
  rewritten; the Kuttu-OS entry is registered once with `efibootmgr -c`, which
  prepends, so creation appends it back to the end (2026-11-28: the first
  hardware boot made Kuttu-OS permanent because of exactly that). An entry whose
  ESP PARTUUID no longer matches is recreated, because re-flashing rotates the
  partition GUID.
- **`kuttu.boot=stay`.** `kuttu.boot=stay` on the kernel command line,
  `/run/kuttu-boot-stay` (one boot, `kuttu-boot-switch stay`) or
  `/etc/kuttu/no-auto-reboot` (persistent) stop both the automatic return and
  the failsafe reboot, which is how a session is debugged on the box.
- **Hardware watchdog.** `/etc/systemd/system.conf.d/kuttu-watchdog.conf` sets
  `RuntimeWatchdogSec=45s`, `RebootWatchdogSec=15s`, `ShutdownWatchdogSec=15s`
  and the kernel is built with the watchdog options; a hard hang (kernel or
  compositor) resets the machine and the firmware falls through `BootOrder` to
  Ubuntu. A machine without a watchdog device logs and ignores these.
- **Session failsafe.** `kuttu-session.service` owns tty1
  (`Conflicts=getty@tty1.service`, `ConditionPathExists=/dev/dri`,
  `StartLimitBurst=3` in 120 s, so a broken session cannot restart-loop). Its
  `OnFailure=` starts two units: `kuttu-session-rescue.service` prints the
  reason and the log commands on the console and starts a login prompt on tty1
  (a failed session used to be a black screen with the getty masked), and
  `kuttu-session-failsafe.service` writes `<esp>/kuttu-fallback.txt` (reason,
  UTC stamp, kernel, manifest, unit status, journal tail) plus an
  `kuttu-support --usb` bundle, sets `BootNext` to Ubuntu, waits five seconds
  and reboots.
- **Console path.** The console login lives on **tty2** (Ctrl+Alt+F2) and SSH
  answers on the DHCP address; neither depends on the graphical session. This
  is the recovery path the runbook uses and the one the 2026-11-28 first boot
  proved: the panel was blank and both consoles worked.
- **The build refuses to ship a headless compositor.** The DRM build is
  mandatory (the image fails instead of silently retrying without the feature),
  the produced binary is checked rather than the pipeline's exit status, and
  `/var/log/kuttu` is created by tmpfiles because systemd opens
  `StandardOutput=` before any `ExecStartPre`.

Evidence: the 2026-11-28 first boot found the touchpad root cause and two
session-start defects, all fixed
(`docs/2026/11/28/results/first-ui-boot.md`); the same day's deployment round
recorded the compositor on DRM with `eDP-1 1920×1080`, the six eager layer
surfaces configured and the shell mapped
(`docs/2026/11/28/results/deploy-20261128T172608Z/compositor-live.log`); the
boot switch was exercised on real firmware on 2026-11-29. The hardware watchdog
and the ESP evidence file have been verified in the scripts and the systemd
units, not yet by deliberately failing a session on the Dell.

## 18. Known limits of the current image (2026-11-29)

Everything below is a limit of the image as built, not a design change:

1. **No hardware GPU acceleration.** The image ships Buildroot's Mesa with
   `softpipe`/`kms_swrast` only. `iris`, `radeonsi`, the Intel/AMD Vulkan
   drivers all need `BR2_PACKAGE_MESA3D_LLVM`, which is off (size decision), so
   the device log says `iris: driver missing` and the renderer is `gles` on the
   software path. There is no Vulkan driver and no XWayland in the image.
2. **Glass does not compile on softpipe.** The 2026-11-28 boot logged
   `kuttu-compositor: glass shaders unavailable: ShaderCompileError` and every
   frame reported `frost_px=0`, so panels are drawn without the blurred
   backdrop. The tier still resolves (Full/Reduced/Minimal, §10) and
   `reduce-transparency` still forces Minimal; the material is what is missing.
   A 2026-11-29 change degrades this per program (composite-only "tint-only"
   instead of no glass at all); until it ships, expect no glass on the panel.
3. **HiDPI is upscaled.** Layout, damage and buffer scale are correct, but the
   scene is laid out at logical size and upscaled with nearest-neighbour
   sampling, because `MinimalSoftwareWindow` cannot be told a scale factor. Text
   is soft at 2×; a real fix needs a renderer that lays out at the device scale.
   The `scale=2` path is unit-tested, not exercised on a 2× display.
4. **Settings do not survive a reboot.** `/` is a read-only squashfs image and
   `/var` and `/home` are tmpfs, so every write the shell makes through
   kuttu-config — theme, effects tier, reduce-motion, text scale, notification
   schedule — is gone after a restart. Persistence is a D4 design item.
5. **The keymap is the built-in `us` table.** Layout-independent keys work;
   letter shortcuts do not on other layouts (§15).
6. **The three overlays stay allocated after their first use.** They are
   created lazily and then kept (unmapped) rather than destroyed, which holds
   three full-output buffer pairs (about 8 MB each) for the rest of the session.
7. **An idle shell looks like a stalled shell to the compositor.** The
   compositor's shell watchdog counts five seconds without a commit as a stall;
   the 2026-11-28 boot log recorded
   `KUTTU_COMPOSITOR_SHELL_WATCHDOG: state=timeout idle_ms=5001 timeouts=1` on a
   shell that was correctly idle after painting. Three consecutive stalls arm
   the shell's safe mode (§11), so the watchdog needs to tell idle from a stall.
8. **In-session lock authentication is the prototype.** The image builds
   `kuttu-shell` without `--features pam` (the feature is opt-in for Linux
   builds), so the lock screen uses the salted-digest development account, not
   PAM. SHL-AC-08's on-device step is therefore still open (§8).
9. **Not yet exercised on the device:** app window creation (§16), real page
   flips and pacing with two buffers (§14), pointer cursor/drag and the real
   libinput path, focus return after an overlay unmaps, and a second display at
   a different scale.
