# Compositor — layer-surface content never reached the composed frame (2026-11-29)

Follow-up to `compositor-frame-dump-black-screen.md`. The owner captured the
composed DRM frame off the Dell (`docs/2026/11/29/results/frame-dump/`,
image `46267948798`, commit `b8e0d18`): wallpaper pure black, a flat grey
menubar and dock with no logo, menus, icons or clock, 95.7 % of pixels black,
while the same shell rendered headlessly has the wallpaper gradient and full
menu chrome. **This document is the root cause and the fix.**

---

## 1. Root cause: the compositor never handed client buffers to smithay

`WaylandSurfaceRenderElement::from_surface` — the only way this compositor builds
a surface element — is:

```rust
pub fn from_surface<R>(renderer, surface, states, location, alpha, kind) -> Result<Option<Self>, R::Error> {
    let id = Id::from_wayland_resource(surface);
    import_surface(renderer, states)?;                       // needs the surface state
    let Some(data_ref) = states.data_map.get::<RendererSurfaceStateUserData>() else {
        return Ok(None);                                     // ← every surface, every frame
    };
    ...
}
```

`RendererSurfaceStateUserData` is created *only* by
`smithay::backend::renderer::utils::on_commit_buffer_handler`, and that call was
missing from `CompositorHandler::commit` for the whole life of the DRM backend:

```sh
$ grep -rn on_commit_buffer_handler compositor/src   # before this fix
(no matches)
```

So for every mapped surface, on every frame:

1. `collect_layers` / `surface_element` called `from_surface`,
2. `from_surface` found no `RendererSurfaceStateUserData` and returned `Ok(None)`,
3. `layer_element` / `surface_element` returned `None`,
4. **no `DrmRenderElement::Surface` was ever pushed** — not the wallpaper, not the
   menubar, not the dock, not a window, not the cursor.

What *was* drawn is the frost element, which needs no client buffer: a quarter of
the missing-surface area, filled with the tint and rounded corners of
`glass_composite.frag` over a backdrop capture that also had no wallpaper pixels
to blur. That is exactly the dumped image — black field, two rounded grey bars —
and it explains every log line that looked healthy:

| Marker | Why it was green anyway |
| --- | --- |
| `LAYER_SURFACE` / `LAYER_CONFIGURE` | they describe the layer protocol, not rendering |
| `LAYER_DAMAGE` | the commit and its damage were recorded; only the *drawing* was missing |
| `FRAME: damage_px=…` | our own scheduler's damage, independent of element construction |
| `GLASS_SHADER: programs=3` | the shaders compile; they run over an empty or black backdrop |
| `DRM_VBLANK` | frames were composed and flipped — an empty element list flips fine |

Nothing in the log distinguished "mapped" from "drawable". That gap is now
closed by `AETHER_COMPOSITOR_SURFACE_ELEMENT` (§4).

### Why it only surfaced now

The bug is as old as the DRM backend, but until the frame dump existed nobody had
looked at the composed pixels: the frost pass drew plausible panels, so the screen
looked like a dark, unfinished desktop rather than an obviously empty one. The
first field report ("black screen with dark patches") was this bug seen through
the frost strips; after the frost fix of `b8e0d18` the panels became whole, and
the dump showed that everything *behind* them was missing.

---

## 2. The fix

`CompositorHandler::commit` now calls smithay's buffer handler, after this
compositor has read what it needs from the cached state and before the scanout
decision:

```rust
// compositor/src/lib.rs, CompositorHandler::commit
on_commit_buffer_handler::<Self>(surface);
self.update_scanout();
```

Three consequences had to be handled with it:

1. **The handler *takes* the buffer assignment and drains the client damage.**
   So the commit handler now *reads* `SurfaceAttributes::damage` instead of
   `mem::take`-ing it. This also fixes a second, latent bug: with the damage
   consumed by us, smithay's per-surface damage bag never advanced and an element
   reported "no damage" for a content-only commit — those commits would never
   have been repainted.
2. **Buffer release becomes reference counted.** smithay's `Buffer` sends
   `wl_buffer.release` when its last clone drops, so `presented_buffers` now holds
   those handles: keeping the displayed one postpones the release until the frame
   that replaced it was presented, and dropping it *is* the release (and the
   `BUFFER_RELEASED` marker). No buffer is released twice, and the previous
   `buffer.release()` call is gone.
3. **`toplevel_is_opaque`** (P3-T07 direct scanout) reads the attached buffer from
   the renderer surface state now, because `SurfaceAttributes::buffer` is empty
   after the handler ran.

The element list itself is unchanged (same layers, same order, same rects); the
only difference is that each `surface_element(…)` call now returns `Some`.

---

## 3. One image before, one image after (headless, dev host)

New test `tests/p3_t14_layer_content.rs`: one Background-layer surface at (0,0),
64×64 `Xrgb8888` buffer, four solid quadrants (red, green, blue, white), composed
by the headless backend and dumped with `AETHER_COMPOSITOR_DUMP_FRAME`
(`soft_frame` rasterises the element plan on the CPU — no GPU, no device).

Left: **before** (the same binary with the `on_commit_buffer_handler` call
disabled — 100 % black, no colours at all, `SURFACE_ELEMENT` never printed).
Right: **after** (four quadrants at the surface's placement, everything else
untouched black).

| Before | After |
| --- | --- |
| ![before](layer-content/headless-before-crop.png) | ![after](layer-content/headless-after-crop.png) |

