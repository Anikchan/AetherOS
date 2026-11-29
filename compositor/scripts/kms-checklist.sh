#!/usr/bin/env bash
# P3-T09 / P3-T05 hardware checklist — run the compositor on the real DRM/KMS
# backend and grade the markers it prints.
#
# Nothing here runs on the macOS dev host or in CI: it needs a DRM device, a
# libseat session (seatd or logind) and a connected display, i.e. the Dell.
# `cargo test -p aether-compositor` and `scripts/check-linux-target.sh` stay the
# headless gates; this script is the on-device counterpart that produces the D6
# evidence for:
#
#   1. EGL/GLES context on the GPU driver,
#   2. the first modeset on the primary connector,
#   3. real page flips (VBlanks),
#   4. libinput input over the seat,
#   5. the effect tier (full/reduced/minimal) and its glass program set,
#   6. `failures=0` in the glass counters,
#   7. damage-scoped frost (`frosted_px` far below `surface_px`),
#   8. damage-scoped backdrop capture (`backdrop_px` below `backdrop_union_px`),
#   9. HiDPI device-scale render size (`SURFACE_RENDER` at scale > 1: the client's
#      `buffer_scale` covers the output scale and `physical == logical * scale`).
#
# Usage:
#   ./compositor/scripts/kms-checklist.sh                    # build + 15 s at Full, 6 s at Minimal
#   ./compositor/scripts/kms-checklist.sh --duration 60
#   ./compositor/scripts/kms-checklist.sh --tier reduced --single-tier
#   ./compositor/scripts/kms-checklist.sh --client 'foot'    # map a window during the run
#   ./compositor/scripts/kms-checklist.sh --binary ./target/release/aether-compositor --no-build
#
# While it runs, move the pointer and press a key: the input checks look for the
# `INPUT_KEY` / `INPUT_BUTTON` markers. Without a keypress they are reported as
# WARN, never as PASS.
#
# Exit code: 0 when every check passed (warnings allowed), 1 when one failed.

set -uo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"

pass_count=0
fail_count=0
warn_count=0

say() { printf '%s\n' "$*"; }
pass() { pass_count=$((pass_count + 1)); say "PASS  $*"; }
fail() { fail_count=$((fail_count + 1)); say "FAIL  $*"; }
warn() { warn_count=$((warn_count + 1)); say "WARN  $*"; }

duration=15
short_duration=6
tier="full"
out_dir=""
binary="$repo_root/target/debug/aether-compositor"
client_cmd=""
do_build=1
single_tier=0
grade_log=""
selftest=0

while [ $# -gt 0 ]; do
  case "$1" in
    --duration) duration="${2:?--duration needs seconds}"; shift 2 ;;
    --short-duration) short_duration="${2:?--short-duration needs seconds}"; shift 2 ;;
    --tier) tier="${2:?--tier needs full|reduced|minimal}"; shift 2 ;;
    --out) out_dir="${2:?--out needs a directory}"; shift 2 ;;
    --binary) binary="${2:?--binary needs a path}"; shift 2 ;;
    --client) client_cmd="${2:?--client needs a command}"; shift 2 ;;
    --grade) grade_log="${2:?--grade needs a captured log}"; shift 2 ;;
    --selftest) selftest=1; shift ;;
    --no-build) do_build=0; shift ;;
    --single-tier) single_tier=1; shift ;;
    -h|--help) awk 'NR>1 && /^set -uo pipefail/{exit} NR>1' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

case "$tier" in
  full|reduced|minimal) ;;
  *) echo "--tier must be full, reduced or minimal (got $tier)" >&2; exit 2 ;;
esac

