# Compositor: the shell chrome is built but never drawn — element order

- **Date:** 2026-11-29
- **Scope:** `compositor/` (DRM/KMS backend), bug fix, owner priority "get the OS
  up and running"
- **Images:** before = `46281566985` (gitea `5c00729`), fix = the next image
- **Symptom:** the Dell boots to a wallpaper-only desktop. The menu bar, dock and
  panels never appear.

## 1. Measured facts (device, before the fix)

From the Dell with `AETHER_COMPOSITOR_DUMP_FRAME` enabled:

| Evidence | Value |
| --- | --- |
| `SURFACE_ELEMENT` | `background buffer=1920x1080`, `menubar 1920x28`, `dock 720x64` — all three elements **are** built |
| `LAYER_DAMAGE` | present for background (1920x1080), menubar (0,0 1920x28) and dock (600,1016 720x64) |
| `FRAME n=2` | `damage_px=2073600` (whole 1920x1080 output) — contains **only** the wallpaper |
| `FRAME n=3,4` | `damage_px=2` (the shell's 1×1 keepalive) — still only the wallpaper |
| Dumped frame | 0.0 % black, wallpaper gradient present, rows 0-27 pixel-identical to the wallpaper rows below them (min/max/mean 11/13/12), brightest pixel in the menubar band = wallpaper colour `(11,18,32)` |

So: the chrome surfaces map, are configured, hold buffers, produce render
elements **and** produce damage — and still never reach a pixel.

## 2. The hypothesis in the brief: disproved

The hypothesis was that `record_layer_damage`'s `self.frames.add_damage(output)`
never reaches the presented frame, so `render_frame` clips the chrome away.

That is **not** what happens, on two independent counts:

1. **The frame counters are not the renderer's damage.** `FrameScheduler` only
   paces frames; `DrmCompositor::render_frame` takes no damage argument at all
   (`compositor/src/backend/drm.rs::present`). What each element repaints is
   decided inside Smithay by `OutputDamageTracker` from the elements' own
   `damage_since_commit()` and their state changes
   (`smithay-0.7.0/src/backend/renderer/damage/mod.rs:316`). A `damage_px=2`
   frame is therefore not a clipped frame.
2. **Layer damage does reach the scheduler.** The new headless test
   `layer_damage_after_a_full_frame_reaches_the_next_frame`
   (`compositor/tests/chrome_layer_damage.rs`) commits a full-output wallpaper
   (frame 1, `damage_px=1920*1080`), then maps a 64×64 top-layer surface with
   content. The **next** presented frame carries `damage_px ≥ 4096`, the
   `LAYER_DAMAGE` marker places it at `(0,0) 64x64`, and the PPM dump of that
   frame contains its four quadrant colours. The commit path
   (`record_surface_damage` → `record_layer_damage` → `FrameScheduler::add_damage`)
   is intact.

## 3. Root cause: the element stack was handed over back-to-front

`DrmCompositor::render_frame` / `OutputDamageTracker::render_output` document
their `elements` slice as **front-to-back**
(`smithay-0.7.0/src/backend/drm/compositor/mod.rs:1680`,
`src/backend/renderer/damage/mod.rs:313`). Smithay walks that slice starting at
the front:

- `damage_output_internal` accumulates each element's **opaque regions** and
  then scores any later element whose visible area is `0` after subtracting them
  as `Skipped` (`damage/mod.rs:520-560`);
- the paint loop then iterates the slice **reversed** (`.iter().rev()`), so the
  last entry is the backdrop (`damage/mod.rs:379`).

`collect_elements` built the stack in **drawing order**, i.e. back-to-front:
background layer, then windows, then top/overlay chrome, then the cursor. The
first element was therefore the opaque 1920×1080 wallpaper — read by the tracker
as the *frontmost* surface. Every menu-bar and dock element was scored
`Skipped` on every frame: element built (`SURFACE_ELEMENT`), damage recorded
(`LAYER_DAMAGE`), nothing drawn, and the frame contains exactly the wallpaper
that is painted last.

This is proven directly, with Smithay's real tracker, by
`element_order_decides_whether_the_chrome_is_drawn`:

| Element order handed to `OutputDamageTracker` | menu bar state |
| --- | --- |
| `[wallpaper, menubar]` (the bug) | `Skipped` |
| `[menubar, wallpaper]` (fixed) | `Rendering`, `visible_area = 1920*28` |

The same mis-ordering also fed the plane-selection algorithm, which likewise
expects front-to-back (`compositor/mod.rs:1169`).

## 4. The fix

Minimum change, at the source — **not** the whole-output-repaint fallback:

| File | Change |
| --- | --- |
| `compositor/src/backend/mod.rs` | new `front_to_back(elements)`: reverses a back-to-front stack into the front-to-back order Smithay requires (documented with the 2026-11-29 root cause), plus a unit test pinning the invariant |
| `compositor/src/backend/drm.rs` | `collect_elements` (builds back-to-front, the natural description of the stack) now returns `crate::backend::front_to_back(elements)`; module doc corrected |

Nothing else changes: damage recording, frost/backdrop passes and the
`SURFACE_ELEMENT`/`FRAME` markers behave as before. The whole-output fallback
("any chrome commit forces a full repaint") was **not** used: it would have
masked the real defect and answered the wrong question.

## 5. Tests

`compositor/tests/chrome_layer_damage.rs` (new):

| Test | Proves |
| --- | --- |
| `element_order_decides_whether_the_chrome_is_drawn` | root cause, on the dev host, with Smithay's own `OutputDamageTracker`: back-to-front ⇒ menu bar `Skipped`, front-to-back ⇒ `Rendering` with the full band visible |
| `layer_damage_after_a_full_frame_reaches_the_next_frame` | end-to-end headless: wallpaper full frame (`damage_px=2073600`) → 64×64 top-layer chrome commit → next frame `damage_px ≥ 4096`, `LAYER_DAMAGE placement=0,0`, and the PPM dump of that frame carries the surface's pixels over the wallpaper |

`compositor/src/backend/mod.rs` unit test `element_stack_reaches_the_renderer_front_first`
guards the reversal itself.

## 6. Gate results (dev host, this session)

| Gate | Command | Result |
| --- | --- | --- |
| Lib + integration tests | `LIBRARY_PATH=/opt/homebrew/lib cargo test -p aether-compositor` | **all green**: 103 lib, +2 new (`chrome_layer_damage`), all other suites 0 failed |
| Linux target (DRM path type-check) | `./compositor/scripts/check-linux-target.sh` | `Finished dev profile` |
| Shaders | `./compositor/scripts/check-shaders.sh` | `RESULT: all glass shaders compile` |
| KMS checklist selftest | `./compositor/scripts/kms-checklist.sh --selftest` | `SELFTEST: PASSED` (all 11 cases) |
| Fixture grade: full | `--grade compositor/scripts/fixtures/kms-full-tier.log --tier full` | 24 passed, 0 failed, 1 warning — `CHECKLIST: PASSED` |
| Fixture grade: minimal | `--grade … kms-minimal-tier.log --tier minimal` | 23 passed, 0 failed, 2 warnings — `CHECKLIST: PASSED` |
| Fixture grade: hidpi | `--grade … kms-hidpi-tier.log --tier full` | 25 passed, 0 failed, 0 warnings — `CHECKLIST: PASSED` |
| Fixture grade: degraded | `--grade … kms-degraded-tier.log --tier full` | 22 passed, 0 failed, 3 warnings — `CHECKLIST: PASSED` |
| `SURFACE_ELEMENT` grade | inside every fixture grade | `PASS … surface content composited` |

The DRM element order itself is host-untestable (the module only compiles for
`target_os = "linux"` + `feature = "drm"`), so it is covered by the type-check,
the pure `front_to_back` unit test and the tracker test above. Hardware
confirmation is the next step.

## 7. Device command (hardware-gated, next image)

```sh
# on the Dell, inside the seat/DRM session, after flashing the new image
AETHER_COMPOSITOR_DUMP_FRAME=/tmp/aether.ppm \
AETHER_COMPOSITOR_DUMP_FRAME_AFTER=4 \
AETHER_COMPOSITOR_RUN_SECS=20 \
  aether-compositor >/tmp/aether.log 2>&1
grep -E 'SURFACE_ELEMENT|FRAME |LAYER_DAMAGE|DUMP_FRAME' /tmp/aether.log | head -20
scp dell:/tmp/aether.ppm .
```

(`_AFTER=4`: the shell maps and paints between the initial modeset frames and
frame 4 on the reference run. If the PPM is still wallpaper-only, raise it —
frames advance on the shell's keepalive too.)

Then the graded run with the shell and a window:

```sh
AETHER_COMPOSITOR_DUMP_FRAME=/tmp/aether.ppm AETHER_COMPOSITOR_DUMP_FRAME_AFTER=4 \
  ./compositor/scripts/kms-checklist.sh --no-build --duration 30 --client 'foot'
```

Accept:

1. The PPM shows the menu bar band (rows 0-27) and the dock (600,1016 720×64) —
   **not** wallpaper. The menubar band must no longer be pixel-identical to the
   rows just below it.
2. `SURFACE_ELEMENT` still lists background, menubar and dock (elements are not
   lost).
3. `kms-checklist.sh` prints `CHECKLIST: PASSED`, including
   `surface content composited`.
4. No `AETHER_COMPOSITOR_DUMP_FRAME_FAILED`, no `DRM_PENDING_TIMEOUT`.

## 8. Residual risks

- **Only element order changed.** If the panels still do not appear, the next
  suspects in order are (a) the shell's own buffer content being transparent,
  (b) frost elements painting over the surface content (they are pushed behind
  the surface element per surface, so this would show as panels of the wrong
  colour rather than none at all), and (c) the wallpaper being re-painted on top
  by a second background surface. The dump in step 7 distinguishes these cases.
- The `damage_px=2` keepalive frames remain as they were: the scheduler still
  only paces frames, and Smithay still decides the painted region. That is
  unchanged behaviour, not a regression.
- The dev-host test suite needs `LIBRARY_PATH=/opt/homebrew/lib` (Homebrew
  `libxkbcommon`), as documented in the earlier compositor result notes; a bare
  `cargo test` on macOS fails at link time before this change too.
