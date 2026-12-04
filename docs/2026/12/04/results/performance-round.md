# Performance round: software baseline vs hardware GL

- Date: 2026-12-04/05
- Software image: CI build `47398045414` (`cc0e36a`), sha `a915544b…`, 134 MB
- Hardware-GL image: local Buildroot build on the Dell (LLVM 21 + Mesa iris),
  sha `fa52cb75…`, 287 MB raw

## Software baseline, measured on the Dell (`aether-agent` + `aether-metrics`)

```
AETHER_METRICS tier=minimal frames=66 windows=0 shell_restarts=0 gate_healthy=1
AETHER_METRICS slow_frames=3 slow_over_200_ms=2 worst_frame_ms=444.4
R16 opening an app           PASS  worst_frame_ms=183.0   (was 370.8 before the window-frost skip)
R17 opening the spotlight    FAIL  worst_frame_ms=372.7
R18 pointer with a panel open FAIL worst_frame_ms=414.8
R01 pointer latency          FAIL  2 slow frames, presents=3 (summary-window read)
```

Ten of eighteen agent checks pass on this image: dock click → app, typing into the
app, right-click context menu, tray panel, click-outside dismiss, idle frames,
health gate, failsafe boot order, freezer, and **app-open latency** (R16, under
the 200 ms bar for the first time).

## Hardware GL: the compositor is fast, the shell binary is not compatible

The same agent run on the local hardware-GL image could not test the desktop,
because the shell never started:

```
aether-shell-host: /usr/bin/aether-shell: /lib64/libm.so.6: version `GLIBC_2.43' not found
```

The Rust binaries were built on the Dell's **Ubuntu 26.04 (glibc 2.43)**, but the
image ships Buildroot's older glibc. The compositor binary that *did* run shows
what hardware GL buys:

```
AETHER_COMPOSITOR_PRESENT_SUMMARY: presents=21 fps=1.5 avg_render_ms=0.6 max_render_ms=0.7
AETHER_COMPOSITOR_IDLE: idle_pct=99.2 frames=99
AETHER_COMPOSITOR_DRM_RENDERER: backend=gles render_formats=234   (softpipe: 50)
```

**0.6 ms per frame, 99 % idle** — against 370–420 ms on softpipe. The GPU path
works on the Iris Xe; only the build host's glibc blocked the desktop.

## What this means

1. The remaining stall is exactly the software rasteriser, not the shell or the
   compositor logic (window frost, chrome frost, per-row damage and the crash
   fixes are all in and measurable).
2. Hardware GL needs the Rust binaries built against a glibc **no newer than the
   image's**. The CI does this on ubuntu-22.04 (glibc 2.35) and its image works;
   the local Dell build cannot, because Ubuntu 26.04 is too new.
3. Two clean routes: (a) run the LLVM/Mesa build on a machine with an older
   glibc (container `ubuntu:22.04` on the Dell, or a larger CI runner), keeping
   the CI-built binaries; (b) teach `post-build.sh` to reuse CI-built binaries
   and rebuild only Mesa locally.

## Build notes from this round (so the next session does not repeat them)

- Exact-key cache only: a `restore-keys` prefix restored an old hardware-GL tree
  into software-only builds (207 MB vs the 134 MB budget).
- Local Buildroot on Ubuntu 26.04 needs `HOSTCC=gcc-12 HOSTCXX=g++-12` (host-m4
  1.4.20 fails on GCC 15) and
  `HOST_SYSTEMD_CONF_ENV="CFLAGS=-Wno-error=override-init"` (systemd 257).
- `post-build.sh`'s cargo build on a 26.04 host produces glibc-2.43 binaries that
  the image cannot run — the shell fails with the error above.
