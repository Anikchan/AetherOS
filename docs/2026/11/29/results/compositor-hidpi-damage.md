# D6 — HiDPI device-scale rendering and multi-output damage space (compositor residuals)

- Date: 2026-11-29
- Session: compositor residual round (HiDPI + multi-output damage)
- Territory: `compositor/**`, this file
- Host: macOS dev host, headless backend only. **No Linux/DRM device was
  available in this session**, so every KMS statement below is hardware-gated
  with its exact command.

## 0. What this closes

Two documented residuals in the compositor:

1. **HiDPI** — a scaled output rendered soft content because the glass backdrop
   was rasterised at logical size inside a physical-sized capture texture.
2. **Multi-output damage space** — layer placements are per-output, while the
   frame scheduler keeps one damage set. A layer on the secondary output
   therefore queued primary-output coordinates.

## 1. HiDPI: draw device-scale content

### 1.1 The defect

`GlassPasses::backdrop` captures the wallpaper into an offscreen texture whose
extent is already **physical** (the earlier capture-bound fix passes
`physical_size()` as the bound). But `capture` drew each background layer
element with `element.geometry(Scale::from(1.0))`:

```rust
// before
let geometry = element.geometry(Scale::from(1.0f64));
```

`WaylandSurfaceRenderElement::geometry(scale)` returns
`location + view.dst * scale`; with `scale = 1.0` the size is the surface's
**logical** size, while `location` is already physical and the texture is
physical. At 1.5x the wallpaper therefore covered only two-thirds of the
capture, and at 2x only half; the frost chain then sampled an upscaled,
misaligned backdrop under every glass surface. The main scene elements were
already correct (smithay's surface element applies the surface's
`buffer_scale` to `src` and the output scale to `geometry`), so the gap was
exactly the backdrop pass.

### 1.2 The fix

- `capture` now takes the output `scale` and draws background elements with
  `element.geometry(Scale::from(scale))`. A client that set
  `wl_surface.buffer_scale` to the output scale (the shell does: it renders
  `width * scale` pixels) now feeds a **1:1** physical wallpaper into the
  capture; a client that draws at logical size is reported by the render-size
  marker below.
- `AETHER_COMPOSITOR_OUTPUT_SCALE` (DRM, default 1) advertises a fractional
  output scale on the KMS connector, so the HiDPI path can actually run on a
  panel instead of being headless-only. `register_output` reports it as
  `AETHER_COMPOSITOR_OUTPUT ... scale=/logical=`. The pointer stays in logical
  space with the scaled output: relative libinput motion is divided by the
  scale and `clamp_to_output` bounds it to the logical (mode / scale) area, so
  the cursor moves 1:1 with the device and cannot park outside the panel.
- New marker, emitted once per surface when it first commits a buffer on a
  scaled output (or with `buffer_scale > 1`):

  ```text
  AETHER_COMPOSITOR_SURFACE_RENDER: surface=<namespace|window-N> buffer_scale=N \
      logical=WxH physical=WxH output_scale=S
  ```

  `physical` is `round(logical * S)` from the new
  `glass_shader::physical_render_size`. `buffer_scale >= ceil(S)` plus
  `physical == logical * S` is the gradeable definition of "device-scale".
- The backdrop extent computation was moved to the pure
  `glass_shader::union_region` so it unit-tests on the macOS host (the GL code
  only compiles for the Linux DRM target). `glass_gles::union_region` delegates
  to it.

### 1.3 Headless evidence (measured, p3_t02)

```text
AETHER_COMPOSITOR_OUTPUT: name=aether-headless-1 mode=2880x1800 scale=1.5 logical=1920x1200 position=1920,0
AETHER_COMPOSITOR_BUFFER_SCALE: surface_buffer_scale=2
AETHER_COMPOSITOR_SURFACE_RENDER: surface=aether-shell-test buffer_scale=2 logical=1920x32 physical=2880x48 output_scale=1.5
```

The panel is configured at 1920x32 logical on the 1.5x output, the renderer
draws it over 2880x48 physical texels, and the client's buffer scale 2 covers
them (downsampled 2 -> 1.5, i.e. supersampled, never upscaled).

