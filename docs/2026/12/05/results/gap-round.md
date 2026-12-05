# Gap round: dock duplicates, dump regression, and the menu keyboard

- Date: 2026-12-05/06
- Final software image: `47555693993` (sha256 `639e3037…`), deployed
  2026-12-05T20:40:40Z, 18/18 acceptance checks (the earlier
  `47544130602`/`8d838c59…` was the first full-suite image).
- First image in the round: `47534271203` (sha256 `80d2f5d4…`), software compositor,
  hardware cursor bind-mounted from `47537029575`.
- Context: after the mouse fix, the full R01–R20 suite ran on the device:
  **15 passed, 5 failed** (R09, R11, R16, R17, R19).

## R19: the dock-spawn fix did not take effect (3 → 144 windows)

The first fix (`activate_from_dock` returns whether it focused a window) was
not enough:

```
FAIL  R19  duplicate windows 3->144 in 176 cycles (dock click spawned a new instance)
```

`ShellState::windows` is only ever filled by unit tests; the live shell never
populates it (the compositor owns the toplevel list). So `activate_from_dock`
always took the "no window" branch and `dock_chosen` spawned again.

The first fix trusted `App::running`; that is also wrong. `desktop.rs` seeds
`RUNNING_IDS = ["aether-files", "aether-terminal", "aether-browser"]` so the
dock shows a "running" indicator on a fresh session, and the fix then refused
to launch those three apps at all (a 36-cycle soak left `windows=0`).

Fix: `ShellState` now carries a `launched: Vec<String>` set. `launch` inserts,
`close_app` removes, and `activate_from_dock` focuses only an app in that set;
the launcher path skips the spawn for an already-launched app too. Tests:
`dock_activation_does_not_relaunch_a_started_app`,
`a_demo_running_app_still_launches_from_the_dock`, and the pointer test now
expects one spawn across two taps on the same tile.

Verified on the device with the rebuilt shell (bind-mounted):

```
PASS  R19  sustained interaction stays responsive  cycles=36 windows=0->1 ...
journalctl -b -u aether-shell --since "-4 min" | grep -c AETHER_SHELL_SPAWN  ->  1
```

The dock handler ran on every click (`ACTIVATE: surface=dock`), but only the
first click started a process; the rest focused the running window.

The full 300 s soak on the same binaries:

```
PASS  R19  cycles=176 windows=1->1 slow=528 worst=430.5/438.9ms rss=41896->41896K gate=22
PASS  R20  idle=300s presents=3 full=0 windows=1 slow=0 rss=41896->41896K gate=25
```

Windows stay at one for 176 cycles, RSS is flat, and the second half is no
slower than the first (438.9 vs 430.5 ms worst). The absolute ~430 ms frames
are still the software rasteriser's large-element cost; R16/R17 are the same
cost on app/launcher open.

## R09: the hardware cursor broke the frame dump

```
FAIL  R09  spotlight lists rows with an empty query  dump failed path=/tmp/aether-agent-2217.ppm
```

The dump is served on the next presented frame. `dump_frame` nudged the
pointer to force a frame; with the hardware cursor, `damage_pointer` is a no-op
and an idle launcher presents nothing, so the file was never written.

Fix: the agent's `dump` command now damages the whole output for its readback
frame (`compositor/src/agent.rs`). The dump is rare, so the full frame is
acceptable and makes the PPM complete rather than a 1-px patch.

## R11: the hue proxy measured wallpaper, not tiles

`dock_hues=3 (<4)` on the full run, while the same frame could show 13 hues to
a manual reader. The whole 720x64 band includes the wallpaper, so the count
followed the wallpaper gradient, not the four tiles.

Fix: R11 now reads four 16x16 blocks at the dock's icon row (pitch 66) and
passes when every block has at least four bright pixels — "each tile shows an
icon" instead of "the band is colourful". Device evidence:
`PASS  R11  dock_tiles=4/4 (each tile shows an icon)`; the saved probe frame
scores 4/4, and the host `layer_pixels.rs` contrast guard still runs in CI.

