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
