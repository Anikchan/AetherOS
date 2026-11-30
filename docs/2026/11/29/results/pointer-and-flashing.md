# Pointer and "flashing components" — fixes and diagnostics

- Date: 2026-11-29 (evening)
- Image under test: build `46289611175` (`56e8f0d`), deployed round
  `deploy-20261129T175124Z` (21/21), desktop verified in pixels
  (`desktop-rendered.png`)
- Owner report after that round: **"Aether loads some UI but side and middle
  components keeps flashing"** and **"mouse point is not available"**
- Fix commit: `e31c7a5`; image build `…` (the first build after it)

## 1. There was no pointer on screen (fixed)

The composed frame has no cursor and the panel shows none: the shell is a
`wlr-layer-shell` client that never calls `wl_pointer.set_cursor`, and the
compositor started with `CursorImageStatus::Hidden`. `collect_elements` only
ever built an element for `CursorImageStatus::Surface`, so nothing was drawn —
the touchpad was working the whole time (`AETHER_COMPOSITOR_POINTER` lines) and
moved an invisible pointer.

Fixed in `compositor/src/backend/cursor.rs` (new) + `collect_elements`:

- a 12×19 arrow bitmap (black outline, white fill, hotspot at the tip) uploaded
  once per backend as a `MemoryRenderBuffer`;
- drawn as `Kind::Cursor` for every status except `Hidden` and `Surface`
  (a client cursor surface still wins);
- `AETHER_COMPOSITOR_CURSOR: source=builtin|client`, printed on change;
- motion already damages a 32×32 box around the pointer
  (`AetherCompositor::damage_pointer`), so a moving pointer repaints only that
  box.

## 2. Invisible overlay panels took the pointer (fixed)

`pointer_target()` walked `layer_surfaces` and hit-tested the *geometry* of each
Top/Overlay surface. The three lazy overlay panels (launcher, notifications,
control-center) are created the first time their overlay opens and stay in the
list when they are unmapped, so they kept receiving `enter`/`motion` events:

```
AETHER_COMPOSITOR_POINTER: surface=aether-shell-launcher x=220 y=115 event=enter
AETHER_COMPOSITOR_POINTER: surface=aether-shell-control-center x=12 y=962 event=enter
```

while `AETHER_COMPOSITOR_LAYER_DAMAGE` only ever listed `background`, `menubar`
and `dock` — i.e. those panels had **no buffer** and were not on screen. The
shell reacted to hover on invisible panels, which is one way the chrome can
animate in and out while the user only moves the mouse.

Fixed: `surface_has_buffer()` (reads `RendererSurfaceStateUserData`, the same
state the elements are built from) gates the layer-surface hit test.

## 3. "Components keep flashing" — instrumentation

`AETHER_COMPOSITOR_SURFACE_ELEMENT` is logged **once per surface**, so a surface
that is built on one frame and dropped on the next leaves no trace; the frame
markers are sampled (`n <= 5` or every 120th). The existing evidence therefore
could not distinguish "the chrome blinks" from "the chrome is stable".

Two additions, no behaviour change:

- `AETHER_COMPOSITOR_ELEMENT_SET: n=<frame> count=<n> labels=<a,b,c>` — the
  composited surface set, printed **whenever it changes**. A blink is a line
  that loses `menubar`/`dock` and a later line that regains it.
- `AETHER_COMPOSITOR_DUMP_FRAME_EVERY=<n>` /
  `AETHER_COMPOSITOR_DUMP_FRAME_COUNT=<n>` — dump a *sequence*
  (`<stem>-<frame>.ppm`), so alternate frames can be compared pixel by pixel
  instead of trusting one image.

### Device procedure (after flashing the new image)

On Ubuntu, patch the stick's GRUB for one diagnostic boot:

```
aether.boot=stay
systemd.setenv=AETHER_COMPOSITOR_DUMP_FRAME=/tmp/frames/f.ppm
systemd.setenv=AETHER_COMPOSITOR_DUMP_FRAME_AFTER=2
systemd.setenv=AETHER_COMPOSITOR_DUMP_FRAME_EVERY=1
systemd.setenv=AETHER_COMPOSITOR_DUMP_FRAME_COUNT=60
```

Then, over SSH on AetherOS:

```
grep -E 'ELEMENT_SET|CURSOR|SURFACE_ELEMENT' /var/log/aether/compositor.log
ls -l /tmp/frames/ | head
```

and grade the sequence off the device with the new helper (it reports, per
frame, whether the menu bar band and the dock rect hold panel pixels or are
identical to the wallpaper, and asserts the verdict):

```
compositor/scripts/frame-sequence.py /tmp/frames --expect stable
```