# ---------------------------------------------------------------------------
# --selftest: prove the grader on this host, with no DRM device, by scoring the
# captured Dell-style fixtures. A future session can re-run this to check that a
# change to the markers or to the grader did not silently break the checklist.
# ---------------------------------------------------------------------------
if [ "$selftest" -eq 1 ]; then
  status=0
  "$0" --grade "$script_dir/fixtures/kms-full-tier.log" --tier full >/dev/null 2>&1 \
    && say "selftest OK   : full-tier fixture scored PASS" \
    || { say "selftest FAIL : full-tier fixture should score PASS"; status=1; }
  "$0" --grade "$script_dir/fixtures/kms-minimal-tier.log" --tier minimal >/dev/null 2>&1 \
    && say "selftest OK   : minimal-tier fixture scored PASS" \
    || { say "selftest FAIL : minimal-tier fixture should score PASS"; status=1; }
  # A context whose blur shaders did not compile must score PASS through the
  # degraded path (not the old "flat panels" behaviour): composite-only
  # programs, the GLASS_DEGRADED marker and no backdrop capture.
  if graded="$("$0" --grade "$script_dir/fixtures/kms-degraded-tier.log" --tier full 2>&1)"; then
    if printf '%s' "$graded" | grep -q "GLASS_DEGRADED"; then
      say "selftest OK   : degraded fixture scored PASS on the composite-only path"
    else
      say "selftest FAIL : degraded fixture passed without grading the GLASS_DEGRADED marker"
      status=1
    fi
  else
    say "selftest FAIL : a degraded log (blur shaders unavailable) should score PASS"
    status=1
  fi
  broken="$(mktemp)"
  sed -e 's/failures=0/failures=2/' -e 's/AETHER_COMPOSITOR_DRM_VBLANK:/DRM_VBLANK_MISSING:/g' \
    "$script_dir/fixtures/kms-full-tier.log" >"$broken"
  if "$0" --grade "$broken" --tier full >/dev/null 2>&1; then
    say "selftest FAIL : a log with shader failures and no page flip should score FAIL"
    status=1
  else
    say "selftest OK   : broken fixture scored FAIL (failures=2, no VBlank)"
  fi
  rm -f "$broken"
  # A whole-union backdrop capture (the pre-P3-T06 behaviour) must not pass.
  unscoped="$(mktemp)"
  sed -e 's/[ ]backdrop_px=54464 backdrop_union_px=746496/ backdrop_px=746496 backdrop_union_px=746496/' \
    "$script_dir/fixtures/kms-full-tier.log" >"$unscoped"
  if "$0" --grade "$unscoped" --tier full >/dev/null 2>&1; then
    say "selftest FAIL : a whole-union backdrop capture should score FAIL"
    status=1
  else
    say "selftest OK   : whole-union capture fixture scored FAIL (backdrop_px == backdrop_union_px)"
  fi
  rm -f "$unscoped"
  # Layer-surface damage recorded from the surface origin instead of its
  # placement (the pre-fix behaviour) must not pass.
  misplaced="$(mktemp)"
  sed -e 's/output=608,1024,100x20/output=8,8,100x20/' \
    "$script_dir/fixtures/kms-full-tier.log" >"$misplaced"
  if "$0" --grade "$misplaced" --tier full >/dev/null 2>&1; then
    say "selftest FAIL : layer damage at the surface origin should score FAIL"
    status=1
  else
    say "selftest OK   : untranslated layer damage scored FAIL (output 8,8 != placement 600,1016 + local 8,8)"
  fi
  rm -f "$misplaced"
  # A pointer marker with an event name the compositor never emits (a typo or a
  # hand-edited log) must not pass.
  bad_pointer="$(mktemp)"
  sed -e 's/event=enter/event=hover/' \
    "$script_dir/fixtures/kms-full-tier.log" >"$bad_pointer"
  if "$0" --grade "$bad_pointer" --tier full >/dev/null 2>&1; then
    say "selftest FAIL : a malformed pointer marker should score FAIL"
    status=1
  else
    say "selftest OK   : malformed pointer marker scored FAIL (event=hover)"
  fi
  rm -f "$bad_pointer"
  # A scaled (HiDPI) output must render at device resolution: the 2x fixture
  # carries buffer_scale=2 and physical=720x64 for a 360x32 logical dock.
  "$0" --grade "$script_dir/fixtures/kms-hidpi-tier.log" --tier full >/dev/null 2>&1 \
    && say "selftest OK   : HiDPI fixture scored PASS (2x device-scale render size)" \
    || { say "selftest FAIL : the 2x HiDPI fixture should score PASS"; status=1; }
  # A client that still draws at the logical size (physical == logical, no
  # device-scale buffer_scale) must not pass the render-size grade.
  hidpi_soft="$(mktemp)"
  sed -e 's/physical=720x64/physical=360x32/' \
    "$script_dir/fixtures/kms-hidpi-tier.log" >"$hidpi_soft"
  if "$0" --grade "$hidpi_soft" --tier full >/dev/null 2>&1; then
    say "selftest FAIL : a logical-size render on a 2x output should score FAIL"
    status=1
  else
    say "selftest OK   : soft (logical-size) render on a 2x output scored FAIL"
  fi
  rm -f "$hidpi_soft"
  # A log where the surfaces are mapped but no render element was built must
  # score FAIL: that is the 2026-11-29 black scanout (six LAYER_SURFACE lines,
  # no SURFACE_ELEMENT, nothing drawn).
  no_element="$(mktemp)"
  grep -v "AETHER_COMPOSITOR_SURFACE_ELEMENT:" "$script_dir/fixtures/kms-full-tier.log" >"$no_element"
  if "$0" --grade "$no_element" --tier full >/dev/null 2>&1; then
    say "selftest FAIL : mapped surfaces without a render element should score FAIL"
    status=1
  else
    say "selftest OK   : mapped-but-not-drawn fixture scored FAIL (no SURFACE_ELEMENT)"
  fi
  rm -f "$no_element"
  # A requested frame dump that never produced a file must score FAIL; the same
  # log with the WRITTEN marker must score PASS. This is the pixel-evidence path
  # for the 2026-11-29 black-patch bug: a green log without the PPM is not
  # evidence that the pixels were composed.
  dump_missing="$(mktemp)"
  { printf 'AETHER_COMPOSITOR_DUMP_FRAME: enabled path=/tmp/aether.ppm frame_after=2\n'
    cat "$script_dir/fixtures/kms-full-tier.log"; } >"$dump_missing"
  if "$0" --grade "$dump_missing" --tier full >/dev/null 2>&1; then
    say "selftest FAIL : a requested frame dump without the WRITTEN marker should score FAIL"
    status=1
  else
    say "selftest OK   : requested-but-missing frame dump scored FAIL"
  fi
  rm -f "$dump_missing"
  dump_written="$(mktemp)"
  { printf 'AETHER_COMPOSITOR_DUMP_FRAME: enabled path=/tmp/aether.ppm frame_after=2\n'
    cat "$script_dir/fixtures/kms-full-tier.log"
    printf 'AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path=/tmp/aether.ppm frame=2 size=1920x1080 bytes=6220800\n'; } >"$dump_written"
  "$0" --grade "$dump_written" --tier full >/dev/null 2>&1 \
    && say "selftest OK   : written frame dump scored PASS" \
    || { say "selftest FAIL : a log with a written PPM should score PASS"; status=1; }
  rm -f "$dump_written"
  # The element set must keep the chrome: a log whose last ELEMENT_SET dropped
  # the dock is the "components keep flashing" failure and must score FAIL,
  # while the full set plus the built-in cursor must score PASS.
  set_missing="$(mktemp)"
  { cat "$script_dir/fixtures/kms-full-tier.log"
    printf 'AETHER_COMPOSITOR_ELEMENT_SET: n=9 count=3 labels=background,menubar,cursor\n'
    printf 'AETHER_COMPOSITOR_CURSOR: source=builtin\n'; } >"$set_missing"
  if "$0" --grade "$set_missing" --tier full >/dev/null 2>&1; then
    say "selftest FAIL : an element set without the dock should score FAIL"
    status=1
  else
    say "selftest OK   : element set missing the dock scored FAIL"
  fi
  rm -f "$set_missing"
  set_full="$(mktemp)"
  { cat "$script_dir/fixtures/kms-full-tier.log"
    printf 'AETHER_COMPOSITOR_ELEMENT_SET: n=9 count=4 labels=background,menubar,dock,cursor\n'
    printf 'AETHER_COMPOSITOR_CURSOR: source=builtin\n'; } >"$set_full"
  "$0" --grade "$set_full" --tier full >/dev/null 2>&1 \
    && say "selftest OK   : full element set with the built-in cursor scored PASS" \
    || { say "selftest FAIL : a log with the full element set should score PASS"; status=1; }
  rm -f "$set_full"
  [ "$status" -eq 0 ] && say "SELFTEST: PASSED" || say "SELFTEST: FAILED"
  exit "$status"
