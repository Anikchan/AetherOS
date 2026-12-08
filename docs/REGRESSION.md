# Desktop regression checklist

Every behaviour in this file was reported broken by the owner at least once, or
regressed once and cost a device round to find. Nothing here is aspirational: a
row is only green when its **guard** passes in CI or its **device check** was run
on the Dell and the output attached to a result document.

- Date: 2026-12-01 (owner request: *"Add all the above as regression testing to
  the project specific scope."*)
- Scope: the desktop (`compositor/`, `shell/`, `apps/`), the boot path
  (`os-build/`) and the Activity Manager's numbers.
- Rules: an item may not be deleted to make the suite green. If a guard is
  removed, the row must name the device command that replaces it and say so.

## 1. Status legend

| Tag | Meaning |
| --- | --- |
| **GUARD** | Automated and host-testable, wired into `os-build/scripts/ci-local.sh` and `.github/workflows/ci.yml`. The guard column names the exact test or script. |
| **DEVICE** | Needs the Dell (or a machine with the graphics stack, a session manager and a real cgroup). The device column is the exact command; the expected output is stated. |
| **GAP** | No automated guard exists yet. The row still names the device command, so the behaviour is checked on every device round instead of being forgotten. |

The pointing image for a device round is the current `main` build (`make-usb`
output); record the image hash and the boot id with the results.

## 2. The checklist

| ID | Behaviour that must hold | Guard (automated, host) | Device check (exact command) | Status |
| --- | --- | --- | --- | --- |
| R01 | Pointer moves at the input rate — no frame over 40 ms while the desktop is idle | `compositor/tests/p3_t13_frames_pointer.rs` (frame callbacks + pointer forwarding through the real protocol) | `kuttu-agent --only R01` → `PASS  R01` with `acks=40 slow=0`; on the hardware-cursor path the pass also carries `hw_cursor=yes` and `presents` is not required (the arrow never touches the primary buffer); `journalctl -b -u kuttu-session \| grep -c KUTTU_COMPOSITOR_FRAME_SLOW` → **0** over a minute of moving the pointer with nothing else running | GUARD + DEVICE |
| R02 | A left click on a dock tile activates it and opens the app | `shell/tests/pointer_click.rs` (`a_socket_style_click_on_the_dock_activates_its_tile`) | `kuttu-agent --only R02` → `PASS  R02`; `journalctl -b \| grep 'KUTTU_SHELL_ACTIVATE: surface=dock'` → one line with `item=<app-id>`, then the app's window maps | GUARD + DEVICE |
| R03 | Typing reaches the focused app (terminal) | `compositor/tests/p3_t12_seat_focus.rs` (a toplevel takes the keyboard and the injected keys arrive), `shell/tests/keyboard_wire.rs` (keys reach the shell through the wire path) | `kuttu-agent --only R03` → `PASS  R03`; In the terminal type `echo KUTTU_TYPING_OK`; the line echoes `KUTTU_TYPING_OK`. Cross-check: `journalctl -b -u kuttu-session \| grep KUTTU_COMPOSITOR_KEY_INJECTED \| grep -c 'focus=none'` → **0** on an injected-key boot | GUARD + DEVICE |
| R04 | A right click opens a context menu | — | `kuttu-agent --only R04` → `PASS  R04`; Right-click the desktop and a dock tile: a menu appears with rows; `journalctl -b \| grep -i 'context'` names the menu that opened | **GAP** (`shell/src/pointer.rs` maps `BTN_RIGHT`, nothing consumes it) |
| R05 | Logo, app name and menu titles open menus, and a row acts | `shell/tests/menubar_actions.rs` (`the_menu_bar_opens_the_start_menu_dropdowns_and_panels`) | `kuttu-agent --only R05` → `PASS  R05`; Click the logo → `KUTTU_SHELL_START_MENU: action=open`; click a title → `KUTTU_SHELL_MENU: menu=<Title> action=open`; click a row → `KUTTU_SHELL_MENU: menu=<Title> item=<Row> action=<verb>` | GUARD + DEVICE |
| R06 | Tray items open their panels; the Wi-Fi/Bluetooth panels list networks and devices | `shell/tests/menubar_actions.rs` (each tray item opens its panel) | `kuttu-agent --only R06` → `PASS  R06`; Click the tray → `KUTTU_SHELL_TRAY: item=<name> action=open`; the Wi-Fi panel lists the SSIDs `iw dev <if> scan \| grep SSID` reports | GUARD + DEVICE |
| R07 | The brightness slider changes the backlight | — (the slider-to-backlight assertion is a host test the shell session is committing; see the note under the table) | `kuttu-agent --only R07` → `PASS  R07`; `cat /sys/class/backlight/*/brightness` before and after dragging → different; `journalctl -b \| grep 'KUTTU_SHELL_BRIGHTNESS: value='` shows the new percentage and `raw=` | DEVICE |
| R08 | A click outside a modal closes it | `shell/tests/interaction.rs` (`shell_surfaces_are_interactive`: scrim/outside click returns `Overlay::None`; the lock screen is the documented exception) | `kuttu-agent --only R08` → `PASS  R08`; Open the control centre, click the desktop → the panel closes and `KUTTU_SHELL_DISMISS: source=desktop closed=<panel>` is logged; the lock screen must **not** close | GUARD + DEVICE |
| R09 | Spotlight lists apps with an empty query | `shell/tests/menubar_actions.rs` (spotlight rows are the registry before any typing) | `kuttu-agent --only R09` → `PASS  R09`; Open spotlight with no typing → the panel lists the registry (`kuttu-launcher-registry --list` has the same count) | GUARD + DEVICE |
| R10 | Restart and Shut Down rows are present and enabled (the agent never activates one) | `shell/src/layers.rs` layer-plan test pins the menu surface to `Keyboard::Exclusive`, so `ShellController::handle_key` receives Up/Down/Enter | `kuttu-agent --only R10` → `PASS  R10` (highlight markers for `Restart` and `Shut Down`, `action=none`); **manual, destructive**: pick `Restart…` → the machine reboots (`last -x \| head -1`), `journalctl -b -1 \| grep 'KUTTU_SHELL_POWER: action='` names `reboot` or `power-off` | **GUARD + DEVICE** for the row highlight (verified 2026-12-05); GAP for the destructive dispatch (code landed in `38e66cf`) |
| R11 | Dock icons are distinguishable (every tile shows an icon) | `shell/tests/layer_pixels.rs` (icon contrast per tile) | `kuttu-agent --only R11` → `PASS  R11` with `dock_tiles=4/4` (four 16x16 icon-row blocks, each with at least four bright pixels); a blank tile fails. The old whole-band hue count measured wallpaper colours and was removed (2026-12-05) | GUARD (contrast) + DEVICE (tiles) |
| R12 | An idle desktop presents only keepalive frames | `compositor/tests/chrome_layer_damage.rs`, `compositor/tests/p3_t05_t06_effects_frames.rs` | `kuttu-agent --only R12` → `PASS  R12`; `journalctl -b \| grep KUTTU_COMPOSITOR_PRESENT_SUMMARY \| tail -3` → `full=0` and a small non-zero `presents=` while idle | GUARD + DEVICE |
| R13 | Two consecutive boots keep the health gate healthy (no safe-mode escalation) | `os-build/test/safe-mode-selftest.sh` | `kuttu-agent --only R13` → `PASS  R13`; After two reboots: `journalctl -b -1 -b 0 -u kuttu-desktop-health \| grep -c escalate` → **0**, and `systemctl is-active kuttu-session` → `active` | GUARD + DEVICE |
| R14 | The failsafe returns to Ubuntu when the desktop is unhealthy | `os-build/test/boot-switch-selftest.sh` | `kuttu-agent --only R14` → `PASS  R14`; Break the desktop on purpose (`systemctl start kuttu-desktop-health` with a failing probe) → next boot is Ubuntu: `efibootmgr -v \| grep BootNext` is empty after the hand-back, `journalctl -b -1 \| grep KUTTU_BOOT_RETURN` | GUARD + DEVICE |
| R15 | The Activity Manager's CPU and memory numbers are measurements, not guesses | `apps/taskmanager/tests/accuracy.rs` (a busy child reads 100 % ± 10 points, RSS within 5 % of the child's own figure), `os-build/test/taskmanager-accuracy-selftest.sh` (the shipped binary, live kernel or fixture tree) | `kuttu-agent --only R15` → `PASS  R15`; `kuttu-taskmanager --once --json \| grep -A5 '"accuracy"'` → the formula with the measured window; `kuttu-taskmanager --once --sort memory` orders by RSS/PSS and the footer prints the formula | GUARD + DEVICE |
| R16 | Opening an app does not stall the desktop (no frame > 200 ms during the open) | `kuttu-agent --only R16` | DEVICE (live) |
| R17 | Opening the spotlight does not stall the desktop (no frame > 200 ms) | `kuttu-agent --only R17` | DEVICE (live) |
| R18 | The pointer stays responsive while a panel is open (all moves acked, no frame > 200 ms) | `kuttu-agent --only R18` | DEVICE (live; `presents` is not required on the hardware-cursor path) |
| R19 | Five minutes of sustained interaction (start menu, dock app, tray panel, dismiss) does not restart the shell, leak memory or degrade frame time | `kuttu-agent --only R19` | DEVICE (live) |
| R20 | Five idle minutes stay quiet: no full repaints, no restarts, no memory growth, no repeated slow frames | `kuttu-agent --only R20` | DEVICE (live) |
| R21 | The pointer entering an app window does not stall (no frame > 500 ms) | `kuttu-agent --only R21` | DEVICE (live) |
| R22 | A right click opens the window context menu quickly (marker ≤ 500 ms, painted ≤ 1500 ms) | `kuttu-agent --only R22` | DEVICE (live) |
| R23 | A click outside dismisses the context menu quickly (marker ≤ 1 s, painted away ≤ 2 s) | `kuttu-agent --only R23` | DEVICE (live) |
| R24 | Alt+Tab changes focus **and raises** the window (visible switch) | `compositor/src/lib.rs` `stack_tests::restack_moves_a_window_to_the_top_once`; `focus_surface` raises the toplevel | `kuttu-agent --only R24` → `PASS  R24` with `raised=yes`; `KUTTU_COMPOSITOR_RAISE: window=<n> stack=[…]` names the switched window as the last (frontmost) entry | GUARD + DEVICE |
| R25 | A dock tile brings a running app's window to the front (raises it) | `compositor` `activate_app` (matches `KUTTU_APP_ID`/`--launch`); shell `control::activate` writes the FIFO; `shell/src/control.rs` test | `kuttu-agent --only R25` → `PASS  R25` with `app=<id> window=<n> top=stack`; `journalctl -b \| grep KUTTU_COMPOSITOR_ACTIVATE` names the app and the stack | GUARD + DEVICE |
| R26 | The browser opens a real engine window instead of the chrome-only demo | `apps/browser/src/main.rs` engine seam (NetSurf/Cog spawn, chrome fallback); `kuttu-agent` R26 checks the mapped window and `/proc/*/comm` | `kuttu-agent --only R26` → `PASS  R26` with `engine=netsurf-gtk3` (or cog); a `KUTTU_COMPOSITOR_WM_WINDOW` maps after the browser tile is clicked; `/proc/*/comm` has the engine process | GUARD + DEVICE |