Full frames (1920×1080, 4× crop above): `layer-content/headless-before.png`,
`layer-content/headless-after.png`. The test asserts the four quadrant colours at
(16,16), (48,16), (16,48), (48,48), that (200,200) is still black, that the frame
carries ≥ 4 distinct colours, and that
`AETHER_COMPOSITOR_SURFACE_ELEMENT: surface=aether-test-layer` was logged. Run
against the pre-fix binary it fails on the first quadrant (`(0, 0, 0)` where
`(208, 32, 32)` is expected) — that is the reproduced field bug.

Reproduce both images:

```sh
# after (the fix)
AETHER_P3_T14_KEEP=/tmp/after.ppm \
  cargo test -p aether-compositor --test p3_t14_layer_content

# before (any binary without the fix, e.g. an older image)
AETHER_COMPOSITOR_BIN=/path/to/old/aether-compositor AETHER_P3_T14_KEEP=/tmp/before.ppm \
  cargo test -p aether-compositor --test p3_t14_layer_content   # must FAIL
```

---

## 4. The marker, and the grade

`AETHER_COMPOSITOR_SURFACE_ELEMENT: surface=<namespace|window-<id>|cursor> buffer=<WxH> scale=<n> placed=<WxH>`,
printed once per surface, from the DRM element loop (`collect_elements`) and from
the headless frame clock (`report_surface_elements`). It is the missing half of
`LAYER_SURFACE`: *mapped* vs *drawable*.

`kms-checklist.sh` now grades it (item 13): a log that contains
`LAYER_SURFACE`/`XDG_TOPLEVEL` but no `SURFACE_ELEMENT` **fails** with
`mapped surfaces produced no render element — the scanout is black`. `--selftest`
covers it by stripping the marker out of the good fixture (must FAIL), and the
four fixtures carry the marker the current binary really prints.

---

## 5. Verification (this session, dev host)

| Gate | Command | Result |
| --- | --- | --- |
| lib tests | `cargo test -p aether-compositor --lib` | **102 passed** (100 + 2 `soft_frame` tests) |
| integration | `cargo test -p aether-compositor` | **18 passed** (17 + `p3_t14_layer_content`) |
| all, serial | `cargo test -p aether-compositor -- --test-threads=1` | 11 binaries, 0 failed |
| Linux type-check | `./compositor/scripts/check-linux-target.sh` | clean |
| shaders | `./compositor/scripts/check-shaders.sh` | `RESULT: all glass shaders compile` |
| KMS grader | `./compositor/scripts/kms-checklist.sh --selftest` | `SELFTEST: PASSED` (12 cases) |
| fixtures | `--grade` full/minimal/degraded/hidpi | all `CHECKLIST: PASSED` |

The pre-fix binary used for the "before" image is the same tree with only the
`on_commit_buffer_handler` line disabled: the test fails on it (pixels) and passes
on the fixed one, so the pair isolates this change.

---

## 6. What the owner runs on the Dell

```sh
# 1. bounded DRM run that dumps one composed frame (frame 4 as before)
AETHER_COMPOSITOR_DUMP_FRAME=/tmp/unit.ppm \
AETHER_COMPOSITOR_RUN_SECS=20 \
  ./target/debug/aether-compositor >/tmp/unit.log 2>&1
grep -E 'SURFACE_ELEMENT|DUMP_FRAME' /tmp/unit.log
scp dell:/tmp/unit.ppm .

# 2. the graded checklist (window content + markers)
./compositor/scripts/kms-checklist.sh --duration 30 --client 'foot'
```

Accept:

1. `AETHER_COMPOSITOR_SURFACE_ELEMENT` lines for the shell's **background,
   menubar and dock** (three at least; lazy overlays only once opened), each with
   `buffer=1920x1080`, `1920x28`, `720x64`.
2. The PPM is the real desktop: the `#0B1220 → #101725` wallpaper gradient, the
   menubar with its logo/menus/tray/clock, the dock with its five tiles, windows
   where they are. Black may only appear where nothing covers the output.
3. `kms-checklist.sh` reports `surface content composited (…)` and keeps
   `frosted_px < surface_px`, `backdrop_px < backdrop_union_px`, `failures=0`.
4. The other reports from the same boot stay clean
   (`GLASS_SHADER: programs=3`, page flips, `DONE`, no
   `DUMP_FRAME_FAILED`).

Residual risk: client buffers are now released by smithay's reference-counted
`Buffer` (at the frame that replaced them) instead of our manual timer. An
animation-heavy client should show `AETHER_COMPOSITOR_BUFFER_RELEASED` markers in
the same volume as before; if a client stalls on one buffer, that is the place to
look.

---

## 7. Files

- `compositor/src/lib.rs`: `on_commit_buffer_handler` in `commit` (the fix),
  damage read-not-drained, `presented_buffers` holds smithay `Buffer` handles,
  `toplevel_is_opaque` via the renderer surface state,
  `note_surface_element`/`report_surface_elements` (marker), `compose_software`
  (headless dump), module docs.
- `compositor/src/soft_frame.rs` (new): CPU frame canvas for the headless dump
  (`wl_shm` blit, premultiplied alpha, tests).
- `compositor/src/backend/drm.rs`: element loop reports each surface element
  (`glass_layer_surfaces` helper), marker docs.
- `compositor/tests/p3_t14_layer_content.rs` (new): the headless reproduction,
  `AETHER_COMPOSITOR_BIN` / `AETHER_P3_T14_KEEP` hooks for the before/after pair.
- `compositor/scripts/kms-checklist.sh`: item 13 (`SURFACE_ELEMENT`), selftest
  case, fixtures carry the marker.
- `compositor/README.md`: dump on both backends, `SURFACE_ELEMENT` marker, grade.
- `docs/2026/11/29/results/layer-content/`: the four before/after images.