fi

stamp="$(date +%Y%m%d-%H%M%S)"
if [ -z "$out_dir" ]; then
  out_dir="$repo_root/kms-checklist-$stamp"
fi
# `--grade` scores a captured log, so it needs no output directory.
if [ -z "$grade_log" ]; then
  mkdir -p "$out_dir"
  out_dir="$(cd "$out_dir" && pwd)"
fi

say "AetherOS compositor — DRM/KMS hardware checklist"
say "  date     : $(date -u '+%Y-%m-%dT%H:%M:%SZ')"
say "  host     : $(uname -srm)"
say "  log dir  : $out_dir"
say "  workload : ${duration}s at tier=$tier$([ "$single_tier" -eq 0 ] && echo ", ${short_duration}s at tier=minimal")"
say ""

# ---------------------------------------------------------------------------
# Preconditions: this is a device run, not a CI run. `--grade` only re-scores a
# log captured elsewhere, so it skips every device precondition.
# ---------------------------------------------------------------------------
if [ -z "$grade_log" ]; then
case "$(uname -s)" in
  Linux) ;;
  *) fail "not Linux ($(uname -s)): the DRM backend only runs on the device"; exit 1 ;;
esac

if ls /dev/dri/card* >/dev/null 2>&1; then
  pass "DRM device nodes present ($(ls /dev/dri/card* | tr '\n' ' '))"
else
  fail "no /dev/dri/card* — is the i915 driver loaded (i915 as a module, P2)?"
fi

if [ -z "${XDG_RUNTIME_DIR:-}" ]; then
  fail "XDG_RUNTIME_DIR is not set (log in on the seat, or export /run/user/\$(id -u))"
  exit 1
fi
if [ -S "$XDG_RUNTIME_DIR/wayland-0" ]; then
  warn "$XDG_RUNTIME_DIR/wayland-0 already exists: another compositor may hold the seat"
fi

if [ "$do_build" -eq 1 ]; then
  say "building: cargo build -p aether-compositor --features drm"
  if ! (cd "$repo_root" && cargo build -p aether-compositor --features drm) >"$out_dir/build.log" 2>&1; then
    fail "build failed — see $out_dir/build.log"
    exit 1
  fi
  pass "built the DRM backend (build.log)"
fi

if [ ! -x "$binary" ]; then
  fail "no compositor binary at $binary (build it, or pass --binary)"
  exit 1
fi
say ""
fi