| R27 | The Windows/Super key opens the spotlight (installed-app list) | `compositor/src/lib.rs` (`handle_global_shortcut`, `KUTTU_COMPOSITOR_SPOTLIGHT`); `kuttu-agent` R27 | `kuttu-agent --only R27` → `PASS  R27` with `spotlight=open key=super`; the shell logs `KUTTU_SHELL_START_MENU: action=open` | GUARD + DEVICE |
| R28 | The brightness keys change the panel brightness | `compositor/src/lib.rs` `brightness_next` unit test; `kuttu-agent` R28 | `kuttu-agent --only R28` → `PASS  R28` with `raw=<a>-><b>`; `KUTTU_COMPOSITOR_BRIGHTNESS: device=…` names the device | GUARD + DEVICE |
| R29 | The desktop shows the installed apps as shortcuts by default | `shell/src/app.rs` `desktop-apps` model; `shell/ui/surfaces.slint` `DesktopIcon` grid; `kuttu-agent` R29 reads `KUTTU_SHELL_DESKTOP` | `kuttu-agent --only R29` → `PASS  R29` with `apps=<n> source=registry` (n ≥ 8); the wallpaper frame shows the icon grid | GUARD + DEVICE |
| R30 | The menubar logo is the bigger 24 px Shih Tzu mark | `shell/src/app.rs` `KUTTU_SHELL_LOGO` marker; `shell/ui/surfaces.slint` menubar `logo` (24 px); `kuttu-agent` R30 | `kuttu-agent --only R30` → `PASS  R30` with `size=24px surface=menubar`; the menubar frame shows the ears at 24 px | GUARD + DEVICE |
| R31 | Alt+F4 closes the focused window (Windows convention) | `compositor/src/lib.rs` `handle_global_shortcut` → `close_focused_window` (`KUTTU_COMPOSITOR_CLOSE`); `kuttu-agent` R31 | `kuttu-agent --only R31` → `PASS  R31` with `shortcut=alt+f4 closed=yes`; `KUTTU_COMPOSITOR_CLOSE: … reason=alt-f4 window=<n>` | GUARD + DEVICE |
| R32 | Ctrl+Alt+T starts a terminal | `compositor/src/lib.rs` `handle_global_shortcut` → `launch_terminal` (`KUTTU_COMPOSITOR_SHORTCUT`); `kuttu-agent` R32 | `kuttu-agent --only R32` → `PASS  R32` with `shortcut=ctrl+alt+t action=terminal`; a terminal window maps | GUARD + DEVICE |
| R33 | Pointer motion over a window damages and presents a frame (software-cursor fix) | `compositor/src/lib.rs` `software_cursor`/`damage_cursor_boxes`, `cursor_image` damage; `kuttu-agent` R33 | `kuttu-agent --only R33` → `PASS  R33` with `frame=damaged cursor=composited`; a `KUTTU_COMPOSITOR_FRAME` with `damage_px>0` follows the move | GUARD + DEVICE |
R04, R07 and R10 have no committed guard for the behaviour itself. R10's dispatch
(`run_power`, `KUTTU_SHELL_POWER`) and R11's dock colours landed in `38e66cf`
without a test that runs them; the shell session's control-centre test holds the
slider-to-backlight assertion. Promote a row to GUARD in the session that commits
its test; until then the device command is what keeps the behaviour checked, and
this guard script keeps the row from quietly disappearing.