## R10 and R18: verified on the device

| Row | Evidence |
| --- | --- |
| R10 | `restart=highlight shutdown=highlight action=none` — the `Keyboard::Exclusive` menu surface receives Up/Down/Enter |
| R18 | `acks=20 presents=6 worst_frame_ms=<40 hw_cursor=yes` — the pointer is smooth while the launcher is up |
| R01 | `moves=40 acks=40 presents=3 slow=0 hw_cursor=yes` |

## R16/R17: still the software rasteriser

`worst_frame_ms=381.4` (app) and `384.5` (spotlight). These are real 746k/268k
pixel scene changes; the cursor fix does not change them. The hardware-GL
image is the fix, and the CI ubuntu-22.04 build removes the old glibc blocker.

## Round 3: window entry and the context menu (owner 2026-12-05)

The owner then reported two more basics: the pointer lagged when it entered a
window, and the desktop context menu (Terminal/Settings) took ~1 s to open and
4-5 s to dismiss.

**Cause:** the session unit sets `AETHER_COMPOSITOR_EFFECT_TIER=minimal`, but
the adaptive policy raised it on a good frame budget:

```
AETHER_COMPOSITOR_EFFECT_TIER_SWITCH: from=minimal to=reduced reason=frame-budget
FRAME_SLOW: n=1517 elements_ms=1514.6 total_ms=1933.0 damage_px=616 tier=reduced
```

The first blurred window hover cost 1.9 s in the element/backdrop phase. A
named tier is now **fixed** (`tier_fixed`), so the image stays at minimal.

**Dismiss:** the shell's dismiss marker was prompt (220 ms), but the context
layer stayed in the compositor's element set for 6 s. The commit handler only
damaged an *attached* buffer; the context menu's `attach(None); commit` added
no damage, so no frame repainted the menu's old pixels. A detached commit now
damages the surface's placed rect.

**New agent rows (R21-R23):**

| Row | What it measures | Device result |
| --- | --- | --- |
| R21 | pointer from desktop into a mapped window: no frame > 500 ms | **PASS** `worst_frame_ms=413.7` (the ~400 ms softpipe window replay; was 1933 ms with the blur path) |
| R22 | right-click the desktop menu: shell marker and painted element set | **PASS** `marker=240ms painted=320ms` (was ~1 s) |
| R23 | click outside: dismiss marker and `aether-shell-context` leaves the element set | **PASS** `marker=220ms painted-away=300ms` (was 4-5 s) |

R23's 6 s was the detached-surface bug fixed above: the marker fired in
220 ms, but no frame repainted the old pixels. With the fix the menu is gone
from the element set in 300 ms.

The desktop menu is the owner's "options of terminal and settings"; R22/R23
use the desktop target, and R21 only accepts a window the element set currently
draws (a stale `WM_WINDOW` rect made the first version right-click empty
desktop).

## Deployed-image suite (R01-R23): 18 pass, 5 fail

The first full run on the deployed image (`47544130602`) caught four issues in
the new code:

| Row | Symptom | Root cause | Fix |
| --- | --- | --- | --- |
| R03 | `keys sent but focus=none` | the dock focuses the shell model, not the compositor keyboard; the check no longer opens a second window, so no fresh focus marker | R03 clicks the app window before typing (the user's focus path) |
| R12 | `full=2 empty=1` | R11's dump/full frame landed in R12's idle window | settle 2 s before measuring |
| R16 | `no window in 4s` | the first dock app is already running, so its tile only focuses | `dock_activate_fresh` tries each tile until a new `WM_WINDOW` maps |
| R20 | `idle full repaints=3` | the new detach damage treated every bufferless commit as visible; the shell's keepalive commits damaged the full-screen wallpaper every ~2 s (the tracker then skipped the render: `empty=3 full=3`) | `visible_surfaces` records which surfaces had a buffer; only a previously visible detach damages |
| R17 | `worst_frame_ms=390.8` | the software rasteriser's launcher paint/replay | hardware-GL image |

The fixes are in `1941fa7`; the fast compositor/shell build verifies R03/R12/R16
and R20 before the final image is rebuilt.

The dock-focus gap itself (clicking the tile of a running app does not move the
compositor's keyboard focus) is real but needs an activation channel from the
shell to the compositor; the agent now tests the typing path through the window
and the gap is recorded as the next shell feature.

## Fast-build verification (1941fa7)

| Row | Result |
| --- | --- |
| R03 typing | **PASS** `focus=window-0` (the check clicks the app window) |
| R12 idle keepalive | **PASS** `full=0 empty=1 presents=6` |
| R20 idle 300 s | **PASS** `present=3 full=0 windows=2 slow=0 rss=30816->30816K` |
| R23 context dismiss | **PASS** `marker=170ms painted-away=190ms` |
| R16 app open | 397.6 ms (the fresh terminal maps; the softpipe paint is still over 200 ms) |

## Hardware GL branch

`hwgl2` enables `BR2_PACKAGE_MESA3D_LLVM=y` and
`BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_IRIS=y` from the proven `hwgl` work. The CI
runs on ubuntu-22.04, which removes the `GLIBC_2.43` blocker that stopped the
first GL image's Rust binaries. Build `47556709623` is the attempt; R16/R17/R21
are expected to drop from ~400 ms to the 0.6 ms/frame the GL compositor
measured on the Dell.

## Deployed suite, second run (image 47555693993)

**20 passed, 3 failed** (R03, R16, R17).

| Row | Result |
| --- | --- |
| R01 | PASS `acks=40 presents=3 slow=0 hw_cursor=yes` |
| R02-R15 | PASS (including R12 `full=0 empty=3`, R10 power rows) |
| R03 | FAIL `focus=none` — false negative: the window was already focused, so the click emitted no new FOCUS line. Fixed in the agent (`7fa6d75`): reset the UI, click the window, read the **current** focus marker; verified `focus=window-1` |
| R16 | 401.2 ms — software rasteriser app paint (GL) |
| R17 | 397.7 ms — software rasteriser spotlight paint (GL) |
| R18 | PASS `acks=20 presents=3 worst<40 hw_cursor=yes` |
| R19 | PASS `cycles=176 windows=2->2 rss=37856->38072K` |
| R20 | PASS `idle=300s presents=3 full=0 slow=0` |
| R21 | PASS `worst_frame_ms=369.1` |
| R22 | PASS `marker=180ms painted=190ms` |
| R23 | PASS `marker=180ms painted-away=200ms` |

With the R03 agent fix the software image is **21/23**; only R16 and R17
remain, and both are the ~400 ms large-surface paint that the hardware-GL image
removes.

## Hardware-GL build result

Build `47556709623` (`hwgl2`, Mesa LLVM + iris) **built the image**:

```
rootfs.squashfs  211M   (base_image_compressed_mb = 210)
aetheros-efi.img 275M
```

The workflow is red only at the P1-T06 size gate:
`base_image_compressed_mb: 210.0 > limit 150`. The artifact was still uploaded
(`aetheros-images`, 528 MB, not expired), so a deploy can use it.

This is a budget decision, not a build failure: the hardware-GL stack adds
~77 MB (LLVM + iris) to the 134 MB software image. The device performance
comparison is 0.6 ms/frame on GL versus 370–440 ms on softpipe, which is the
difference between R16/R17 passing and failing. Options:

1. **Adopt the larger image** for the Dell and waive/raise the 150 MB P1
   budget for the GL variant.
2. Keep the 134 MB software image as the shipping default and use the GL image
   only for the owner's performance testing.
3. Spend a separate round shrinking the GL image (strip LLVM, drop unused
   gallium drivers) before changing the budget.

The machine became unreachable after a reboot attempt before this image could
be deployed (both 192.168.68.150 and 192.168.68.112 timed out). The deploy is
pending the laptop coming back; the artifact and the deploy command are ready.