# ---------------------------------------------------------------------------
# One bounded run. `AETHER_COMPOSITOR_RUN_SECS` makes the compositor stop on its
# own so it prints its exit markers instead of being killed.
# ---------------------------------------------------------------------------
run_pass() {
  local pass_tier="$1" seconds="$2" name="$3"
  local log="$out_dir/$name.log"
  local err="$out_dir/$name.err"

  say "--- run '$name': tier=$pass_tier, ${seconds}s -------------------------------"
  AETHER_COMPOSITOR_BACKEND=drm \
  AETHER_COMPOSITOR_RUN_SECS="$seconds" \
  AETHER_COMPOSITOR_EFFECT_TIER="$pass_tier" \
    "$binary" >"$log" 2>"$err" &
  local pid=$!

  if [ -n "$client_cmd" ]; then
    # Give the compositor a moment to bind wayland-0 before the client starts.
    for _ in $(seq 1 100); do
      [ -S "$XDG_RUNTIME_DIR/wayland-0" ] && break
      sleep 0.1
    done
    WAYLAND_DISPLAY=wayland-0 sh -c "$client_cmd" >"$out_dir/$name.client.log" 2>&1 &
    say "client started: $client_cmd (log: $name.client.log)"
  fi

  # The compositor stops itself at the deadline; allow a generous margin.
  local waited=0
  while kill -0 "$pid" 2>/dev/null; do
    sleep 0.5
    waited=$((waited + 1))
    if [ "$waited" -gt $((seconds * 4 + 40)) ]; then
      warn "run '$name' did not exit after the deadline; killing it (stats may be partial)"
      kill "$pid" 2>/dev/null
      break
    fi
  done
  wait "$pid" 2>/dev/null
  local status=$?

  if [ "$status" -ne 0 ]; then
    fail "run '$name' exited with status $status — see $err"
    head -n 20 "$err" | sed 's/^/      /'
  fi
  say "  log: $log"
  say ""
}

# ---------------------------------------------------------------------------
# Marker grading.
# ---------------------------------------------------------------------------
contains() { grep -qF -- "$2" "$1"; }
count_of() { grep -cF -- "$2" "$1" || true; }