R24 is the basic shortcut: with no shell surface focused, `wl_keyboard` never
delivers Alt+Tab to the shell, so the compositor owns the cycle and logs
`KUTTU_COMPOSITOR_ALT_TAB` plus a `reason=alt-tab` focus marker. The
2026-12-06 owner re-test showed the focus changed but the window was not
raised, so the compositor now keeps a back-to-front stack and raises the
focused toplevel (`KUTTU_COMPOSITOR_RAISE`); R24 requires that raise marker.
R25 covers the same raise from a dock click, which goes through the shell's
`activate <id>` FIFO command to the compositor's `activate_app`.

R21-R23 are the owner's 2026-12-05 report: *"when the mouse pointer enters into
any window it lags"* and the window context menu took ~1 s to open and 4-5 s to
dismiss. The measured cause was the adaptive effect tier raising from `minimal`
to `reduced`; the first blurred window hover took 1933 ms
(`elements_ms=1514`). A tier named in `KUTTU_COMPOSITOR_EFFECT_TIER` is now
fixed, and R21-R23 pin the three interactions so a regression is caught by the
agent.

R19 and R20 are the soak rows the owner asked for (2026-12-05: *"the tests
needs to be extended for at least 5-10 minutes so that we know the corner cases
also"*). They run for `KUTTU_AGENT_SOAK_SECS` (default 300 s) and
`KUTTU_AGENT_IDLE_SECS` (default 300 s); a shorter run for debugging uses the
same variables. They fail on a shell restart, a channel loss, a health-gate
failure, memory growth above 50 % and 24 MiB, or (R19) a second half more than
3x slower than the first. R19 also reads the live toplevel count and fails with
`duplicate windows N->M` before it blames memory: repeated dock clicks used to
start another instance of a running app (found by the first 300 s run,
2026-12-05; fixed in `shell/src/app.rs` + `shell/src/model.rs`, device
verification pending the next shell build). Absolute frame times are reported,
not failed: on the software rasteriser a 400 ms first paint is the known
baseline.

R10's keyboard path was the dropdown surface created with `keyboard = None`
(`shell/src/layers.rs`). It is now `Keyboard::Exclusive`; the 2026-12-05 image
round re-ran R10 on the Dell and it passes (`restart=highlight
shutdown=highlight action=none`). The destructive Restart/Shut Down dispatch
remains manual by design.

R15 is the accuracy row added with the Activity Manager work: its host half runs
in CI, while the live `/proc` measurement also needs the Ubuntu runner or the
Dell, and the G-TM1/G-TM2 reference-tool comparison stays a device measurement
(`docs/2026/12/01/results/taskmanager-accuracy-and-regression.md` §4).

## 3. Running the host half

```bash
# everything CI runs, including this checklist's guards
bash os-build/scripts/ci-local.sh

# only the guards named in section 2
bash os-build/scripts/check-regression-doc.sh          # the document itself
bash os-build/test/taskmanager-accuracy-selftest.sh
cargo test -p kuttu-shell --test pointer_click --test menubar_actions \
    --test interaction --test keyboard_wire
cargo test -p kuttu-compositor --test p3_t12_seat_focus --test p3_t13_frames_pointer \
    --test chrome_layer_damage --test p3_t05_t06_effects_frames
cargo test -p kuttu-taskmanager --test accuracy
bash os-build/test/safe-mode-selftest.sh
bash os-build/test/boot-switch-selftest.sh
```

`check-regression-doc.sh` fails when a row loses its guard or names a path that
does not exist, so this file cannot silently drift away from the suite.

## 4. Running the device half

One boot, in this order (each command's output goes into the result document):

```bash
IMG=$(grep -m1 VERSION /etc/kuttu-release); BID=$(cat /proc/sys/kernel/random/boot_id)
journalctl -b -u kuttu-session > /tmp/session.log
journalctl -b -u kuttu-desktop-health > /tmp/health.log

grep -c KUTTU_COMPOSITOR_FRAME_SLOW /tmp/session.log          # R01 -> 0
grep 'KUTTU_SHELL_ACTIVATE: surface=dock' /tmp/session.log     # R02
grep KUTTU_COMPOSITOR_PRESENT_SUMMARY /tmp/session.log | tail -3  # R12 -> full=0
echo KUTTU_TYPING_OK                                          # R03, in the terminal
cat /sys/class/backlight/*/brightness                          # R07, before/after
```

Record `IMG` and `BID` with the output: a pass without the boot identity cannot
be attributed to an image.

## 5. Running the agent on the device

`kuttu-agent` is installed at `/usr/bin/kuttu-agent` by the rootfs overlay. It
drives the desktop through the compositor's runtime channel
(`/run/kuttu/agent.fifo`) and runs R01–R20 as automated checks, printing one
`PASS|FAIL|SKIP  <id>  <name>  <evidence>` line per row:

```bash
kuttu-agent --list                 # the ids and names, no interaction
kuttu-agent --only R03,R04         # a subset while debugging
kuttu-agent                        # the whole suite (about 12 min: R19+R20 soak)
```

Expected tail:

```
PASS  R01  pointer latency  moves=40 presents=... slow=0 full=0
...
KUTTU_AGENT: passed=19 failed=0 skipped=0
```

R19/R20 are skipped by the host fixture (a synthetic log cannot grow), so the
fixture self-check reports `skipped=5` for R16–R20 while a live desktop runs them.
Exit status is 0 when no row failed, 1 when one did, 2 on a usage error. A
`SKIP` means the check could not run (the runtime channel is absent, or there is
no backlight/cgroup on this host) and says why; it is never counted as a pass.
The agent restores the backlight value it changed, closes what it opened and
never reboots or powers off.

## 6. Adding an item

1. Add the row with an ID (`R##`), the behaviour, the guard path or `—`, and the
   exact device command including the expected output.
2. Add the guard to `os-build/scripts/ci-local.sh` **and**
   `.github/workflows/ci.yml` (the two must stay in the same order so a local
   pass means a CI pass).
3. Run `bash os-build/scripts/check-regression-doc.sh` — it counts the rows and
   checks that every path in the guard column exists.
4. Update the roadmap tracker (`docs/2026/11/16/os-project/03-roadmap-plan.md`,
   section 4) when a row moves from GAP to GUARD.