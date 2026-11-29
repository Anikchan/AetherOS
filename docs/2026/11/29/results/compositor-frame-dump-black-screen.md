# Compositor — one-shot frame dump + the damage-scoped frost element (2026-11-29)

Task: owner-reported field bug on the Dell with the DRM backend — *"a flashy
black screen with dark black patches"*, the desktop not rendering completely —
while every log marker was green (`aether-session` + `aether-shell` active,
`AETHER_COMPOSITOR_GLASS_SHADER: programs=3`, six `LAYER_SURFACE` lines, `FRAME`
markers, page flips, `backdrop_px=1105040 backdrop_union_px=2073600`).

Author: compositor session, 2026-11-29. Territory: `compositor/**` plus this
document.

---

## 1. What was added first: pixel evidence

`cargo test`, the marker log and `kms-checklist.sh` all describe the *plan* of a
frame. None of them shows a pixel, so none of them can tell "the frame was
composed" apart from "the frame is correct". The DRM backend therefore grew a
one-shot PPM dump (diagnostic plumbing, not a feature):

| Variable | Meaning |
| --- | --- |
| `AETHER_COMPOSITOR_DUMP_FRAME=<path>` | enable the dump; write a binary PPM (`P6`) to `<path>` |
| `AETHER_COMPOSITOR_DUMP_FRAME_AFTER=<n>` | frame index to dump, default `2` |

- Implemented in `compositor/src/backend/frame_dump.rs` (encoder, env parsing,
  one-shot state, unit-tested on the dev host) and wired into
  `backend/drm.rs::DrmBackend::present`.
- The pixels come from **the composed scanout buffer of that frame**
  (`PrimaryPlaneElement::Swapchain(..).buffer()` → `AsDmabuf::export` →
  `ImportDma::import_dmabuf` → `ExportMem::copy_texture`, i.e. `glReadPixels`
  into a pixel-pack buffer → `ExportMem::map_texture`). It is *not* a second
  composition of the element list: the pixels a swapchain slot inherits from
  earlier frames are exactly what this bug is about.
- Written **once**, then the backend stops checking. Markers:
  `AETHER_COMPOSITOR_DUMP_FRAME: enabled path=… frame_after=…`,
  `AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path=… frame=… size=WxH bytes=…`,
  `AETHER_COMPOSITOR_DUMP_FRAME_FAILED: <reason>` (reported once, never retried).
- No new dependency (std `File`/`BufWriter`), no allocation and no read-back when
  the variable is unset (`Option<FrameDump>` is `None`; the only cost is one
  `Option::is_none` per presented frame).
- `kms-checklist.sh` grades it: a run that asked for a dump must have written it
  (`DUMP_FRAME_WRITTEN`), otherwise the grade fails; `--selftest` covers both
  directions on synthetic logs.

### Device command (hardware-gated)

```sh
# on the Dell, inside the seat/DRM session
AETHER_COMPOSITOR_DUMP_FRAME=/tmp/aether.ppm aether-compositor
# then, from the dev host
scp dell:/tmp/aether.ppm .
# any image tool can open it: file(1) reports "Netpbm PPM 'P6' image data"
```

A dump taken **after** the shell has mapped its surfaces (`_AFTER=2` is enough
on the reference run: the shell connects between frame 1 and 2) is the one that
shows the bug.

### What the dump can and cannot prove

- Proves: the exact pixels one composed frame contributed to the buffer, and —
  because it reads the slot, not a re-composition — which parts of the output the
  frame left untouched.
- Proves, therefore, whether a dark panel is a *shading* artefact (wrong colours
  inside a written region) or an *unwritten region* (buffer inheritance).
- Cannot prove: what the previously presented slot looked like (one dump, one
  frame). If the dump of frame 1 and frame 2 differ, that is the flicker; the
  dump makes one of the two views reproducible.
- Cannot prove anything about the headless backend: it renders nothing, so the
  dump lives only on the DRM path.

---

## 2. The hypothesis, tested

> *With KMS double buffering, if a frame draws only the damage regions into a
> freshly-rotated buffer, everything outside the damage keeps whatever the new
> buffer contained (black) — which would look exactly like "black with patches"
> and would flicker as buffers alternate.*

The hypothesis is **half right, and right about the wrong element**:

1. **The wallpaper is not damage-scoped.** `backend/drm.rs::collect_elements`
   pushes the Background/Bottom layer surfaces first, unconditionally; the
   shell's background layer surface is anchored to all four edges with size
   `0x0` (`shell/src/layers.rs`), so it resolves to the whole output. The frame
   damage is only ever passed to the *glass* helpers, never used to filter an
   element. Every presented frame therefore starts from a full-output opaque
   wallpaper element. New test:
   `lib.rs::layer_damage_tests::the_background_element_covers_the_output_at_any_damage`
   (a 2 px damage keeps the full-output background element; verified at
   1920×1080, 1280×800 and 2880×1620).
