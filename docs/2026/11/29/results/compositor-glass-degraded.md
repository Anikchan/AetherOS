# Glass effect on the real GPU: root cause of the shader compile failure, and degradation instead of disappearance (D6 evidence)

- Date: 2026-11-29
- Session: glass degradation (DRM/softpipe follow-up to `P3-T05`)
- Territory: `compositor/**`, `docs/2026/11/29/results/compositor-glass-*.md`
- Symptom (device log, `docs/2026/11/28/results/deploy-20261128T172608Z/compositor-live.log`):

```
iris: driver missing
AETHER_COMPOSITOR_DRM_RENDERER: backend=gles render_formats=50
aether-compositor: glass shaders unavailable: ShaderCompileError
```

  Every panel was flat: no blur, no tint, no rim, no rounded corners, on a
  1920×1080 eDP panel driven by `kms_swrast` / softpipe.

## 1. Root cause (verified, reproduced off-device)

**The define-marker token appeared twice in each shader file: once as the
substitution point, and once inside a prose comment. smithay substitutes with
`str::replace`, i.e. at *every* occurrence, so it injected a `#define` line
*inside the comment*; that line's trailing newline ended the comment and dumped
the rest of the sentence into the program as code.**

Mechanism, step by step:

1. The compositor requests a **GLES 2.0** context: `backend::drm::open_device`
   calls `EGLContext::new(&egl_display)` (configless path), and smithay's
   `EGLContext::new_internal` sets `EGL_CONTEXT_CLIENT_VERSION = 2`
   (`smithay-0.7.0/src/backend/egl/context.rs`). So the only shading language is
   **GLSL ES 1.00**, and a source without `#version` compiles as 100.
2. `GlesRenderer::compile_custom_texture_shader` → `shaders::texture_program`
   (`smithay-0.7.0/src/backend/renderer/gles/shaders/mod.rs:118-150`). It builds
   **six** fragment shaders per program: variants `normal`, `NO_ALPHA`,
   `EXTERNAL`, each also as a `DEBUG_FLAGS` debug copy. The source is built with

   ```rust
   let shader = src.replace("//_DEFINES_", &defines.iter().fold(String::new(), …));
   ```

   `str::replace` replaces **all** occurrences (`#define X\n` each). smithay
   never adds a `#version` directive - the workspace's comments claiming it does
   were wrong, but that is not what broke the build.
3. Our files mentioned the token in prose. Before this change,
   `glass_downsample.frag` line 4 read:

   ```
   // replaces the `//_DEFINES_` token below with its own `#define`s, so this file
   ```

   With `NO_ALPHA` defined, `texture_program` produced:

   ```
   // replaces the `#define NO_ALPHA
   ` token below with its own `#define`s, so this file
   ```

   The injected newline closes the `//` comment, and `` ` token below … `` is
   then parsed as program text.
4. `link_program` fails on the first failing variant (`compile_shader` returns
   `GlesError::ShaderCompileError`), so `texture_program` returns that error for
   the whole program - for **all three** programs, because all three sources had
   a prose mention. `GlassPasses::new` returned `Err` on the first one and the
   DRM backend set `glass = None`: no composite either, hence flat panels.
5. The GLSL log never reached the journal: smithay logs it with
   `tracing::error!("[GL] …")`, and the compositor installs no `tracing`
   subscriber, so only the opaque `ShaderCompileError` survived in
   `/var/log/aether/compositor.log`.

### Evidence: a real GLSL ES 1.00 compiler, before and after

