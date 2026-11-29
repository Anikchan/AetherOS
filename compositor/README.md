# `aether-compositor`

Smithay-based Wayland compositor for AetherOS (roadmap P3). Two output backends
share one window-system/render state:

| Backend | What it does | Where it runs |
|---|---|---|
| `headless` | Two synthetic `wl_output`s (1920×1080 @ scale 1, 2880×1800 @ scale 1.5), no rendering, no input (a seat exists only for test key injection, see below) | macOS dev host, CI runners, any run without a GPU |
| `drm` | DRM/KMS page flips on the primary plane via GBM + EGL/GLES, libinput on a libseat udev seat | the target machine (Intel/AMD GPU), needs `--features drm` |

## Backend selection

`AETHER_COMPOSITOR_BACKEND` = `headless` | `drm` | `kms` | `auto` (default
`auto`). Rules (`src/backend/mod.rs::select_backend`):

1. `headless` always wins.
2. `drm`/`kms` requests KMS even if no device node was found — the backend then
   fails with a diagnosable error instead of showing a black headless desktop.
3. `auto`/unset picks DRM when `/dev/dri/card*` exists, headless otherwise.
4. An unknown value falls back to headless and is reported on stderr.
5. DRM is only selectable when the binary was built with `--features drm`.

The chosen backend is printed first as `AETHER_COMPOSITOR_BACKEND: <kind>`.

## Run

Headless (CI, dev host, tests):

```sh
cargo run -p aether-compositor
# or force it on a machine that has a GPU
AETHER_COMPOSITOR_BACKEND=headless cargo run -p aether-compositor
```

Hardware (the Dell, or any Linux box with a DRM device and a seat):

```sh
cargo build -p aether-compositor --features drm
AETHER_COMPOSITOR_BACKEND=drm ./target/debug/aether-compositor
```

Requirements for the DRM backend:

- `libseat` (`seatd`, or systemd-logind on a TTY — no root needed when seatd or
  logind grants the seat),
- `libgbm`, `libdrm`, `libinput`, `libudev` (runtime),
- the `drm` cargo feature (above),
- a DRM device on the session's seat (`/dev/dri/card*`) and a connected display.

### Type-checking the DRM backend from the macOS dev host

The backend is Linux-only, so on macOS it is not compiled into the default
build. To prove it still compiles for the device target:

```sh
./compositor/scripts/check-linux-target.sh
# = cargo check -p aether-compositor --target x86_64-unknown-linux-gnu --features drm
```

The script puts the rustup toolchain on `PATH` (the Homebrew `rustc` has no
Linux std) and points `PKG_CONFIG_LIBDIR` at `compositor/pc-stubs/`, which holds
stub `.pc` files for the two crates whose build scripts probe pkg-config
(`libudev-sys`, `libseat-sys`). `cargo check` does not link, so no Linux
sysroot or native library is needed and the stub never affects a real Linux
build.

## What the DRM backend wires into the existing state

- **Frame scheduling** (`scheduling::FrameScheduler`): `begin_frame()` takes the
  due frame and its damage; the KMS render uses it as its pacing signal, so an
  idle desktop submits no work. Frame callbacks are answered from
  `complete_frame()` only after the page flip (`DrmDevice` VBlank →
  `frame_submitted`), so clients throttle to real presentation.
- **Direct scanout** (`scanout::DirectScanout`): a single opaque full-screen
  window with no Top/Overlay layer surface is submitted as one element, letting
  `DrmCompositor` flip the client buffer on the primary plane (`passes=0`,
  `AETHER_COMPOSITOR_SCANOUT_FRAME`).
- **Effects** (`glass::GlassPipeline` + `glass_shader` + `backend::glass_gles`):
  the tier resolves to a GLES program chain that runs on the KMS renderer —
  dual-Kawase blur, tint, edge refraction, edge highlight, corner mask and the
  Minimal-tier solid fallback. See "Glass shader passes (P3-T05)" below.
- **Window management** (`wm`, `P3-T04`) and layer shell: toplevels are drawn at
  their managed rect, layer surfaces on their anchored edge
  (`backend::layer_location`), shell chrome above windows, cursor on top.