grade_common() {
  local log="$1" label="$2"

  contains "$log" "AETHER_COMPOSITOR_BACKEND: drm" \
    && pass "$label: backend selected (AETHER_COMPOSITOR_BACKEND=drm)" \
    || fail "$label: backend marker missing (AETHER_COMPOSITOR_BACKEND: drm)"

  contains "$log" "AETHER_COMPOSITOR_DRM_SESSION: seat=" \
    && pass "$label: libseat session opened ($(grep -m1 'DRM_SESSION:' "$log" | sed 's/.*seat=/seat=/'))" \
    || fail "$label: no libseat session (DRM_SESSION marker)"

  contains "$log" "AETHER_COMPOSITOR_DRM_PRIMARY_GPU: path=" \
    && pass "$label: primary GPU $(grep -m1 'DRM_PRIMARY_GPU:' "$log" | sed 's/.*path=//')" \
    || fail "$label: no primary GPU chosen (DRM_PRIMARY_GPU marker)"

  contains "$log" "AETHER_COMPOSITOR_DRM_DEVICE: path=" \
    && pass "$label: DRM device opened ($(grep -m1 'DRM_DEVICE:' "$log" | sed 's/.*path=//' | cut -d' ' -f1))" \
    || fail "$label: DRM device was not opened (DRM_DEVICE marker)"

  # 1. EGL/GLES context on the real driver.
  if contains "$log" "AETHER_COMPOSITOR_DRM_RENDERER: backend=gles"; then
    pass "$label: EGL/GLES context ($(grep -m1 'DRM_RENDERER:' "$log" | sed 's/.*backend=//'))"
  else
    fail "$label: no EGL/GLES context (DRM_RENDERER: backend=gles missing)"
  fi

  # 2. Modeset on the connected connector.
  if contains "$log" "AETHER_COMPOSITOR_DRM_CONNECTOR: name=" && \
     contains "$log" "AETHER_COMPOSITOR_DRM_OUTPUT: connector="; then
    pass "$label: modeset ($(grep -m1 'DRM_OUTPUT:' "$log" | sed 's/.*connector=//'))"
  else
    fail "$label: no modeset (DRM_CONNECTOR / DRM_OUTPUT marker missing)"
  fi

  # 3. Real page flips.
  local vblanks
  vblanks="$(count_of "$log" "AETHER_COMPOSITOR_DRM_VBLANK:")"
  if [ "$vblanks" -gt 0 ]; then
    pass "$label: page flips confirmed by $vblanks DRM_VBLANK marker(s)"
  else
    fail "$label: no AETHER_COMPOSITOR_DRM_VBLANK — frames were queued but never presented"
  fi
  local queued
  queued="$(grep -m1 'AETHER_COMPOSITOR_DRM_STATS:' "$log" | sed 's/.*frames_queued=\([0-9]*\).*/\1/' || true)"
  if [ -n "${queued:-}" ]; then
    pass "$label: DRM_STATS frames_queued=$queued ($(grep -m1 'AETHER_COMPOSITOR_DRM_STATS:' "$log" | sed 's/^AETHER_COMPOSITOR_DRM_STATS: //'))"
  else
    warn "$label: no DRM_STATS exit marker (run shorter than the deadline?)"
  fi

  # 4. Input.
  contains "$log" "AETHER_COMPOSITOR_INPUT: backend=libinput" \
    && pass "$label: libinput attached to the seat" \
    || fail "$label: no libinput input source (INPUT marker)"
  contains "$log" "AETHER_COMPOSITOR_SEAT: name=" \
    && pass "$label: seat advertised ($(grep -m1 'AETHER_COMPOSITOR_SEAT:' "$log" | sed 's/^AETHER_COMPOSITOR_SEAT: //'))" \
    || fail "$label: no seat advertised (SEAT marker)"
  if contains "$log" "AETHER_COMPOSITOR_INPUT_KEY:" || contains "$log" "AETHER_COMPOSITOR_INPUT_BUTTON:"; then
    pass "$label: input events reached the seat (key/button markers)"
  else
    warn "$label: no key/button seen — move the pointer and press a key during the run to cover this"
  fi

  # 5. Glass programs. A context that could not compile the blur shaders must
  #    degrade instead of going flat (2026-11-29): the DEGRADED marker names the
  #    reason and the tier, and the composite (tint, rim, rounded corners) still
  #    runs. A degraded run is a WARN here - it is correct behaviour, but a
  #    hardware boot should compile all three programs.
  if contains "$log" "AETHER_COMPOSITOR_GLASS_DEGRADED: reason="; then
    if contains "$log" "AETHER_COMPOSITOR_GLASS_SHADER: programs=1 backend=gles shaders=glass-composite degraded=true"; then
      warn "$label: glass degraded, not flat ($(grep -m1 'GLASS_DEGRADED' "$log"))"
    else
      fail "$label: GLASS_DEGRADED without the composite-only program marker"
    fi
  elif contains "$log" "AETHER_COMPOSITOR_GLASS_SHADER: programs=3"; then
    pass "$label: glass programs compiled (3: kawase-down, kawase-up, glass-composite)"
  elif contains "$log" "glass shaders unavailable"; then
    fail "$label: glass shaders failed to compile and did not degrade ($(grep -m1 'glass shaders unavailable' "$log"))"
  else
    fail "$label: no GLASS_SHADER programs marker"
  fi

  local expected_blur
  local expected_tier="${3:-$tier}"
  case "$expected_tier" in
    minimal) expected_blur="blur=none" ;;
    *) expected_blur="blur=dual-kawase" ;;
  esac
  if contains "$log" "AETHER_COMPOSITOR_EFFECT_TIER: $expected_tier"; then
    pass "$label: effect tier $expected_tier selected"
  else
    fail "$label: EFFECT_TIER: $expected_tier missing"
  fi
  if contains "$log" "AETHER_COMPOSITOR_GLASS_DEGRADED: reason=" && \
     contains "$log" "AETHER_COMPOSITOR_GLASS_SHADER: tier=$expected_tier blur=none-degraded"; then
    warn "$label: per-frame glass runs the filled composite (blur=none-degraded)"
  elif contains "$log" "AETHER_COMPOSITOR_GLASS_SHADER: tier=$expected_tier $expected_blur"; then
    pass "$label: per-frame glass passes use $expected_blur"
  elif contains "$log" "AETHER_COMPOSITOR_GLASS_SHADER: tier="; then
    fail "$label: per-frame glass tier/blur do not match $expected_tier / $expected_blur"
  else
    # No client mapped = no glass surface = no per-frame line: only a warning.
    warn "$label: no per-frame GLASS_SHADER line (no client mapped? pass --client)"
  fi

  # 6. Shader failures must stay at zero.
  local stats
  stats="$(grep -m1 'AETHER_COMPOSITOR_GLASS_STATS:' "$log" || true)"
  if [ -z "$stats" ]; then
    warn "$label: no GLASS_STATS exit marker (run shorter than the deadline?)"
  else
    local failures
    failures="$(printf '%s' "$stats" | sed 's/.*failures=\([0-9]*\).*/\1/')"
    if [ "${failures:-1}" -eq 0 ]; then
      pass "$label: glass failures=0 (${stats#AETHER_COMPOSITOR_GLASS_STATS: })"
    else
      fail "$label: glass failures=$failures — ${stats#AETHER_COMPOSITOR_GLASS_STATS: }"
    fi
    # 7. Damage-scoped frost: the chain rewrote fewer pixels than full surfaces.
    local frosted surface
    frosted="$(printf '%s' "$stats" | sed 's/.*frosted_px=\([0-9]*\).*/\1/')"
    surface="$(printf '%s' "$stats" | sed 's/.*surface_px=\([0-9]*\).*/\1/')"
    if [ -n "${frosted:-}" ] && [ -n "${surface:-}" ] && [ "${surface:-0}" -gt 0 ]; then
      if [ "$frosted" -lt "$surface" ]; then
        pass "$label: damage-scoped frost (frosted_px=$frosted < surface_px=$surface)"
      else
        fail "$label: frost covers whole surfaces (frosted_px=$frosted >= surface_px=$surface)"
      fi
    else
      warn "$label: no frost/surface pixel counters (no client mapped?)"
    fi
  fi

  if contains "$log" "AETHER_COMPOSITOR_FRAME_STATS:"; then
    pass "$label: frame stats ($(grep -m1 'AETHER_COMPOSITOR_FRAME_STATS:' "$log" | sed 's/^AETHER_COMPOSITOR_FRAME_STATS: //'))"
    contains "$log" " buffers_released=" \
      && pass "$label: frame summary counts released buffers" \
      || warn "$label: FRAME_STATS has no buffers_released counter (compositor built before P3-T13?)"
  else
    warn "$label: no FRAME_STATS marker"
  fi

  # 8. Damage-scoped backdrop capture: the wallpaper pass only rasterises the
  #    strips the frost chain samples, not the whole union of glass surfaces.
  #    A degraded context captures nothing at all (no blur to feed).
  local shader_frame bpx bunion
  shader_frame="$(grep -m1 'AETHER_COMPOSITOR_GLASS_SHADER: tier=' "$log" || true)"
  if [ -z "$shader_frame" ]; then
    warn "$label: no per-frame GLASS_SHADER line, so the backdrop capture is unscored"
  else
    bpx="$(printf '%s' "$shader_frame" | sed -n 's/.*[ ]backdrop_px=\([0-9]*\).*/\1/p')"
    bunion="$(printf '%s' "$shader_frame" | sed -n 's/.*[ ]backdrop_union_px=\([0-9]*\).*/\1/p')"
    if [ -z "$bpx" ] || [ -z "$bunion" ]; then
      warn "$label: no backdrop_px/backdrop_union_px counters (compositor built before the damage-scoped capture?)"
    elif contains "$log" "AETHER_COMPOSITOR_GLASS_DEGRADED: reason="; then
      if [ "${bpx:-1}" -eq 0 ] && [ "${bunion:-1}" -eq 0 ]; then
        pass "$label: no backdrop capture while degraded (nothing to blur)"
      else
        fail "$label: degraded glass still captured backdrop px (backdrop_px=$bpx)"
      fi
    elif [ "$expected_blur" = "blur=none" ]; then
      if [ "${bpx:-1}" -eq 0 ]; then
        pass "$label: no backdrop capture at $expected_tier (fill mode, backdrop_px=0)"
      else
        fail "$label: $expected_tier captured $bpx backdrop px although it samples none"
      fi
    elif [ "${bunion:-0}" -gt 0 ] && [ "$bpx" -lt "$bunion" ]; then
      pass "$label: damage-scoped backdrop capture (backdrop_px=$bpx < backdrop_union_px=$bunion)"
    else
      fail "$label: backdrop capture covers the whole union (backdrop_px=$bpx >= backdrop_union_px=$bunion)"
    fi
  fi

  # 10. Double buffering: a client can only recycle a buffer after
  #     `wl_buffer.release`, so a run that mapped a window and never released
  #     one means clients are stuck on a single buffer.
  local released
  released="$(count_of "$log" "AETHER_COMPOSITOR_BUFFER_RELEASED:")"
  if [ "$released" -gt 0 ]; then
    pass "$label: wl_buffer.release sent ($released buffer(s) recycled)"
  else
    warn "$label: no AETHER_COMPOSITOR_BUFFER_RELEASED marker (no client double-buffered?)"
  fi

  # 11. Pointer forwarding: every marker must carry a well-formed event name and
  #     surface-local coordinates. No marker at all is a WARN (the operator may
  #     not have moved the pointer), a malformed one is a FAIL.
  local pointer_lines pointer_bad pointer_ok
  pointer_lines="$(grep -F 'AETHER_COMPOSITOR_POINTER: ' "$log" || true)"
  if [ -z "$pointer_lines" ]; then
    warn "$label: no AETHER_COMPOSITOR_POINTER marker (move the pointer over the dock/desktop)"
  else
    pointer_ok=0
    pointer_bad=0
    while IFS= read -r line; do
      case "$line" in
        *"surface="*" x="*" y="*" event=enter"*|*"surface="*" x="*" y="*" event=motion"*|*"surface="*" x="*" y="*" event=button"*)
          pointer_ok=$((pointer_ok + 1)) ;;
        *)
          pointer_bad=$((pointer_bad + 1))
          say "      malformed: $line" ;;
      esac
    done <<< "$pointer_lines"
    if [ "$pointer_bad" -eq 0 ]; then
      pass "$label: pointer forwarded with surface-local coordinates ($pointer_ok marker(s), e.g. $(printf '%s\n' "$pointer_lines" | grep -m1 'POINTER:' | sed 's/^AETHER_COMPOSITOR_POINTER: //'))"
    else
      fail "$label: $pointer_bad malformed AETHER_COMPOSITOR_POINTER marker(s)"
    fi
  fi

  contains "$log" "AETHER_COMPOSITOR_DONE" \
    && pass "$label: clean shutdown (AETHER_COMPOSITOR_DONE)" \
    || warn "$label: no AETHER_COMPOSITOR_DONE marker (killed before the deadline?)"

  # 9. Layer-surface damage is translated by the surface's placement. The menu
  #    bar is at (0, 0) but the dock is not, so a damage rect recorded from the
  #    surface origin would repaint a strip at the top of the output. Every
  #    marker must satisfy `placement + local == output`.
  local layer_lines layer_bad
  layer_lines="$(grep -F 'AETHER_COMPOSITOR_LAYER_DAMAGE: ' "$log" || true)"
  if [ -z "$layer_lines" ]; then
    warn "$label: no layer-surface damage observed (was the shell's dock/panel drawn during the run?)"
  else
    layer_bad="$(printf '%s\n' "$layer_lines" | awk '
      {
        if (!match($0, /placement=[-0-9]+,[-0-9]+/)) { print "unparsable: " $0; next }
        split(substr($0, RSTART + 10, RLENGTH - 10), placement, ",")
        if (!match($0, /local=[-0-9]+,[-0-9]+,[-0-9]+x[-0-9]+/)) { print "unparsable: " $0; next }
        split(substr($0, RSTART + 6, RLENGTH - 6), local, /[ ,x]+/)
        if (!match($0, /output=[-0-9]+,[-0-9]+,[-0-9]+x[-0-9]+/)) { print "unparsable: " $0; next }
        split(substr($0, RSTART + 7, RLENGTH - 7), output, /[ ,x]+/)
        if (placement[1] + local[1] != output[1] ||
            placement[2] + local[2] != output[2] ||
            local[3] != output[3] || local[4] != output[4])
          print "misplaced: " $0
      }')"
    if [ -z "$layer_bad" ]; then
      pass "$label: layer-surface damage lands on the placed surface ($(printf '%s\n' "$layer_lines" | grep -c . ) marker(s), $(printf '%s\n' "$layer_lines" | grep -m1 'LAYER_DAMAGE' | sed 's/^AETHER_COMPOSITOR_LAYER_DAMAGE: //'))"
    else
      fail "$label: layer damage was not translated by the placement: $(printf '%s' "$layer_bad" | head -n 2 | tr '\n' ';')"
    fi
  fi

  # 12. HiDPI device-scale render size. A scaled output must draw its content at
  #     device resolution: the client's `wl_surface.buffer_scale` has to cover
  #     the output scale, and the physical render size the compositor reports
  #     must be `round(logical * output_scale)`. At scale 1 there is nothing to
  #     grade (the marker is absent), so that is a WARN, never a FAIL.
  local output_line out_scale
  output_line="$(grep -m1 'AETHER_COMPOSITOR_OUTPUT: name=' "$log" || true)"
  out_scale="$(printf '%s' "$output_line" | sed -n 's/.* scale=\([0-9][0-9.]*\).*/\1/p')"
  if [ -z "$out_scale" ]; then
    warn "$label: no OUTPUT scale marker, so the HiDPI render size is unscored"
  elif awk -v os="$out_scale" 'BEGIN { exit !(os > 1) }'; then
    local render_lines render_bad
    render_lines="$(grep -F 'AETHER_COMPOSITOR_SURFACE_RENDER: ' "$log" || true)"
    if [ -z "$render_lines" ]; then
      fail "$label: output scale=$out_scale but no AETHER_COMPOSITOR_SURFACE_RENDER marker"
    else
      render_bad="$(printf '%s\n' "$render_lines" | awk -v os="$out_scale" '
        {
          if (!match($0, /buffer_scale=[0-9]+/)) { print "unparsable: " $0; next }
          bs = substr($0, RSTART + 13, RLENGTH - 13) + 0
          if (!match($0, /logical=[0-9]+x[0-9]+/)) { print "unparsable: " $0; next }
          split(substr($0, RSTART + 8, RLENGTH - 8), logical, "x")
          if (!match($0, /physical=[0-9]+x[0-9]+/)) { print "unparsable: " $0; next }
          split(substr($0, RSTART + 9, RLENGTH - 9), physical, "x")
          if (!match($0, /output_scale=[0-9]+(\.[0-9]+)?/)) { print "unparsable: " $0; next }
          s = substr($0, RSTART + 13, RLENGTH - 13) + 0
          ceil = int(s); if (s > ceil) ceil += 1
          if (bs < ceil)
            print "buffer_scale " bs " cannot cover output scale " s ": " $0
          if (s + 0.0001 < os || s - 0.0001 > os)
            print "output_scale " s " does not match the OUTPUT marker " os ": " $0
          if (physical[1] != int(logical[1] * s + 0.5) || physical[2] != int(logical[2] * s + 0.5))
            print "render size " physical[1] "x" physical[2] " is not logical*scale: " $0
        }')"
      if [ -z "$render_bad" ]; then
        pass "$label: device-scale render size at ${out_scale}x ($(printf '%s\n' "$render_lines" | grep -m1 'SURFACE_RENDER:' | sed 's/^AETHER_COMPOSITOR_SURFACE_RENDER: //'))"
      else
        fail "$label: scaled output did not render at device resolution: $(printf '%s' "$render_bad" | head -n 2 | tr '\n' ';')"
      fi
    fi
  else
    warn "$label: output runs at scale $out_scale, so no HiDPI render size to grade"
  fi

  # 13. Surface content reaches the composition (2026-11-29). Every mapped
  #     toplevel/layer surface must have produced a render element: the field
  #     log carried six LAYER_SURFACE lines, the buffers were attached and
  #     damaged, and the scanout contained none of them because no element was
  #     ever built (`on_commit_buffer_handler` was missing). Nothing in the log
  #     said so; SURFACE_ELEMENT does.
  if contains "$log" "AETHER_COMPOSITOR_LAYER_SURFACE: " || contains "$log" "AETHER_COMPOSITOR_XDG_TOPLEVEL: "; then
    if contains "$log" "AETHER_COMPOSITOR_SURFACE_ELEMENT: "; then
      pass "$label: surface content composited ($(count_of "$log" "AETHER_COMPOSITOR_SURFACE_ELEMENT:") element(s), e.g. $(grep -m1 'AETHER_COMPOSITOR_SURFACE_ELEMENT:' "$log" | sed 's/^AETHER_COMPOSITOR_SURFACE_ELEMENT: //'))"
    else
      fail "$label: mapped surfaces produced no render element — the scanout is black: no AETHER_COMPOSITOR_SURFACE_ELEMENT marker"
    fi
  else
    warn "$label: no toplevel or layer surface mapped, so surface compositing is unscored"
  fi

  # 14. Diagnostic frame dump (2026-11-29). When the operator asked for a PPM of
  #     the composed output, the run must have written it: a green marker log
  #     without the pixels is not evidence. No request = nothing to grade
  #     (silent, not even a WARN: the dump is diagnostic plumbing, not a
  #     feature every run takes).
  if contains "$log" "AETHER_COMPOSITOR_DUMP_FRAME: enabled path="; then
    if contains "$log" "AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path="; then
      pass "$label: composed frame dumped as PPM ($(grep -m1 'AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN:' "$log" | sed 's/^AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: //'))"
    else
      fail "$label: AETHER_COMPOSITOR_DUMP_FRAME was requested but no PPM was written ($(grep -m1 'AETHER_COMPOSITOR_DUMP_FRAME_FAILED:' "$log" || echo 'no DUMP_FRAME_FAILED marker'))"
    fi
  fi

  # 15. Composition set and pointer (2026-11-29). ELEMENT_SET is the per-frame
  #     set of surfaces that produced a render element, printed only when it
  #     changes: a panel that vanishes from alternate frames (the owner's
  #     "components keep flashing") shows up as a line that loses it, which the
  #     once-per-surface SURFACE_ELEMENT marker cannot express. CURSOR is the
  #     built-in arrow drawn while no client sets a cursor surface — without it
  #     the panel shows no pointer at all (the shell never calls set_cursor).
  if contains "$log" "AETHER_COMPOSITOR_ELEMENT_SET: "; then
    last_set="$(grep 'AETHER_COMPOSITOR_ELEMENT_SET:' "$log" | tail -1)"
    missing=""
    for want in background menubar dock; do
      case "$last_set" in
        *"$want"*) ;;
        *) missing="$missing $want" ;;
      esac
    done
    if [ -n "$missing" ]; then
      fail "$label: the composed element set lost chrome ($missing): $last_set"
    else
      pass "$label: composited element set stable ($(printf '%s' "$last_set" | sed 's/^AETHER_COMPOSITOR_ELEMENT_SET: //'))"
    fi
    if contains "$log" "AETHER_COMPOSITOR_CURSOR: source="; then
      pass "$label: pointer drawn ($(grep -m1 'AETHER_COMPOSITOR_CURSOR:' "$log" | sed 's/^AETHER_COMPOSITOR_CURSOR: //'))"
    else
      fail "$label: no AETHER_COMPOSITOR_CURSOR marker — the desktop has no pointer"
    fi
  fi
}