macOS has no ESSL compiler, so the shaders were compiled through
**WebGL 1 (ANGLE's strict ESSL 1.00 front-end, `WebGL GLSL ES 1.0`)**, with the
define marker expanded exactly as `str::replace` does and linked against
smithay's texture vertex stage.

Before (HEAD sources), `NO_ALPHA` / `EXTERNAL` variants:

| Source | Variant | Result | `glGetShaderInfoLog` |
|---|---|---|---|
| `glass_downsample.frag` | NO_ALPHA | FAIL | `ERROR: 0:5: '`' : invalid character` / `ERROR: 0:5: 'token' : syntax error` |
| `glass_upsample.frag` | NO_ALPHA | FAIL | `ERROR: 0:5: '`' : invalid character` / `ERROR: 0:5: 'is' : syntax error` |
| `glass_composite.frag` | NO_ALPHA | FAIL | `ERROR: 0:11: '`' : invalid character` / `ERROR: 0:11: 'is' : syntax error` |

The `normal` variant compiled and linked in every case - which is exactly why the
effect looked "almost fine" in review and only died on device, where the
renderer needs all six variants.

After the fix: **18/18** (3 sources × 6 variants) compile **and link**, log
empty. Verified with the same harness
(`WebGL 1.0 (OpenGL ES 2.0 Chromium) / WebGL GLSL ES 1.0`, `failures: []`).

### The rest of the language audit (all clean, so the language was never the problem)

| Check | Result |
|---|---|
| `#version` directive | None in any source, by contract: smithay adds none, and an unversioned source compiles as ESSL 1.00 in a GLES2 (or GLES3) context |
| Precision qualifiers | `precision mediump float;` in all three; `sampler2D` uses the ESSL 1.00 fragment default (`lowp`), which is legal |
| Integer / loop constructs | None: no `int`, no `for`/`while`, no array indexing, so the ESSL 1.00 loop and indexing restrictions cannot apply |
| Extensions (`GL_OES_EGL_image_external`) | Not used. smithay compiles an `EXTERNAL` variant but the source keeps `sampler2D`, so no extension is required |
| Derivatives (`dFdx`/`dFdy`, `GL_OES_standard_derivatives`) | Not used |
| `textureLod` | Not used (ESSL 3.00 only); all sampling is `texture2D` |
| Fragment uniform budget | Composite: 8 vectors (`alpha`, `saturation`, `refraction`, `fill`, `tint`, `edge`, `region`, `surface`) - under the ES2 minimum of 16 |

Conclusion: **the shaders were valid GLSL ES 1.00; the compile failure was a
substitution hazard, not a language or driver problem.** It would have failed on
iris/llvmpipe/any device identically, so "hardware would fix it" was never true.

## 2. Fix 1 — one marker mention per source (the actual repair)

| File | Change |
|---|---|
| `compositor/src/shaders/glass_downsample.frag` | Prose comment rewritten to describe the marker without writing the token; states the verified contract (no `#version` from smithay, replace-all substitution) |
| `compositor/src/shaders/glass_upsample.frag` | Same |
| `compositor/src/shaders/glass_composite.frag` | Same |
| `compositor/src/glass_shader.rs` | **`define_marker_is_the_only_mention_of_the_token`** (exactly one bare `//_DEFINES_` line per source) and **`define_marker_precedes_the_first_declaration`** |
| `compositor/scripts/check-shaders.sh` | Expands the marker the way `str::replace` does and compiles/links **every** smithay variant (`normal`, `NO_ALPHA`, `EXTERNAL`, `DEBUG_FLAGS`, `NO_ALPHA+DEBUG_FLAGS`) - on the macOS framework path and on the `glslangValidator` path |

The old script compiled the unexpanded source (the marker stayed a comment and
nothing was injected), so it stayed green while the device failed. Negative
control run: appending one prose mention of the token to
`glass_upsample.frag` now fails the script
(`ERROR: 0:33: '<' : syntax error`).

## 3. Fix 2 — degrade instead of disappear

Compilation is now decided **per program**, and the decision is pure data so it
unit-tests without a GPU.

| Piece | Where | Behaviour |
|---|---|---|
| `GlassSupport { Full, TintOnly, None }` | `glass_shader.rs` | What the context can draw: all three programs / composite only / nothing |
| `glass_support(down, up, composite)` | `glass_shader.rs` | The whole fallback decision: no composite → `None`; blur programs missing → `TintOnly`; all three → `Full` |
| `degraded_marker(support)` | `glass_shader.rs` | `AETHER_COMPOSITOR_GLASS_DEGRADED: reason=… tier=…`, `None` when `Full` (so it is printed once, at start-up) |
| `degraded_stages(surface, region)` | `glass_shader.rs` | The pass set a degraded context runs: **one** fused composite stage, identical to the Minimal tier's (`fill = 1`, solid 92 % panel, rim highlight, rounded-corner mask, no refraction, no Kawase stage) |
| `GlassPasses { down/up/composite: Option<…>, support }` | `backend/glass_gles.rs` | Each program compiled independently; `frost` switches to `degraded_stages` when `!support.blurs()`; `backdrop` returns `None` early (nothing to blur); a missing program logs and skips the surface instead of panicking |
| Start-up markers | `backend/drm.rs` | Healthy: unchanged `AETHER_COMPOSITOR_GLASS_SHADER: programs=3 …`. Degraded: `programs=1 … degraded=true tier=tint-only`, then the one-shot `AETHER_COMPOSITOR_GLASS_DEGRADED` line |
| Per-frame marker | `backend/drm.rs` | `blur=none-degraded` when the context is degraded (so the marker never claims a blur that is not running) |
| New diagnostic | `backend/glass_gles.rs` | `AETHER_COMPOSITOR_GL_CONTEXT: version=… shading=… vendor=… renderer=…` once per boot; `AETHER_COMPOSITOR_GLASS_SHADERLOG: program=… variant=… log=…` (the driver's own `glGetShaderInfoLog`, newlines as ` | `) whenever a program fails |

The shadow is unchanged by design: `PassKind::Shadow` has never had a
compositor-side program (the shell's decorated surfaces draw it), so the
degraded tier is exactly "tint + rim + rounded corners" as required, and it is
the same code path the Minimal tier already exercises end to end.

Checklist grading (`compositor/scripts/kms-checklist.sh`):

- new item: a `GLASS_DEGRADED` log is a **WARN**, not a pass - it is correct
  behaviour, but a hardware boot should compile all three programs. It fails
  only when the degraded marker appears without the composite-only program
  marker.
- `blur=none-degraded` is accepted only together with the degraded marker, and
  the backdrop item requires `backdrop_px == backdrop_union_px == 0` in that
  mode (nothing to blur).
- new fixture `fixtures/kms-degraded-tier.log` (a softpipe boot: degraded
  markers, `blur=none-degraded`, no backdrop capture) is scored by
  `--selftest`, which also asserts the grader really saw the marker.

## 4. Verification (run in this session)

| Command | Result |
|---|---|
| `LIBRARY_PATH=/opt/homebrew/lib cargo test -p aether-compositor` | **89 lib** (was 84, +5) **+ 17 integration** tests, all pass |
| `./compositor/scripts/check-linux-target.sh` | `Finished dev profile` - the `drm`-feature GL code (probe, markers) type-checks for `x86_64-unknown-linux-gnu` |
| `./compositor/scripts/check-shaders.sh` | 3 sources × 5 variants compile and link (`RESULT: all glass shaders compile`); negative control with a second marker mention fails |
| `./compositor/scripts/kms-checklist.sh --selftest` | 7/7: full PASS, minimal PASS, **degraded PASS on the composite-only path**, broken FAIL, whole-union FAIL, untranslated layer damage FAIL, malformed pointer FAIL |
| ANGLE ESSL 1.00 probe, fixed sources, 3 × 6 variants | 18/18 compile+link, `failures: []` |

New unit tests (`compositor/src/glass_shader.rs`):

- `define_marker_is_the_only_mention_of_the_token` - the regression guard for
  this exact failure.
- `define_marker_precedes_the_first_declaration` - the injected `#define`s must
  cover the body.
- `a_failed_blur_program_degrades_to_the_tint_pass` - fake "compile failed"
  results → `TintOnly`/`None`; only `Full` blurs.
- `degraded_marker_names_the_reason_and_the_tier_once` - the marker text.
- `degraded_stages_are_the_filled_composite_without_a_blur` - the degraded pass
  set: one composite stage, `fill = 1`, `refraction = 0`, 92 % tint, rim and
  corner mask intact, and byte-identical to the Minimal tier's stage list.

## 5. Still needs the device

Headless tests cannot compile shaders, so this D6 does not claim the GPU result.
On the next boot of the Dell:

```sh
grep GLASS_DEGRADED /var/log/aether/compositor.log     # expect: no match
grep -E 'GL_CONTEXT:|GLASS_SHADER: programs=|GLASS_SHADERLOG' /var/log/aether/compositor.log
```

Expected now:

1. `AETHER_COMPOSITOR_GL_CONTEXT: version=OpenGL_ES_2.0 …` (confirms GLES2 and
   names the driver that actually loads, e.g. `softpipe`/`llvmpipe`), then
2. `AETHER_COMPOSITOR_GLASS_SHADER: programs=3 backend=gles shaders=kawase-down,kawase-up,glass-composite`
   and **no** `GLASS_DEGRADED` / `GLASS_SHADERLOG` line, and
3. the visual check: blur, 18 % tint, 1 px rim and 18 px corners on the shell
   panels, plus `frosted_px < surface_px` and
   `backdrop_px < backdrop_union_px` in `AETHER_COMPOSITOR_GLASS_STATS`.

If a `GLASS_DEGRADED` line is still present, it is not a flat desktop any more
(the composite draws the panel) and the new `GLASS_SHADERLOG` line carries the
driver's own compile log - paste it into this file's follow-up section.

Run `./compositor/scripts/kms-checklist.sh --duration 60 --client foot` to grade
the full marker set; a degraded boot now scores PASS with two WARNs instead of
failing, and a *flat* boot (degraded marker without the composite-only program
marker) still fails.

## 6. Residual risks

- The softpipe framebuffer is software: the full chain at Full tier costs a
  1024×600-ish strip blur per damaged surface per frame. The tier scheduler can
  still drop to Reduced/Minimal on the frame budget, independently of this
  degradation path.
- A second marker mention is now caught by a unit test and by
  `check-shaders.sh`, but the *variant expansion* itself lives in smithay: a
  future smithay that stops replacing all occurrences, or stops compiling the
  `EXTERNAL` variant, changes the contract. `SHADER_VARIANTS` in
  `backend/glass_gles.rs` mirrors it and must be re-checked on a smithay bump.
- `AETHER_COMPOSITOR_GLASS_SHADERLOG` re-compiles the failing program's three
  variants once, on the `drm` path, only when something already failed. It is
  diagnostic-only and never runs on a healthy boot.
- The degraded tier keeps the Minimal material (92 % panel) rather than the Full
  tint: an 18 % tint over unblurred wallpaper is invisible, so "degraded" is
  visibly a solid panel, not a slightly-flatter glass. That is deliberate.