- **Input** (`P3-T09`, `P3-T13`): libinput keyboard/pointer events feed the
  `wl_seat` created by the backend; pointer motion does hit-testing (Top/Overlay
  layer surfaces first, then windows, topmost first) and forwards
  `wl_pointer.enter/motion/button` with **surface-local** coordinates, so dock and
  panel clicks work. A click moves keyboard focus to the clicked surface, except
  on a layer surface with `keyboard_interactivity = none` (a dock or the menu
  bar): clicking chrome never stops the focused window from receiving keys.
  Every forwarded event is logged (see the marker table). The client cursor
  surface is drawn as a software cursor.
- **Frame callbacks and buffer release** (`P3-T13`): `wl_surface.frame`
  callbacks are answered after presentation (headless: on the frame tick, DRM:
  after the page flip). A client that is waiting for a callback has no damage
  pending, so the compositor presents an *empty* frame at the frame cadence to
  hand the callback back — otherwise a self-pacing client would stall forever.
  The previous `wl_buffer` of a surface is released (`wl_buffer.release`) once a
  newer buffer replaced it, which is what makes double buffering possible.
- **Layer-surface keyboard focus**: `zwlr_layer_shell_v1` can ask for the
  keyboard, but smithay never assigns focus for layer surfaces, so the
  compositor does it on the first commit that maps the surface:
  `exclusive` takes the keyboard unconditionally (launcher overlay), `on_demand`
  only when nothing else holds it (an always-mapped panel must never steal
  typing from a focused window), and `none` never takes it. Focus changes are
  logged with the interactivity and namespace (see the marker list).

## Test-only: headless input injection

The headless backend has no input device, so neither a key nor a click can reach
a client's `wl_keyboard` / `wl_pointer` there — which is exactly the path the
shell's keyboard and dock handling needs to be proven against. For tests only:

```sh
AETHER_COMPOSITOR_BACKEND=headless \
AETHER_COMPOSITOR_INJECT_KEYS=15,28,57 \
AETHER_COMPOSITOR_INJECT_POINTER="x=600,y=1050,button=1" \
  ./target/debug/aether-compositor
```

`AETHER_COMPOSITOR_INJECT_KEYS` is a comma-separated list of **evdev** keycodes.
When either variable is set the headless backend:

1. creates a `wl_seat` with a keyboard and a pointer (there is no device to do it
   otherwise) and logs `AETHER_COMPOSITOR_SEAT: name=seat-0 keyboard=true
   pointer=true`, then `AETHER_COMPOSITOR_KEY_INJECTION: backend=headless
   keys=<n> evdev=<list>`;
2. replays the keycodes one per frame interval into whatever surface currently
   holds keyboard focus, as a press+release pair, logging
   `AETHER_COMPOSITOR_KEY_INJECTED: evdev=<n> focus=<surface|none>`;
3. optionally injects one pointer action first, from
   `AETHER_COMPOSITOR_INJECT_POINTER="x=600,y=1050,button=1"` (output logical
   coordinates, `button` is an evdev button code and optional): a motion to that
   point plus a press/release when `button` is given, forwarded as normal
   `wl_pointer` events to the surface under the point and logged as
   `AETHER_COMPOSITOR_POINTER: surface=<label> x=<x> y=<y> event=enter|motion|button`.
   The click is injected before the keys, because a click can move keyboard focus.

   ```
   AETHER_COMPOSITOR_POINTER_INJECTION: backend=headless x=600 y=1050 button=1
   AETHER_COMPOSITOR_POINTER: surface=aether-shell-dock x=0 y=34 event=enter
   AETHER_COMPOSITOR_POINTER: surface=aether-shell-dock x=0 y=34 event=button
   ```

   `x` and `y` are required; a missing or unparsable `button` is a hover only
   when the field is absent, and a broken value disables the pointer injection
   instead of silently turning a click into a hover.