### 1.4 Tests

- `glass_shader::tests::backdrop_texture_is_the_physical_union_at_15_and_2` —
  the backdrop texture extent at 1.5x and 2x is the physical footprint
  (`physical_rect`), clipped to the physical output; disjoint surfaces union to
  their physical bounding box.
- `glass_shader::tests::physical_render_size_draws_device_scale_buffers_1_to_1`
  — 360x32 logical -> 540x48 at 1.5x and 720x64 at 2x; a device-scale buffer is
  1:1 at 2x; scale 1 is the identity.
- `glass_shader::tests::damage_rects_scale_consistently_at_15_and_2` — the
  absolute `physical_rect(damage)` and the surface-local `physical_damage`
  describe the same texels at 1.5x and 2x (origin and size), with exact values
  pinned.
- `lib::layer_damage_tests::device_render_size_is_physical_at_the_output_scale`
  — 1.5x/2x render size for a 1920x32 panel; scale 1 identity.
- `tests/p3_t02_headless.rs` asserts the real `SURFACE_RENDER` marker for the
  panel on the 1.5x `aether-headless-1` output.

### 1.5 Graded on-device check

`kms-checklist.sh` gained check 12. When the run's `AETHER_COMPOSITOR_OUTPUT`
reports `scale > 1`, every `AETHER_COMPOSITOR_SURFACE_RENDER` line must satisfy
`buffer_scale >= ceil(output_scale)` and
`physical == round(logical * output_scale)`; a scaled run with no
`SURFACE_RENDER` marker fails. At scale 1 the check is a WARN (nothing to
grade), so the two existing Dell fixtures still pass.

New fixture `compositor/scripts/fixtures/kms-hidpi-tier.log` (a 2x run) scores
**PASS**; the `--selftest` mutation that keeps `logical=360x32` but changes
`physical=720x64` to `physical=360x32` (a client still rendering at logical
size) scores **FAIL**.

## 2. Multi-output damage space

### 2.1 Decision: keep one shared damage space (option b), and make it correct

Option (a) — a per-output damage set — was rejected for now: the DRM renderer
composes exactly **one** connector (`drm.rs::present` builds one element list for
`self.output`), and the headless backend renders nothing. A per-output map would
add scheduler state with no consumer, while the damage-scoped glass maths
(`frost_region_scaled`, `backdrop_regions`) is already expressed against a single
origin. Instead the single space is made **globally correct**:

- `layer_surface_rect` still returns the placement relative to the surface's own
  output (0,0 is that output's corner), which is the space the DRM renderer
  draws with (`output=`).
- `record_layer_damage` now offsets the output-local rect by the output's layout
  position (`Output::current_location`, `(0,0)` for the primary) before queuing
  it (`global=`). So a layer on the secondary output damages the secondary
  output's region, not the primary origin.
- The marker now carries both spaces and the output name:

  ```text
  AETHER_COMPOSITOR_LAYER_DAMAGE: namespace=<ns> placement=x,y local=x,y,WxH \
      output=x,y,WxH global=x,y,WxH output_name=<name>
  ```

  `output` stays output-local so the existing check 9
  (`placement + local == output`) is unaffected; `global` is the shared-space
  rect fed to the frame scheduler.

### 2.2 Why a single space is safe

1. The shared space is the union of the outputs' logical rectangles, with the
   primary at the origin. Every damage rect is absolute in that space.
2. The only consumer that renders, the DRM backend, drives one output at
   `(0,0)`. Any rect on another output lies outside every element/surface rect
   it composes, and `damage_region` / `union_region` clip at `x1 <= x0`, so it
   repaints nothing (no wrong-output ghosting).
3. The headless backend only uses the list for metrics; the secondary panel's
   rect does not intersect the primary windows' rects.
4. When multi-output DRM lands, each output must intersect the shared damage
   with its own rectangle after subtracting its layout position — a contained
   change at the `present` boundary, not a scheduler redesign. This is recorded
   as the follow-up rather than pretended to be done.

### 2.3 Tests

- `lib::layer_damage_tests::secondary_output_damage_is_offset_into_the_shared_space`
  — the HiDPI output at x=1920: a top-left panel's `(0,0,1920x32)` output rect
  becomes `(1920,0,1920x32)` global; a dock becomes `(2520,1016,720x64)`;
  primary damage is unchanged.
- `tests/p3_t02_headless.rs` asserts, over the real protocol, that the panel on
  `aether-headless-1` prints
  `output=0,0,1920x32 global=1920,0,1920x32 output_name=aether-headless-1`, i.e.
  the damage lands on the secondary output.

Measured headless markers:

```text
AETHER_COMPOSITOR_LAYER_DAMAGE: namespace=aether-shell-test placement=0,0 local=0,0,1920x32 output=0,0,1920x32 global=1920,0,1920x32 output_name=aether-headless-1
AETHER_COMPOSITOR_LAYER_DAMAGE: namespace=aether-shell-dock placement=600,1016 local=8,8,100x20 output=608,1024,100x20 global=608,1024,100x20 output_name=aether-headless-0
```

## 3. Flake fixed while holding the gate

`damage_scoped_backdrop_does_not_reuse_a_stale_strip` occasionally sampled a
callback-only frame (`damage_rects=0`, `backdrop_union_px=0`) and then failed its
"the backdrop union grew between frames" assertion. The test now ignores
frames with no damage; the scenario's intent (two frames that *carried*
different damage) is unchanged.