Acceptance:

| Check | Expected |
| --- | --- |
| `AETHER_COMPOSITOR_CURSOR: source=builtin` | once, on the first frame |
| `ELEMENT_SET` | one line `labels=background,menubar,dock,cursor` and no later line missing `menubar`/`dock`/`cursor` while idle |
| frame sequence | menubar band (rows 0–27) and dock rect (600,1016 720×64) identical across frames, with panel pixels (not wallpaper) |
| pointer | visible arrow at the pointer position in the frames |

A frame sequence whose menubar/dock band alternates between "panel" and
"wallpaper" is the blink reproduced in pixels; the band statistics
(`min/max/mean` per row) identify which frame class is wrong.

## 4. Evidence so far (before the fix)

From the running `46289611175` image:

```
AETHER_COMPOSITOR_LAYER_DAMAGE: namespace=aether-shell-background 1920x1080
AETHER_COMPOSITOR_LAYER_DAMAGE: namespace=aether-shell-menubar   1920x28
AETHER_COMPOSITOR_LAYER_DAMAGE: namespace=aether-shell-dock      600,1016 720x64
AETHER_COMPOSITOR_BUFFER_RELEASED: surface=0 / surface=1   (36 times, idle)
AETHER_COMPOSITOR_IDLE: idle_ms=336152 idle_pct=34.6 frames=446
```

The 36 buffer releases with only three damaged layer surfaces means the shell
was still painting chrome while idle (the clock ticks once a second and the
tray redraws); each paint is a full-surface SHM commit, so a blink caused by
*content* would show as alternating panel pixels in the sequence.

## 5. Honest limits

- The pointer and hit-test fixes are code-level and host-tested only
  (`cargo test -p aether-compositor`, `check-linux-target.sh`,
  `check-shaders.sh`, `kms-checklist.sh --selftest`); the DRM path runs on the
  Dell and needs the flash to be observed.
- The arrow is drawn by the GLES path at buffer scale 1; on a HiDPI panel it
  will be upscaled with the rest of the software-composited layer content.
- The blink is **diagnosed, not yet fixed**: the sequence dump decides which
  frame class loses the panels, and only then is a fix written.

## 6. Second round — the boxes are phantom glass panels (fixed)

Owner feedback on the image built from `e31c7a5` (pointer drawn correctly):

> I could find the mouse pointer but the movement lags a lot. Also in the middle
> and right edge there are boxes which does not show anything.

**The boxes.** `push_frost()` resolves the glass plan from a layer surface's
*rect* and builds a full-panel frost element; it never asked whether the surface
had a buffer. The shell creates all six layer surfaces up front (background,
menubar, dock, launcher, notifications, control-center) and maps the last three
only while their overlay is open. So on every frame whose plan included them —
full-damage frames and buffer-age-replay frames — three rounded glass boxes were
composited: one in the middle (launcher), one along the right edge
(notifications) and one for the control center. On the next strip frame the plan
excluded them, so they disappeared. That is exactly "boxes which show nothing"
and a large part of "components keep flashing": the boxes blinked with the frame
class, not the chrome.

Fix: `glass_layer_surfaces()` and `glass_surfaces()` require
`surface_has_buffer()`, the same gate the pointer hit test uses. Measured on the
previous boot: steady-state frames already reported `frosted=2`
(menubar+dock), while the full-damage frame reported `frosted=5` — the three
extra elements were the phantom panels.

**The lag.** The tier policy (`effects.observe`) was fed the *modelled* frame
cost `est_ms`, which is `0.000` on this build. The compositor therefore stayed at
the Full tier with **measured** frames of roughly a second on the software
rasteriser (softpipe), i.e. about 1 fps, and the pointer moved in 1 s jumps.
`DrmBackend::present` now measures its own wall-clock time and reports it
(`render_ms=` in the FRAME marker); a degrade caused by the measurement is
latched, so the model cannot raise the tier back and make the desktop flap
between glass and no glass.

**Frame orientation.** The frame dump reads the swapchain slot back with
`ExportMem::copy_texture`, whose row order follows the buffer's modifier: every
slot read back **bottom-up** on this boot (menubar along the bottom, text
mirrored, dock along the top), while the *previous* boot's dump was upright.
That is a readback property, not a display flip — the panel is upright (the
pointer moves the right way and the owner sees a normal layout).
`frame-sequence.py` now detects the mirror per frame and grades the normalised
coordinates.

**Sequence verdict.** 19 frames captured on the last boot:

```
frames=19 panel=19 wallpaper_only=0 orientations=mirrored
SEQUENCE: stable
```

