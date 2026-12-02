# The stall is measured: 370–420 ms per large element frame

- Date: 2026-12-02 evening, image `18d0ca3a` (build `46930309300`, commit `ef93b58`)
- Owner report: "OS still lags big times, specially after opening any app or even
  spotlight … it literally stops responding" · "opening any app is very slow and
  mouse pointer stops responding".

## The agent now measures exactly that (R16–R18, new this round)

```
FAIL  R16  opening an app does not stall the desktop      item=aether-files window=mapped worst_frame_ms=370.8 (>200)
FAIL  R17  opening the spotlight does not stall the desktop menu=open worst_frame_ms=369.6 (>200)
FAIL  R18  the pointer keeps presenting while a panel is open presents=7 worst_frame_ms=420.6 (>200)
```

And the compositor's own breakdown for the same boot:

```
FRAME_SLOW n=159 total_ms=379.9 damage_px=81792  layers=aether-shell-menubar,aether-shell-dock
FRAME_SLOW n=160 total_ms=420.6 damage_px=268800 layers=aether-shell-launcher
FRAME_SLOW n=161 total_ms=416.5 damage_px=8064   layers=none
```

`elements_ms=0.0–0.1` and `queue_ms=0.1`: **all the time is inside
`render_frame`**. The last line is the decisive one: an **8 064 px** frame costs
**416 ms**, so the cost is not this frame's damage.

## Why

1. **Frost is off at Minimal** (`frosted=0 frost_px=0`), so it is not the glass
   pass — that fix (`c50f458`, window frost skipped) is doing its job.
2. The remaining cost is the **KMS damage tracker's buffer-age replay**: a newly
   mapped or repainted element (a 1200×800 app = 960 k px, the 640×420 launcher
   = 268 k px) is replayed over the swapchain's slots, so one logical change
   rasterises the element two to three times. On softpipe that is ~0.4 ms per
   1 000 px → 370–420 ms per frame that carries a large element change. While
   that frame renders, the single-threaded compositor cannot process input: the
   pointer stops, exactly as reported.
3. An app that repaints continuously (Slint/winit commits a full buffer per
   paint) keeps that cost alive, which is why "after opening any app" the desktop
   feels wedged rather than recovering.

## What changed in this round

- window frost skipped at Minimal (`c50f458`)
- the agent grew R16 (app open), R17 (spotlight open) and R18 (pointer with a
  panel open) — each asserts no presented frame over 200 ms in the window
- the CI cache key got a version token and an unstamped restored tree is cleaned,
  so the size gate can pass again (`1017e1a`)

## What is still needed, honestly

The remaining 400 ms is per-pixel software rasterisation of large elements,
repeated by age replay. Nothing on the shell side fixes it:

1. **Hardware GL** (Mesa LLVM + iris) is the real fix; the two symbols are in the
   defconfig as a documented switch, but the CI job (2 cores) cannot build LLVM
   inside its budget — it needs a build on a bigger machine, e.g. the Dell's
   Ubuntu (4+ cores) with Buildroot run locally, then the same flash.
2. Until then, the practical mitigation is to keep large elements static: do not
   repaint an app window or the launcher unless something changed, and avoid
   animations in the apps (a per-app `ReusedBuffer`/damage-tracked repaint, which
   the winit backend does not expose the way the headless platform does).
3. A cheaper fallback worth measuring next: reduce the swapchain depth so the
   replay is 2× instead of 3× (~30 %), and/or lower the target frame rate while a
   large element is being composited.
