# Mouse lag: the cursor was re-rendering the primary

- Date: 2026-12-05
- Owner report: *"sometimes mouse movement lags and stucks sometimes"* — this
  is the first fix of the gap round, because it makes the desktop feel broken.
- Machine: Dell, software image `a915544b`, compositor tier `minimal`,
  8 cores, 23.7 GB.

## What the measurements said

A manual sweep on a clean desktop (session restarted, no panels) already
reproduced it. 40 pointer moves over the wallpaper produced **4 slow frames**;
the slowest took **445-512 ms**:

```
AETHER_COMPOSITOR_FRAME_SLOW: n=27 elements_ms=0.1 render_ms=445.1
    queue_ms=0.0 total_ms=445.2 damage_px=400 tier=minimal layers=aether-shell-menubar
AETHER_COMPOSITOR_FRAME_SLOW: n=28 elements_ms=0.7 render_ms=512.5
    total_ms=513.2 damage_px=259296 layers=aether-shell-menubar,aether-shell-control-center
AETHER_COMPOSITOR_FRAME_SLOW: n=29 elements_ms=0.0 render_ms=501.2
    total_ms=501.2 damage_px=1472 tier=minimal layers=none
```

The damage is a 32x32 cursor box (`damage_px=1024` in other frames), yet
`render_ms` is ~400 ms. The element phase is 0.1 ms, so the cost is the
primary-buffer render: the buffer-age replay includes the large elements behind
the cursor (wallpaper, window, panel), and softpipe rasterises them again for
every cursor frame. The cursor plane is present (`cursor=256x256`) but the
damage box still forced a primary frame.

## The fix

The built-in arrow now rides the CRTC's hardware cursor plane:

- `HwCursor` (in `compositor/src/backend/drm.rs`) creates a 12x19 ARGB8888
  dumb buffer, uploads the same arrow mask, and calls
  `set_cursor2(crtc, Some(buffer), (0, 0))` once.
- `pointer_move_to` calls `move_cursor` for every motion, so libinput and the
  agent channel both move the plane directly.
- `damage_pointer` is a no-op when the plane is active: the primary buffer
  never contained the cursor, so there is nothing to repaint.
- `on_vblank` re-applies the arrow after each page flip, because
  `DrmCompositor` resets the cursor plane on the primary commit.
- Hidden and client-surface cursors keep the composited path; a driver with no
  cursor plane logs `AETHER_COMPOSITOR_HW_CURSOR: state=unavailable` and keeps
  the old behaviour.

Expected evidence on the image:

```
AETHER_COMPOSITOR_HW_CURSOR: state=ready size=12x19
```

and a wallpaper sweep with `presents` near zero and **no** `FRAME_SLOW` from
the cursor.

## Device round 1 (image 47534271203, sha256 80d2f5d4…)

The image deployed 18/18 and the compositor came up, but the cursor plane was
rejected:

```
AETHER_COMPOSITOR_HW_CURSOR: state=unavailable error=set_cursor2: Invalid argument (os error 22)
```

The 12x19 bitmap is below the cursor plane's minimum size (Intel cursor planes
are 64x64 or larger), so the legacy ioctl returns `EINVAL`. The fallback
behaviour is correct — the composited arrow stayed, the desktop was usable,
and the log named the reason instead of hiding it.

Fix: `HwCursor::new` now clears a transparent 64/128/256 buffer, draws the
12x19 arrow at (0, 0), and keeps the first size `set_cursor2` accepts. A
fast `compositor-binary` workflow builds just the binary on ubuntu-22.04 so it
can be bind-mounted over `/usr/bin/aether-compositor` for the next device
check without rebuilding the image.

## Device round 2

TBD after the 64/128/256 binary is bind-mounted.

## Why this does not fix R16-R18

Opening an app or the spotlight is a real scene change (a 746k-px window or a
268k-px launcher), so the primary frame still costs ~400 ms on softpipe. The
cursor fix makes the *pointer* smooth during and after those frames; the
app-open latency itself still needs the hardware-GL image (iris: 0.6 ms/frame,
blocked by the host-glibc build).