Every frame holds the menu bar (`min/max/mean 13/255/18`, 342 bright pixels) and
the dock (`13/242/23`). The chrome was never dropped from the composition; what
blinked was the phantom frost panels.

## 7. The machine rebooted without failsafe evidence

At ~00:29 the machine came back on Ubuntu with **no** `aether-failsafe.log` and
no `aether-safe-mode` counter on the stick. That boot had `aether.boot=stay`
(which suppresses the auto-return by design), so the likely path is the hardware
watchdog resetting under sustained ~1 fps softpipe load, after which `BootOrder`
(Ubuntu first, AetherOS appended) took the machine back to Ubuntu on its own.
This is the failsafe the owner asked to keep: a bad or crashed AetherOS boot
lands on Ubuntu without a key press. The measured-time tier degrade removes the
sustained load that preceded it.

Next diagnostic boot keeps `aether.boot=stay` **off** so the health gate can
return the machine by itself, and uses `BootNext` (one shot) rather than a
`BootOrder` edit, so the firmware always falls back to Ubuntu.

## 8. Acceptance for the next image

| Check | Expected |
| --- | --- |
| `AETHER_COMPOSITOR_CURSOR: source=builtin` | present |
| `AETHER_COMPOSITOR_ELEMENT_SET` | last line `labels=aether-shell-background,aether-shell-menubar,aether-shell-dock,cursor` |
| `AETHER_COMPOSITOR_GLASS_SHADER … frosted=` | `2` on every frame class (no 5-element phantom frames) |
| `AETHER_COMPOSITOR_FRAME … render_ms=` | seconds at first, then a `EFFECT_TIER_SWITCH … reason=measured-frame-time` and `render_ms` in the tens of milliseconds |
| `AETHER_COMPOSITOR_IDLE … frames=` | grows by tens per second after the switch (was ~1.3) |
| grid of boxes | none in the middle or along the right edge |

## 9. Measured on the device (image `df97231e`, build `46299106331`)

Diagnostic boot with the frame sequence armed and **no** `aether.boot=stay`
(one-shot `BootNext`, so the failsafe stays live):

```
AETHER_COMPOSITOR_CURSOR: source=builtin
AETHER_COMPOSITOR_ELEMENT_SET: n=1 count=1 labels=cursor
AETHER_COMPOSITOR_ELEMENT_SET: n=2 count=4 labels=aether-shell-background,aether-shell-menubar,aether-shell-dock,cursor
AETHER_COMPOSITOR_FRAME: n=1 … render_ms=95.3
AETHER_COMPOSITOR_FRAME: n=2 … render_ms=1000.6
AETHER_COMPOSITOR_FRAME: n=3 … render_ms=999.4
AETHER_COMPOSITOR_EFFECT_TIER_SWITCH: from=full to=reduced reason=measured-frame-time
AETHER_COMPOSITOR_EFFECT_TIER_SWITCH: from=reduced to=minimal reason=measured-frame-time
AETHER_COMPOSITOR_IDLE: idle_ms=11307 idle_pct=7.5 frames=1075
```

- the element set **never changed again**: the chrome was never dropped;
- `frosted=2` on the full-damage frames (was `5`: three phantom panels);
- measured frames were **1 000 ms** at Full — the lag the owner felt — and the
  measured-time policy dropped Full → Reduced → Minimal within a few frames;
- the frame counter went from **~1.3 fps to ~95 fps** (`1075` frames in
  11.3 s), which is the pointer-lag fix;
- eight dumped frames across the tier switch all carry the menu bar and the
  dock (`frame-sequence.py`: `frames=8 menubar=8 dock=8 missing_chrome=0`,
  `SEQUENCE: stable`).

**Visual defect found in the same frames:** the panels were *light* — grey at
Full, near-white at Minimal — because `GlassPipeline` defaulted to
`Theme::Light` (white tint) and the Minimal material hardcoded a
`0.97/0.97/0.98` panel. On the dark desktop that is a bright bar behind the
shell's own dark pill.
Fix (`380f2df`): dark theme by default (tint darkens the blurred backdrop) and
a dark Minimal panel (`0.055/0.067/0.086` at 92 %). Host gates: all
`aether-compositor` suites green, shaders compile, checklist selftest and both
graded fixtures pass.

**Dump orientation** is per boot: the previous boot read back upright, this one
bottom-up (`f-2` … `f-410` mirrored, `f-411` … `f-1076` upright by brightness
heuristic after the tier switch brightened the panels). The panel itself is
upright — the pointer tracks the touchpad's direction — so this is the
`copy_texture` readback following the buffer modifier, not a display flip. The
checker therefore looks for the chrome at both ends of the frame.