## 4. Gates (this host, 2026-11-29)

| Gate | Command | Result |
| --- | --- | --- |
| Lib tests | `LIBRARY_PATH=/opt/homebrew/lib cargo test -p aether-compositor --lib` | **94 passed** (89 + 5: 3 physical-texture/render-size/damage-scale, 2 layer-offset/render-size) |
| Integration tests | `LIBRARY_PATH=/opt/homebrew/lib cargo test -p aether-compositor` | **17 passed** |
| Linux target type-check | `./compositor/scripts/check-linux-target.sh` | `Finished dev profile` |
| Shaders | `./compositor/scripts/check-shaders.sh` | `RESULT: all glass shaders compile` |
| KMS grader | `./compositor/scripts/kms-checklist.sh --selftest` | `SELFTEST: PASSED` (9 cases, +2 HiDPI) |
| Grade full fixture | `./compositor/scripts/kms-checklist.sh --grade compositor/scripts/fixtures/kms-full-tier.log --tier full` | `23 passed, 0 failed, 1 warning` (scale 1 -> HiDPI WARN) |
| Grade minimal fixture | `... --grade .../kms-minimal-tier.log --tier minimal` | `22 passed, 0 failed, 2 warnings` |
| Grade degraded fixture | `... --grade .../kms-degraded-tier.log --tier full` | `21 passed, 0 failed, 3 warnings` |
| Grade HiDPI fixture | `... --grade .../kms-hidpi-tier.log --tier full` | `24 passed, 0 failed, 0 warnings` |

## 5. Hardware-gated (not claimed here)

1. **Scaled panel on the Dell.** Run the DRM backend at 2x and grade it:

   ```bash
   AETHER_COMPOSITOR_OUTPUT_SCALE=2 \
     ./compositor/scripts/kms-checklist.sh --tier full --client 'aether-shell'
   ```

   Confirm `AETHER_COMPOSITOR_OUTPUT ... scale=2 logical=<mode/2>`,
   `AETHER_COMPOSITOR_SURFACE_RENDER ... buffer_scale=2 physical=logical*2`, and
   visually sharp text. The shell must honour `wp_fractional_scale_v1`
   (it already calls `set_buffer_scale(scale)` from `wl_output.scale`).
2. **Backdrop correctness at a scaled output.** At `scale=2`, confirm
   `AETHER_COMPOSITOR_GLASS_SHADER` still reports
   `backdrop_px < backdrop_union_px` and that the wallpaper is not confined to a
   quarter of each frosted surface (the pre-fix symptom).
3. **Second output.** The DRM path still drives one connector; multi-output
   damage only has the headless proof above. When the second connector lands,
   intersect the shared damage per output as in §2.2 item 4.