2. **The glass element was damage-scoped.** `glass_gles::GlassPasses::frost`
   returned a `Frost` whose geometry *was* the frame's damage strip (damage +
   blur halo) — the same region the chain computed for cost reasons. The KMS
   damage tracker (`OutputDamageTracker::render_output`, reached through
   `DrmCompositor::render_frame`) adds **buffer-age replay** on top of a frame's
   own element damage: when the slot it draws into needs more than this frame
   changed, it repaints everything else in full — but it repaints each element
   only inside that element's geometry. A strip-sized frost element therefore
   left the rest of every glass panel unwritten in that slot. Panels are drawn
   by the shell with `surface.with-alpha(0.82…0.98)` (transparent outside the
   panel), so an unwritten area shows the near-black wallpaper — dark panels on
   a dark desktop.

### Evidence in the captured device log

`docs/2026/11/29/results/deploy-20261129T060612Z/compositor.log` (softpipe,
1920×1080 eDP-1, six shell layer surfaces):

| frame | our `damage_px` | `frosted` | `frost_px` | `surface_px` | what it means |
| --- | --- | --- | --- | --- | --- |
| 1 | 2073600 | 0 | 0 | 0 | shell not mapped yet: the slot holds only the clear colour |
| 2 | 2073600 | 5 | 1105040 | 1105040 | shell appears: whole-screen repaint, every panel fully frosted |
| 3 | **2** | 2 | **3773** | 99840 | the *other* slot; the tracker replays frame 2's whole-screen damage, but the frost covers 3.8 % of the panels |
| 4 | 2 | 2 | 3773 | 99840 | back to the good slot |

Frame 3 is the bug in numbers: the KMS tracker had to repaint the entire output
of that slot (it held frame 1, i.e. black), and every element was repainted in
full **except the frost**, which covered `3773` of the `99840` px its panels
needs. Those panels stayed dark from then on (later frames only repaint strips),
while the other slot was correct — alternating between the two is the flicker.

Note the markers never disagree with this: `FRAME` says `damage_px=2` because
that is what *our* tracker saw; nothing reports what the *KMS* tracker decided to
repaint. That gap is why the dump exists.

---

## 3. The fix

`glass_gles`: the frost element is now a **complete panel image**, independent of
the frame damage:

- Each frosted `wl_surface` owns one full-surface RGBA texture
  (`GlassPasses::frost_image`, `HashMap<ObjectId, FrostImage>`), allocated on
  first use and on resize. A new/resized image forces a whole-panel write before
  it can reach the screen (`FrostImage::needs_full`).
- The chain still runs over the **strip only** (`frost_region` /
  `frost_region_scaled`, unchanged): a 2 px cursor blink still costs a
  strip-sized blur. The strip is then blitted into the panel image
  (`blit_strip`), and the strip texture returns to the scratch pool immediately
  (the element references the image, not the strip).
- The element covers the whole surface
  (`glass_shader::panel_region_scaled`), so `OutputDamageTracker` can repaint all
  of it whenever the buffer-age replay asks — with a *complete* image. In steady
  state the tracker clips the draw to the damage as before, so nothing extra is
  drawn.
- `sweep()` drops the images of surfaces that stopped frosting, alongside their
  ids (no growth for closed windows).
- Degraded / tint path: identical flow — `degraded_stages` writes the strip, the
  strip is blitted into the panel image, the element covers the panel, and a
  fresh image is always written whole. The tint path can never leave texels
  unwritten that the element then draws.
- Counters keep their meaning: `frosted_px` is the strip the chain rewrote,
  `surface_px` the whole surface, so the damage-scoped-cost grades
  (`frosted_px < surface_px`) still hold.

Cost: one extra blit of the damaged strip per frosted surface per frame, plus one
full-surface texture per frosted surface (menubar 1920×28 ≈ 215 KB, dock 720×64 ≈
184 KB, a maximised 1080p window ≈ 8.3 MB). The blur work is unchanged.

---

## 4. Verification (this session, dev host)