## 10. The failsafe was reverting a *healthy* desktop (fixed)

After the round above the machine returned to Ubuntu by itself. The ESP carried
`aether-safe-mode count=2` (updated 20:51:31Z) and
`aether-fallback.txt reason=desktop health gate: shell-never-connected
shell-never-painted (still unhealthy in safe mode)`.

The gate was right about the journals and wrong about the desktop:

- it greps `journalctl -u aether-shell` for `AETHER_SHELL_LAYER_HOST` and
  `AETHER_SHELL_LAYER_PAINT|AETHER_SHELL_LAYER_RUN`;
- those markers were printed **only by the harness summary** (`--connect`,
  `--check`), never by the live `run()` loop. A real desktop therefore logged
  `AETHER_SHELL_KEYMAP` and `AETHER_SHELL_KEEPALIVE` and nothing the gate
  looked for;
- so *every* healthy boot counted as unhealthy: boot 1 armed attempt 1, its
  successor escalated and returned to Ubuntu. With the safe-mode retry added
  earlier the same day, that is worse than the pre-retry behaviour.

Fixes (`71d23ac`, `beb051e`):

1. the live shell prints `AETHER_SHELL_LAYER_HOST` once at start and
   `AETHER_SHELL_LAYER_FIRST_PAINT` on each surface's first buffer (a distinct
   marker, so the run summary's `AETHER_SHELL_LAYER_PAINT` lines keep the final
   counts the handshake test reads);
2. the gate accepts the compositor's own evidence as well —
   `CLIENT_MAPPED` for "connected", `ELEMENT_SET … count>=3` for "painted" — so
   a marker rename can never wedge the failsafe again;
3. the safe-mode selftest gained the "element set only" case (67 cases).

The ESP counter is wiped by the next flash (the image is written to the stick),
so the next AetherOS boot starts at `count=0`.

## 11. Failsafe contract, as left on the machine

- `BootOrder` = `0005,0002,0000,0003,0004,0001,0006` → **Ubuntu first, AetherOS
  appended**. A power cut, a reset or a broken AetherOS boot lands on Ubuntu.
- Entering AetherOS uses a one-shot `BootNext` (`aether-boot-switch aether`),
  which the firmware deletes: the next reboot is Ubuntu again.
- The desktop health gate returns the machine to Ubuntu by itself when the
  desktop is genuinely unusable, and the safe-mode retry gives a rendering
  regression one reduced-tier boot before that happens.
- `aether.boot=stay` and `/etc/aether/no-auto-reboot` remain the explicit
  opt-outs; neither is set on this image.

## 12. Failsafe regression verified fixed on the device (image `9e51318f`, build `46310075408`)

Two consecutive AetherOS boots after the flash, each checked on the machine:

```
journalctl -b -u aether-shell | grep AETHER_SHELL_LAYER
AETHER_SHELL_LAYER_HOST: display=wayland-0 outputs=1 output=1920x1080 scale=1 seat=keyboard+pointer
AETHER_SHELL_LAYER_FIRST_PAINT: name=background mapped=true buffer=1920x1080 last_ms=45.269
AETHER_SHELL_LAYER_FIRST_PAINT: name=menubar    mapped=true buffer=1920x28  last_ms=0.154
AETHER_SHELL_LAYER_FIRST_PAINT: name=dock       mapped=true buffer=720x64   last_ms=0.137

journalctl -b -u aether-desktop-health
aether-desktop-health: desktop evidence is healthy (frames>=3, client mapped, layers, shell painted, log fresh).
AETHER_DESKTOP_HEALTH: SAFE_MODE cleared count=0 (nothing was recorded).      [twice, 2-min timer]

<esp>/aether-safe-mode   -> absent
<esp>/aether-fallback.txt-> absent
```

Frame pacing on the same boot: `EFFECT_TIER_SWITCH … reason=measured-frame-time`
(full → reduced → minimal), `render_ms` from 235 ms to **1.5 ms**, and **1726
frames in 15.4 s (~112 fps)**. Two boots in a row stayed on AetherOS with the
counter absent, so the gate no longer reverts a working desktop.

Boot state left on the machine:

```
BootCurrent : 0006 (AetherOS)
BootNext    : 0005 (Ubuntu, one-shot — any reboot returns to Ubuntu)
BootOrder   : 0005,0002,0000,0003,0004,0001,0006   (Ubuntu first, AetherOS last)
Marker      : absent (not persistent)
stay flags  : none
```

Entering AetherOS again is `aether-boot-switch aether` from Ubuntu; nothing else
is needed, and every failure path (panic, watchdog, unhealthy desktop, plain
reboot) lands on Ubuntu.