`wl_keyboard.key` carries the evdev code (the xkb keycode minus 8), so a client
that wants an XKB keysym adds 8 — the value the variable lists is the value the
client sees. `wl_pointer` positions are surface-local, computed from the surface's
placement (`x=600` on a dock at `(600,1016)` arrives as `surface_x=0`). Nothing is
consumed until a client surface has mapped, so the actions are not spent before
the seat has a target.

This is **test plumbing, not a feature**: the DRM backend ignores the variable,
the image never sets it, and an unset variable leaves the headless backend
exactly as before (no `wl_seat` global at all). Acceptance:
`tests/p3_t12_seat_focus.rs` (exclusive layer focus, `on_demand` and `none` never
taking focus, and the injected key arriving on the client's `wl_keyboard`) and
`tests/p3_t13_frames_pointer.rs` (frame callback without damage, `wl_buffer.release`
for the replaced buffer, and the injected click arriving on the dock's
`wl_pointer` with surface-local coordinates).

## Glass shader passes (P3-T05)

`glass::GlassPipeline` resolves a tier into an `EffectPlan` (pass kinds, damaged
pixels, modelled cost). `glass_shader` turns that plan into the concrete program
sequence and uniform values, and `backend/glass_gles` runs it on the GLES
renderer that drives the KMS primary plane. The split keeps the mapping pure and
unit-tested on any host, while only the `drm` feature compiles the GL code.

| Tier | Blur chain | Composite | Tint | Edge |
|---|---|---|---|---|
| Full | 5 down + 5 up, full resolution, radius 24 px | saturation 1.2, refraction band 24 px, 1 px rim | 18 % white/black | 40 % (+20 % on the top edge) |
| Reduced | 4 down + 4 up, half resolution, radius 16 px | saturation 1.1, no refraction | same | 30 % |
| Minimal | none | `fill` mode, no backdrop sample | solid 92 % panel | 20 % |

Shader sources (`src/shaders/`, compiled by `GlesRenderer::compile_custom_texture_shader`):

| File | Program | Uniforms |
|---|---|---|
| `glass_downsample.frag` | dual-Kawase down (5-tap) | `sample_step` |
| `glass_upsample.frag` | dual-Kawase up (8-tap tent) | `sample_step` |
| `glass_composite.frag` | saturation + tint + refraction + rim + corner mask + Minimal fill | `saturation`, `tint`, `edge`, `surface`, `region`, `refraction`, `fill` |

Per frame the backend:

1. renders the Background/Bottom layer surfaces (wallpaper) into one offscreen
   backdrop texture covering the union of the glass surfaces, but rasterises
   only the **damage-scoped strips** of that union (see below), not all of it;
2. runs the blur chain per surface over that surface's **damage-scoped region**
   (the frame damage clipped to the surface, grown by a blur halo), not the
   whole surface;
3. composites saturation/tint/edge/refraction into a **strip** of the surface's
   full-panel frost image and pushes the whole image as a
   `DrmRenderElement::Frost` element *under* the surface's own content;
4. draws shell chrome (Top/Overlay layer surfaces) and windows through the same
   path, so a translucent client buffer shows the frosted backdrop.

Failure policy: compilation is decided **per program**, not all-or-nothing
(2026-11-29). `glass_shader::glass_support` maps the three compile results onto
a support tier: no composite → no glass pass at all; blur programs missing but
the composite present → the **composite-only tier**, which draws the same fused
pass the Minimal tier draws (solid tint, rim highlight, rounded-corner mask) and
captures no backdrop. The backend reports that once, at start-up, as
`AETHER_COMPOSITOR_GLASS_DEGRADED: reason=<blur-shaders-unavailable|composite-shader-unavailable>
tier=<tint-only|none>`, plus `degraded=true` on the program marker and
`blur=none-degraded` on the per-frame marker. A shader that does not compile
therefore costs the blur, not the material, and never takes the desktop down. A
runtime pass failure still composes that surface plainly and is counted in
`AETHER_COMPOSITOR_GLASS_STATS`.

Damage scope: every frame lands in a different KMS swapchain slot, so a
whole-surface frost *blur* would repaint the entire window each frame.
`glass_shader::frost_region` therefore resolves the strip the chain rewrites —
the damage clipped to the surface plus `halo_px` (blur radius + refraction band)
on every side so the blur never samples a clamped strip edge. When the grown
region covers half the surface (`FULL_FROST_RATIO`) the whole surface is
recomputed in one pass, which is cheaper than scoping it.

What reaches the screen is **not** that strip (2026-11-29 fix). Each frosted
`wl_surface` owns one full-surface image texture
(`GlassPasses::frost_image`), the strip is blitted into it, and the frost
element covers the **whole panel** (`glass_shader::panel_region_scaled`). The
reason is the buffer-age damage above: on a freshly rotated slot, after a VT
switch, or when `DrmCompositor` replays an older frame's damage, the slot needs
a repaint far larger than this frame's own damage. With a strip-sized element the
rest of the panel kept whatever the slot held — black on the device — while every
marker reported a composed frame. The element keeps one stable `Id` per
`wl_surface` so the tracker diffs instances between frames instead of treating
every frost as a brand-new element.

The **backdrop capture is scoped the same way** (`backdrop_regions`): one region
per frosted surface — the exact rect the chain samples, moved to output pixels —
so a 320×100 strip costs a strip-sized clear plus wallpaper draw instead of the
whole union of the glass surfaces (746 496 px for one 1152×648 window at Full
tier). Nothing outside those strips is sampled, so the texture can keep the
union extent between frames and never be reallocated when a window moves; the
untouched texels simply hold an older wallpaper frame. An empty damage list
(first map, VT switch, resize) still captures the whole union.

Evidence: `AETHER_COMPOSITOR_FRAME: … damage_px=… frost_px=… backdrop_px=…
backdrop_union_px=…` (both backends), `AETHER_COMPOSITOR_GLASS_SHADER: …
frost_px=… surface_px=… backdrop_px=… backdrop_union_px=…` (DRM) and
`AETHER_COMPOSITOR_GLASS_STATS` (accumulated `frosted_px`/`surface_px` and
`backdrop_px`/`backdrop_union_px`). Headless acceptance:
`tests/p3_t05_t06_effects_frames.rs` (three 1152×648 windows with a 320×100
damage strip each → `frost_px` ≈ 7 % of `covered_px`, `backdrop_px` ≈ 22 % of
`backdrop_union_px`, and exactly `damage_px × 3` at the Minimal tier, which has
no halo and captures no backdrop at all). The completeness side is pinned
host-side where it can be: `glass_shader`'s
`a_two_pixel_damage_still_yields_a_whole_panel_element` (a 2 px damage keeps the
chain strip, but the element covers the whole panel) and `lib.rs`'s
`the_background_element_covers_the_output_at_any_damage` (a 2 px frame still
starts from a full-output wallpaper element).

### Checking the shaders without a GPU

```sh
./compositor/scripts/check-shaders.sh
```

Compiles and links all three fragment stages against the smithay texture vertex
stage, **for every variant the renderer builds** (normal, `NO_ALPHA`,
`EXTERNAL`, and the `DEBUG_FLAGS` debug copies, with the define marker expanded
exactly like smithay's `str::replace`). On macOS it uses the system OpenGL
framework (desktop GLSL 1.20 with the ES-only `precision` qualifiers stripped);
on Linux it uses `glslangValidator` when installed. This proves syntax,
declarations, types and the variant expansion, not driver behaviour.

The variant expansion is the part that matters: on 2026-11-29 every glass
program failed to compile on the device (`ShaderCompileError`, flat panels)
because the marker token was also mentioned in the shader's prose comments, so
the renderer injected `#define` lines into the middle of those comments. The old
check compiled the *unexpanded* source and stayed green; it now expands all
variants, and `glass_shader::define_marker_is_the_only_mention_of_the_token`
pins the invariant in `cargo test`. See
`docs/2026/11/29/results/compositor-glass-degraded.md`.

## Marker reference (DRM additions)

```
AETHER_COMPOSITOR_BACKEND: headless|drm
AETHER_COMPOSITOR_DRM_SESSION: seat=<name> backend=libseat
AETHER_COMPOSITOR_DRM_DEVICE_LIST: count=<n>
AETHER_COMPOSITOR_DRM_PRIMARY_GPU: path=/dev/dri/card0
AETHER_COMPOSITOR_DRM_DEVICE: path=… atomic=true cursor=64x64
AETHER_COMPOSITOR_DRM_CONNECTOR: name=eDP-1 mode=1920x1080@60000mhz crtc=…
AETHER_COMPOSITOR_DRM_RENDERER: backend=gles render_formats=<n>
AETHER_COMPOSITOR_GLASS_SHADER: programs=3 backend=gles shaders=kawase-down,kawase-up,glass-composite
AETHER_COMPOSITOR_GLASS_SHADER: programs=1 backend=gles shaders=glass-composite degraded=true tier=tint-only   (a degraded context)
AETHER_COMPOSITOR_GLASS_DEGRADED: reason=blur-shaders-unavailable|composite-shader-unavailable tier=tint-only|none   (once, at start-up)
AETHER_COMPOSITOR_GLASS_SHADERLOG: program=… variant=… log=…   (only when a program fails: the driver's glGetShaderInfoLog)
AETHER_COMPOSITOR_GLASS_SHADER: tier=… blur=dual-kawase|none|none-degraded frosted=<n> frosted_total=<n> damage_px=<n> frost_px=<n> surface_px=<n> backdrop=<WxH>|none backdrop_px=<n> backdrop_union_px=<n>
AETHER_COMPOSITOR_GLASS_STATS: surfaces=… passes=… textures=… failures=… frosted_px=… surface_px=… backdrop_px=… backdrop_union_px=…
AETHER_COMPOSITOR_DRM_OUTPUT: connector=eDP-1 mode=1920x1080 refresh_mhz=60000
AETHER_COMPOSITOR_DRM_VBLANK: n=<frame> time_ms=<t> total=<n>
AETHER_COMPOSITOR_DRM_SESSION_EVENT: state=paused|active
AETHER_COMPOSITOR_DRM_HOTPLUG: added|removed|changed id=<dev_t>
AETHER_COMPOSITOR_DRM_STATS: frames_queued=… vblanks=… direct_frames=…
AETHER_COMPOSITOR_SEAT: name=seat-0 keyboard=true pointer=true
AETHER_COMPOSITOR_SEAT_FOCUS: surface=yes|none
AETHER_COMPOSITOR_SEAT_FOCUS: surface=exclusive|on_demand layer=<namespace>
AETHER_COMPOSITOR_KEY_INJECTION: backend=headless keys=<n> evdev=<list>   (test-only)
AETHER_COMPOSITOR_KEY_INJECTED: evdev=<n> focus=surface|none              (test-only)
AETHER_COMPOSITOR_POINTER_INJECTION: backend=headless x=<n> y=<n> button=<n>|none  (test-only)
AETHER_COMPOSITOR_POINTER: surface=<namespace|window-<id>> x=<n> y=<n> event=enter|motion|button
AETHER_COMPOSITOR_BUFFER_RELEASED: surface=<id>
AETHER_COMPOSITOR_FRAME_STATS: frames=… … buffers_released=<n>
AETHER_COMPOSITOR_INPUT: backend=libinput seat=<name>
AETHER_COMPOSITOR_INPUT_KEY / _INPUT_BUTTON: …
AETHER_COMPOSITOR_SURFACE_ELEMENT: surface=<namespace|window-<id>|cursor> buffer=<WxH> scale=<n> placed=<WxH>   (once per surface, both backends)
AETHER_COMPOSITOR_DUMP_FRAME: enabled path=<path> frame_after=<n>                                  (only when AETHER_COMPOSITOR_DUMP_FRAME is set)
AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path=<path> frame=<n> size=<WxH> bytes=<n>                   (the PPM, once)
AETHER_COMPOSITOR_DUMP_FRAME_FAILED: <reason>                                                      (once; the dump is not retried)
```

## Diagnostic frame dump (pixel evidence, both backends)

`cargo test`, the marker log and the KMS checklist all describe the *plan* of a
frame. They cannot show the *pixels*. On 2026-11-29 every marker was green
(`GLASS_SHADER: programs=3`, six `LAYER_SURFACE` lines, `FRAME` markers, page
flips) while the panel showed a dark desktop, and the pixels that finally proved
it — no surface content at all — came from this dump:

```sh
# on the device: the real scanout buffer, read back with glReadPixels
AETHER_COMPOSITOR_DUMP_FRAME=/tmp/aether.ppm aether-compositor
scp dell:/tmp/aether.ppm .        # then open it: a plain P6 PPM

# on the dev host: the same element plan, rasterised on the CPU (no GPU needed)
AETHER_COMPOSITOR_DUMP_FRAME=/tmp/headless.ppm \
  AETHER_COMPOSITOR_BACKEND=headless aether-compositor
```

- `AETHER_COMPOSITOR_DUMP_FRAME=<path>` enables the dump.
- `AETHER_COMPOSITOR_DUMP_FRAME_AFTER=<n>` picks the frame: the first frame
  whose index is `>= n` (default `2`, i.e. past the modeset/setup frames).
- The dump happens **once** and then stops: `AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN`
  names the file, its frame, its size and its byte count. A failure is reported
  once as `AETHER_COMPOSITOR_DUMP_FRAME_FAILED` and is not retried.
- **DRM**: it reads the *composed scanout buffer* the frame was rendered into
  (`ExportMem::copy_texture`, i.e. `glReadPixels`), not a fresh re-composition of
  the element list: the pixels a slot inherits from earlier frames are exactly
  what a "markers green, screen wrong" report needs to see.
- **Headless**: there is no GPU, so `soft_frame` rasterises the same element plan
  (background/bottom layers, windows, top/overlay layers) on the CPU from the
  clients' `wl_shm` buffers. It is a picture of the plan, not a reference
  rasteriser: no cursor, no glass passes, nearest sample, `Argb8888`/`Xrgb8888`
  only. `tests/p3_t14_layer_content.rs` uses it to assert that a layer surface's
  four quadrants reach the composed frame — no device involved.
- Unset = zero cost: no allocation, no read-back, no per-frame branch beyond one
  `Option::is_none`.

This is diagnostic plumbing, not a feature: there is no screenshot protocol, no
frame history and no CLI. See
`docs/2026/11/29/results/compositor-frame-dump-black-screen.md` and
`docs/2026/11/29/results/compositor-layer-content.md`.

## Hardware-gated residual (not claimed by the test suite)

`cargo test -p aether-compositor` never starts the DRM backend. It checks the
selection logic, the layer placement maths and that the real binary boots the
headless backend and reports its choice (`tests/p3_t09_backend_selection.rs`).
Still to be validated on the Dell:

1. EGL/GLES context creation on the Intel i915 driver and the first modeset.
2. Real page flips and `AETHER_COMPOSITOR_DRM_VBLANK` cadence at the panel's
   refresh rate (60 Hz) with three glass windows (P3-T05 acceptance).
3. Direct scanout actually landing on the primary plane (P3-T07 with KMS).
4. libinput keyboard/pointer (incl. touchpad, P2-T05) and the software cursor.
5. Session pause/resume (VT switch) and its full-output repaint.
6. Second KMS output / hotplug reconfiguration (headless already proves the
   two-output layout; the DRM path currently drives one connector).
7. HiDPI on KMS: `AETHER_COMPOSITOR_OUTPUT_SCALE=2` advertises a fractional scale
   and the render path draws layer/toplevel buffers at `buffer_scale` (the
   backdrop capture now rasterises the wallpaper at the output scale too).
   Verify `AETHER_COMPOSITOR_OUTPUT ... scale=2 logical=…`, a
   `AETHER_COMPOSITOR_SURFACE_RENDER ... physical=logical*scale` marker and sharp
   text. The layout maths and the physical render-size/damage conversions are
   covered by `cargo test` at 1.5x and 2x.
8. The glass shader chain on the real GPU: shader compilation through the i915
   driver, the dual-Kawase chain's visual result (blur radius, tint, rim
   highlight on the top edge, refraction band at Full tier), and the 60 fps
   budget with three windows (`AETHER_COMPOSITOR_GLASS_SHADER`).
   `./compositor/scripts/check-shaders.sh` proves the sources compile in every
   variant, but not driver behaviour.
   **2026-11-29:** the softpipe image failed to compile all three programs
   (`ShaderCompileError`, every panel flat). Root cause and fix:
   `docs/2026/11/29/results/compositor-glass-degraded.md`. Verify on the next
   boot that the marker reads `programs=3` and that no
   `AETHER_COMPOSITOR_GLASS_DEGRADED` line is present; if the effect still
   degrades, the `AETHER_COMPOSITOR_GLASS_SHADERLOG` line now carries the
   driver's own GLSL log:
   ```sh
   grep -E 'GLASS_SHADER: programs=|GLASS_DEGRADED|GLASS_SHADERLOG' /var/log/aether/compositor.log
   ```
9. Damage-scoped frost on the real swapchain: `frosted_px` must stay well below
   `surface_px` across a run (`AETHER_COMPOSITOR_GLASS_STATS`) and no strip may
   show a stale or torn frost after a window drag. The chain's *cost* is
   damage-scoped; the element that reaches the screen is the whole panel
   (2026-11-29), so a panel must never show untouched black outside a strip.
10. Damage-scoped backdrop capture on the real wallpaper: `backdrop_px` must stay
    well below `backdrop_union_px` across a run, and a scrolling wallpaper or a
    window dragged over a wallpaper animation must not show a stale strip
    (the capture rects come from the same function as the frost rects, so this
    is a visual check, not a marker check).
11. Pixel evidence: dump one composed frame and look at it, not only at the
    markers —
    ```sh
    AETHER_COMPOSITOR_DUMP_FRAME=/tmp/aether.ppm aether-compositor   # on the Dell
    scp dell:/tmp/aether.ppm .                                       # then inspect
    ```
    The PPM must be a complete desktop: wallpaper everywhere, frosted chrome
    with no black panels. `AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN` names the frame
    and size; a missing PPM after `DUMP_FRAME: enabled` fails the checklist
    grade.

### On-device checklist (the Dell)

```sh
./compositor/scripts/kms-checklist.sh            # build + 15 s Full, 6 s Minimal
./compositor/scripts/kms-checklist.sh --duration 60 --client 'foot'   # with a window
./compositor/scripts/kms-checklist.sh --grade kms-checklist-*/primary-full.log
./compositor/scripts/kms-checklist.sh --selftest  # score the fixtures, no device
```

The script sets `AETHER_COMPOSITOR_BACKEND=drm`, bounds the run with
`AETHER_COMPOSITOR_RUN_SECS` so the compositor prints its exit markers (the
headless backend honours the same variable), writes `compositor.log`/`.err` per
run, and grades: EGL/GLES context, modeset, page flips, libinput input, seat,
glass programs, effect tier + blur, `failures=0`, damage-scoped frost
(`frosted_px < surface_px`), damage-scoped backdrop capture (`backdrop_px <
backdrop_union_px`), layer-surface damage placement, `wl_buffer.release`
(double buffering), pointer forwarding (`AETHER_COMPOSITOR_POINTER` shape),
frame stats (including `buffers_released=`), surface content
(`SURFACE_ELEMENT`: every mapped toplevel/layer surface must have produced a
render element — a log with `LAYER_SURFACE` lines and no element is the
2026-11-29 black scanout and fails the grade) and clean shutdown. When a run
requests a frame dump (`AETHER_COMPOSITOR_DUMP_FRAME`), the PPM must have been
written (`DUMP_FRAME_WRITTEN`); a requested dump with no file fails the grade.
Exit code 0 = all checks passed (keypress-dependent input checks are warnings,
never passes). `--grade` re-scores a captured log on any host; `--selftest`
scores `scripts/fixtures/*.log` (one good Full, one good Minimal, one broken, one
whole-union capture, one missing frame dump, one log whose surfaces never became
render elements) so the grader itself is verifiable without hardware.