| Gate | Command | Result |
| --- | --- | --- |
| lib tests | `cargo test -p aether-compositor --lib` | **100 passed**, 0 failed (94 before + 4 `frame_dump` encoder tests + 1 glass scope test + 1 background coverage test) |
| integration | `cargo test -p aether-compositor` | **17 passed**, 0 failed |
| Linux type-check | `./compositor/scripts/check-linux-target.sh` | clean (`Finished`, no warnings) |
| shaders | `./compositor/scripts/check-shaders.sh` | `RESULT: all glass shaders compile` |
| KMS grader | `./compositor/scripts/kms-checklist.sh --selftest` | `SELFTEST: PASSED` (11 cases, including the two new frame-dump cases) |
| fixtures | `kms-checklist.sh --grade <fixture>` | full 23/0/1, minimal 22/0/2, degraded 21/0/3, hidpi 24/0/0 — all `CHECKLIST: PASSED` |

New host-side tests that pin the fix:

- `glass_shader::tests::a_two_pixel_damage_still_yields_a_whole_panel_element` —
  a 2 px damage keeps the chain scope a strip, while the element covers the whole
  panel, at 1×, 1.5× and 2×; the strip is inside the panel rect.
- `layer_damage_tests::the_background_element_covers_the_output_at_any_damage` —
  the shell's background layer surface resolves to the full output at every
  output size, so a 2 px frame still starts from a full-output wallpaper element.
- `backend::frame_dump::tests` — the PPM encoder writes `P6`, drops alpha, flips
  the GL bottom-up rows, and rejects short buffers and empty sizes.

Known flake (pre-existing, not caused by this change): running the whole crate's
tests with the default parallel test threads can starve
`p3_t05_t06_effects_frames::damage_scoped_backdrop_does_not_reuse_a_stale_strip`
(it waits 8 s for two presented three-window frames). It passes standalone, with
`--test-threads=1`, and in the last full parallel run. The dev-host binary is
untouched by this task (the only `lib.rs` change is inside `#[cfg(test)]`, and
`glass_gles` does not compile on macOS at all).

---

## 5. What the device run must show (hardware-gated)

```sh
# 1. build and boot the new image, then a bounded DRM run with the dump
AETHER_COMPOSITOR_DUMP_FRAME=/tmp/aether.ppm \
AETHER_COMPOSITOR_RUN_SECS=20 \
  ./target/debug/aether-compositor >/tmp/aether.log 2>&1
grep -E 'DUMP_FRAME' /tmp/aether.log          # enabled + WRITTEN (not FAILED)
scp dell:/tmp/aether.ppm .                    # inspect the PNG/PPM viewer of choice

# 2. the graded checklist, with a window on screen
./compositor/scripts/kms-checklist.sh --duration 30 --client 'foot'
```

Accept:

1. `AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path=/tmp/aether.ppm frame=… size=WxH
   bytes=…` and no `DUMP_FRAME_FAILED`.
2. The PPM is a **complete desktop**: the wallpaper everywhere, the menubar/dock
   frosted over it, no black rectangles, no half-written panel. (Before this fix
   the same frame showed dark panels wherever the slot's frost had never been
   painted.)
3. No flicker between two alternating looks of the same desktop: interrupting a
   VT switch / forcing a `reset_buffers` must repaint whole panels, not strips.
4. `kms-checklist.sh` still passes and the per-frame marker still shows
   damage-scoped cost: `frost_px` well below `surface_px`,
   `backdrop_px < backdrop_union_px`, `failures=0`.

Residual risk to watch on the device: the dump's read-back imports the scanout
dmabuf and asks GL to attach it as a framebuffer source. On the current softpipe
image (linear buffers) this is expected to work; if it does not, the log says
`AETHER_COMPOSITOR_DUMP_FRAME_FAILED: read scanout buffer: …` and the fix is in
that message, not in the composition.

---

## 6. Files

- `compositor/src/backend/frame_dump.rs` (new): env parsing, one-shot PPM dump,
  PPM encoder + tests.
- `compositor/src/backend/mod.rs`: exports `frame_dump` (host-compiled so the
  encoder is unit-tested everywhere).
- `compositor/src/backend/drm.rs`: `DrmBackend::dump`, `read_scanout`
  (`glReadPixels` via `ExportMem`), the dump call in `present`, module/env/marker
  docs, `push_frost` passes the surface identity to the glass pass.
- `compositor/src/backend/glass_gles.rs`: per-surface panel image
  (`FrostImage`, `frost_image`, `blit_strip`), whole-panel element geometry, the
  strip blitted instead of being returned as the element, `sweep` drops stale
  images, module docs.
- `compositor/src/glass_shader.rs`: `panel_region_scaled` + the 2 px test.
- `compositor/src/lib.rs`: the background-coverage test.
- `compositor/scripts/kms-checklist.sh`: graded `DUMP_FRAME_WRITTEN` item and two
  selftest cases.
- `compositor/README.md`: the diagnostic dump, the element-vs-chain scope, the
  on-device dump step in the residual checklist.