# ---------------------------------------------------------------------------
# Primary run (and, unless --single-tier, the Minimal tier pass).
# ---------------------------------------------------------------------------
if [ -n "$grade_log" ]; then
  if [ ! -f "$grade_log" ]; then
    fail "no log at $grade_log"
    exit 1
  fi
  say "--- grading a captured log: $grade_log (tier=$tier) ----------------"
  grade_common "$grade_log" "graded"
  say ""
  say "-----------------------------------------------------------------------"
  say "RESULT: $pass_count passed, $fail_count failed, $warn_count warnings"
  [ "$fail_count" -gt 0 ] && { say "CHECKLIST: FAILED"; exit 1; }
  say "CHECKLIST: PASSED"
  exit 0
fi

run_pass "$tier" "$duration" "primary-$tier"
grade_common "$out_dir/primary-$tier.log" "$tier"

if [ "$single_tier" -eq 0 ] && [ "$tier" != "minimal" ]; then
  run_pass "minimal" "$short_duration" "minimal"
  grade_common "$out_dir/minimal.log" "minimal" "minimal"
  # Cross-run tier evidence: both pipelines were really drawn.
  if grep -qF "blur=dual-kawase" "$out_dir/primary-$tier.log" && \
     grep -qF "blur=none" "$out_dir/minimal.log"; then
    pass "tier switch: dual-kawase at $tier and no blur at minimal across runs"
  else
    warn "tier switch: pipeline markers were not both present (no client mapped?)"
  fi
  if grep -qF "AETHER_COMPOSITOR_EFFECT_TIER_SWITCH:" "$out_dir/primary-$tier.log"; then
    say  "      runtime tier switch observed: $(grep -m1 'EFFECT_TIER_SWITCH:' "$out_dir/primary-$tier.log")"
  fi
fi

# ---------------------------------------------------------------------------
# Summary.
# ---------------------------------------------------------------------------
say ""
say "-----------------------------------------------------------------------"
say "RESULT: $pass_count passed, $fail_count failed, $warn_count warnings"
say "logs  : $out_dir"
say "Attach $out_dir/*.log to docs/2026/11/27/results/ (or the day's results dir)"
say "as the D6 evidence for the run."
if [ "$fail_count" -gt 0 ]; then
  say "CHECKLIST: FAILED"
  exit 1
fi
say "CHECKLIST: PASSED"
exit 0
