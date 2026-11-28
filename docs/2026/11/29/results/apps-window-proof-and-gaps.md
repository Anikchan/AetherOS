# Apps — multi-app window proof, and the two weakest default-app gaps closed (2026-11-29)

Mission: (1) prove the app-window path against the compositor **per app**, not
per crate, with a Linux-gated integration test; (2) close the two weakest
remaining default-app gaps, citing the acceptance-table rows that prove they
were weak; (3) keep every app test and `--render` output green and
`cargo check --workspace` clean.

Status: **all three parts done and verified in this session**, including a real
Linux runtime run of the window tests inside a `rust:1.100-bookworm` container
(no GPU, no GUI server), a real-poppler run of DA-AC-05 and a real-GStreamer run
of DA-AC-06. Two shipping bugs were found by those real-tool runs and fixed.

## 1. The app-window proof is now per app, not per crate

Before: `apps/files/tests/window_wayland.rs` held the whole harness and proved
one crate. A feature set was not covered: nothing proved that a *second* app's
Slint scene maps a window, and the assertion stopped at "some window exists"
(no geometry, no attribution of the log lines to the client under test).

After:

| Path | Purpose |
| --- | --- |
| `apps/window-harness/` (new crate, `aether-app-window-harness`, test-only) | The harness extracted from the Files test: private `0700` `XDG_RUNTIME_DIR`, headless `aether-compositor`, app launched with **no flags** (`--launch` path), poll for markers, fail with both logs |
| `apps/files/tests/window_wayland.rs` | Thin test: `verify_app_window("aether-files", CARGO_BIN_EXE_aether-files)` |
| `apps/text/tests/window_wayland.rs` (new) | Same for `aether-text` — the editor surface |
| `apps/calculator/tests/window_wayland.rs` (new) | Same for `aether-calculator` — a 420×720 fixed-size keypad window |
| `Cargo.toml` | `apps/window-harness` added to `members` |
| `apps/{files,text,calculator}/Cargo.toml` | `aether-app-window-harness` as a dev-dependency |

The harness asserts, per app, on one uninterrupted compositor session:

1. `AETHER_COMPOSITOR_BACKEND: headless` — no DRM, no GPU, no seat;
2. `AETHER_COMPOSITOR_XDG_TOPLEVEL` — the app negotiated xdg-shell;
3. `AETHER_COMPOSITOR_WM_WINDOW` — the WM placed the window, **and** the parsed
   `rect=x,y,WxH` is non-empty and fits inside the primary output's
   `logical=WxH` (a window placed off-screen would be invisible on the device
   even though every marker fired);
4. `AETHER_COMPOSITOR_CLIENT_MAPPED` — a real `wl_shm` buffer was committed
   (softbuffer → Wayland);
5. the app process is **still alive** after mapping (a window that closes
   immediately would flash and disappear).

Each app gets its own compositor and its own log, so the markers are attributed
to the client under test by construction (the compositor names the client index
in `XDG_TOPLEVEL client=N`, which is connection-order dependent and therefore
not usable as app identity).

Display size: the headless compositor advertises its fixed two-monitor HiDPI
layout (1920×1080 at 1× and 2880×1800 at 1.5×); the WM's floating default is 60 %
of the primary logical size, i.e. 1152×648 at (384,216). The test asserts the
app's window fits that output and does not require or set any other size, so
nothing had to be pinned to 1280×800.

`DISPLAY` is removed from the child environment so winit cannot choose its X11
half on a host that happens to export one; `SLINT_BACKEND` is removed so a
testing backend from the developer's shell cannot leak in.

Off Linux the harness prints a `SKIP` line naming the app and the binary it
would have run, and returns `None` — the tests stay green on the macOS dev host.

### Linux runtime proof (executed in this session)

No GUI server, no GPU, no DRM:

```bash
docker run --rm -v "$PWD":/work -w /work \
  -e PATH=/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
  -e CARGO_TARGET_DIR=/tmp/target rust:1.100-bookworm bash -c '
    apt-get update -qq && apt-get install -y -qq --no-install-recommends \
      libxkbcommon-dev libfontconfig1-dev libfreetype-dev pkg-config \
      fonts-dejavu-core libwayland-dev poppler-utils >/dev/null
    cargo build -j1 -p aether-compositor --bin aether-compositor
    cargo test -j1 -p aether-files -p aether-text -p aether-calculator \
      --test window_wayland -- --nocapture'
```

<!-- LINUX-RUN-EVIDENCE -->

Result of that exact run (rustc 1.100.0, compositor linked in 45.48 s):

```text
MAPPED aether-calculator: toplevel + wm window + shm buffer, rect=384,216 1152x648 on (1920, 1080)
test launched_calculator_opens_a_toplevel_on_headless_wayland ... ok
test result: ok. 1 passed; 0 failed; ... finished in 0.30s

MAPPED aether-files: toplevel + wm window + shm buffer, rect=384,216 1152x648 on (1920, 1080)
test launched_files_opens_a_toplevel_on_headless_wayland ... ok
test result: ok. 1 passed; 0 failed; ... finished in 0.18s

MAPPED aether-text: toplevel + wm window + shm buffer, rect=384,216 1152x648 on (1920, 1080)
test launched_text_opens_a_toplevel_on_headless_wayland ... ok
test result: ok. 1 passed; 0 failed; ... finished in 0.18s
```

The compositor log behind the Files case (trimmed to the proof lines):

```text
AETHER_COMPOSITOR_BACKEND: headless
AETHER_COMPOSITOR_OUTPUT: name=aether-headless-0 mode=1920x1080 scale=1 logical=1920x1080 position=0,0
AETHER_COMPOSITOR_OUTPUT: name=aether-headless-1 mode=2880x1800 scale=1.5 logical=1920x1200 position=1920,0
AETHER_COMPOSITOR_OUTPUT_COUNT: 2
AETHER_COMPOSITOR_SOCKET_READY: wayland-0
AETHER_COMPOSITOR_XDG_TOPLEVEL: output=aether-headless-0 client=0
AETHER_COMPOSITOR_WM_WINDOW: id=0 workspace=0 output=aether-headless-0 mode=floating rect=384,216,1152x648
AETHER_COMPOSITOR_WM_CONFIGURE: id=0 size=1152x648
AETHER_COMPOSITOR_CLIENT_MAPPED
AETHER_COMPOSITOR_FRAME: n=1 time_ms=173 damage_rects=1 damage_px=746496 windows=1 tier=full est_ms=0.813
```

That is the whole chain the first graphical boot needs: a compositor with no
GPU and no seat, a real client window negotiated over xdg-shell, a WM placement
inside the output, and a `wl_shm` buffer that the compositor composited
(746 496 damaged pixels = 1152×648, the app's window).

### Also exercised by the project's own CI gate

The same tests are picked up by `cargo test --workspace --all-targets` on the
`ubuntu-latest` runner. CI run [46197990808](https://github.com/Anikchan/AetherOS/actions/runs/46197990808)
(commit `de58ba7`) reports:

```text
Running tests/window_wayland.rs (aether-calculator)
test launched_calculator_opens_a_toplevel_on_headless_wayland ... ok
Running tests/window_wayland.rs (aether-files)
test launched_files_opens_a_toplevel_on_headless_wayland ... ok
test a_200_page_pdf_opens_and_searches_with_real_poppler ... ok      (SKIP: no poppler on the runner)
test the_player_plays_one_file_per_base_codec_with_real_gstreamer ... ok (SKIP: no GStreamer on the runner)
```

`aether-text`'s window test did **not** run in that CI job: `cargo test` stops at
the first failing test target, and the shell's layer-surface target failed
earlier in the run (three shell tests, already red on the two commits before
this one — another session's area). The Text window proof in this document is
therefore the container run above; it will run in CI as soon as that target is
green. Neither `pdf_real` nor `real_tools` is red on the runner, they print
`SKIP` there.

## 2. Gap 1 — DA-AC-05 (Documents): the only acceptance row still "Blocked" on tooling

Evidence from `docs/2026/11/17/os-addendum-1/F8-default-apps.md` §6:

> | DA-AC-05 | Documents opens a 200-page PDF and searches it | **Blocked** — the poppler adapter is implemented and reports `NotAvailable` when `pdftoppm`/`pdftotext` are missing; no PDF tooling on the dev host |

That row was weak for a specific reason: the adapter had only ever been tested
against **fabricated** `pdfinfo`/`pdftotext`/`pdftoppm` scripts on a temporary
`PATH` (`apps/documents/tests/pdf.rs`), so the command lines were never run
against a real poppler.

`apps/documents/tests/pdf_real.rs` (new) closes that: it generates a valid
200-page PDF 1.4 in pure Rust (no fixture binary in git, one searchable marker
on page 150), opens it through `DocumentsController` with the **real** poppler
adapter, and asserts page count 200 from `pdfinfo`, the page list, the first
page rendered and decoded by `pdftoppm`, exactly one search hit on page 149
(zero-based) for the marker, and page 150 rendered after the jump. It prints a
`SKIP` line when poppler is absent, so a host without poppler stays green.

### The bug it found (fixed)

Real poppler appends the page number with a **document-dependent** zero pad: a
3-page file gives `prefix-1.png`, a 200-page file gives `prefix-001.png`. The
adapter looked for `prefix-1.png` / `prefix-01.png`, so **every PDF with ten or
more pages rendered nothing** — the page area stayed empty and the status line
reported "poppler produced no image". The fake three-page fixture could never
show it.

Fix (`apps/documents/src/pdf.rs`): `pdftoppm` is now called with `-singlefile`,
which writes exactly `<prefix>.png` regardless of page count; the padded
`-<page>` names stay as fallbacks, now including three digits. The unit test
asserting the command line and the fake `pdftoppm` script were updated with it.

## 3. Gap 2 — DA-AC-06 (Player): the other "Blocked" row

Evidence from the same table:

> | DA-AC-06 | Player plays the test files for each supported format | **Blocked** — GStreamer is not installed on the dev host; transport/playlist logic is tested with the mock engine |

Same weakness: `GStreamerEngine` and `GstDiscoverer` had only been exercised
against fabricated `gst-play-1.0` / `gst-discoverer-1.0` scripts.

`apps/player/tests/real_tools.rs` (new) closes it. For every codec family the
base image ships (`aether_media::BASE_AUDIO_CODECS` = WAV/PCM, FLAC, Vorbis,
Opus, MP3 and `BASE_VIDEO_CODECS` = VP8, Theora): it builds a real fixture with
`gst-launch-1.0`, probes it with the real `gst-discoverer-1.0` through
`GstDiscoverer` (duration > 0, expected caps, `analysis_failed == false`, no
restricted codec, codec policy `Allowed`), then plays it with the real
`gst-play-1.0` through `GStreamerEngine` and requires the pipeline to exit 0.

The only substitution is the sink: the test `PATH` carries a two-line wrapper
that appends `--audiosink=fakesink --videosink=fakesink` and records the exit
status, because a dev host or CI runner has no audio device. Demux, decode and
the pipeline are the real ones; a missing codec makes the wrapper record a
non-zero status and the test fails with the player's own log. When GStreamer is
absent the test prints a `SKIP` line.

### The bug it found (fixed)

Real `gst-discoverer-1.0 -v` prints stream lines **with a stream index**:

```text
  audio #0: audio/x-wav
  video #0: video/x-h264, profile=(string)high
```

`parse_discoverer` only accepted `audio:` / `video:` with no index, so on a real
file it returned **no caps at all**. Consequence in shipping code: the codec
policy never saw a stream, so a real H.264/AAC file would not show the "needs
the optional codec bundle" message — it would just fail inside the pipeline
(P0-T03 policy silently bypassed). The fake scripts in the tests happened to use
the un-indexed shape, which is why it was never caught.

Fix (`apps/player/src/codec.rs`): a single `stream_caps` helper accepts both
shapes (`audio:` and `audio #N:`) and deliberately rejects tag lines such as
`audio codec: MPEG-4 AAC` (a property of the stream, not a stream). The same
helper drops the `streamheader=(buffer)< … >` codec blob — the 4 KB Theora
header was otherwise carried into `MediaInfo`, the UI and every log line.
Regression test `real_gst_discoverer_indexed_stream_lines_are_parsed` pins the
real output shape, including the H.264 + AAC restricted-codec path.

## 4. Verification (this session)

| Check | Command | Result |
| --- | --- | --- |
| Workspace type-check | `cargo check --workspace --all-targets` | ok, no errors |
| App window tests, macOS | `cargo test -p aether-files -p aether-text -p aether-calculator --test window_wayland` | 3 passed (each prints its `SKIP` line) |
| App window tests, Linux (container, headless) | see §1 | 3 passed: calculator 0.30 s, files 0.18 s, text 0.18 s |
| App window tests, Linux (project CI, `ubuntu-latest`) | CI run 46197990808, commit `de58ba7` | calculator + files green; text not reached (the run stops at the previously-red shell target), see §1 |
| Documents | `cargo test -p aether-documents` | 19 lib + `pdf` + `pdf_real` + `launch` + `ui` passed |
| Player | `cargo test -p aether-player` | 20 lib + `codec` + `real_tools` + `launch` + `transport_edges` + `ui` passed |
| All app crates | `cargo test -p aether-archive -p aether-browser -p aether-calculator -p aether-calendar -p aether-documents -p aether-files -p aether-images -p aether-player -p aether-terminal -p aether-text -p aether-taskmanager -p aether-launcher-registry -p aether-app-window-harness` | all green |
| `--render` for 11 apps | `./target/debug/aether-<app> --render /tmp/aether-render-1129` | every marker present: files 1200×800, text 1200×800, calculator 420×720, images, documents (+page 2), player, terminal, calendar (week + clock), archive, browser, activity manager (details + services) |
| Launch handshake | `./target/debug/aether-<app> --launch-check aether-<app>` | `AETHER_LAUNCH aether-<app>`, exit 0 for files/text/calculator/documents/player |

## 5. Risks

- **Real-tool tests are host-gated**: DA-AC-05/06 evidence above was produced on
  this macOS host with poppler 26.11 and GStreamer 1.28.9 from Homebrew. The same
  two tests also ran (DA-AC-05) or skipped (DA-AC-06) in the Linux container —
  the Linux run of `pdf_real` was cut short by the Docker VM running out of disk
  while linking the Documents binary (`No space left on device`), not by a test
  failure, so **the real-poppler evidence in this document is the macOS run**.
  poppler's `-singlefile` and its text layout are the same on GNU/Linux, but that
  specific run is not claimed. On the CI runner (`ubuntu-latest`) neither poppler
  nor GStreamer is installed by default, so `pdf_real` and `real_tools` print
  `SKIP` there. Adding `poppler-utils` and `gstreamer1.0-tools
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly`
  to the workflow's "Install system dependencies" step would make them run;
  `.github/workflows/ci.yml` is another session's territory, so this is handed
  over rather than edited.
- **Docker daemon limits**: the first container run was OOM-killed while linking
  three Slint binaries in parallel (`ld terminated with signal 9`) on a 4 GB
  daemon, and the second run hit the VM's disk limit after the tests had passed.
  The recorded window run uses `-j1`. CI's `ubuntu-latest` runner has more of
  both and built these binaries on the previous commit.
- **fakesink substitution**: the player test proves demux/decode/playback-order
  against real GStreamer, not audible output on the device (that is the
  device-gated part of DA-AC-06). A sink that cannot open is the one class of
  failure it cannot see.
- **The window harness needs a compositor that advertises `Argb8888` shm**;
  unchanged from 2026-11-28, still true for the DRM backend.
- **No seat in headless mode**: the harness proves mapping, not input into app
  windows; keyboard/pointer into an app needs `AETHER_COMPOSITOR_INJECT_KEYS`
  or the DRM backend.

## 6. What remains device-gated

- `DA-AC-09` (cold launch ≤ 500 ms) and `DA-AC-10` (0 MB / 0 % CPU when closed):
  need the Dell.
- `DA-AC-06` audible playback and `DA-AC-07` real clipboard (needs the shell
  host's Slint `Platform` clipboard hooks, not an app change).
- App windows on the real DRM session (the harness runs the headless backend;
  the DRM path is covered by the compositor's own tests).

## 7. Rows for the coordinator to flip in `F8-default-apps.md` §6

Outside this session's territory (`apps/**` plus this file), so the exact
replacement text is recorded here:

- `DA-AC-05` → **Pass (headless, 2026-11-29)** — `apps/documents/tests/pdf_real.rs`
  generates a 200-page PDF, opens it with real poppler (`pdftoppm`/`pdftotext`/
  `pdfinfo`), asserts 200 pages, one search hit on page 150 and both pages
  rendered; found and fixed the missing `-singlefile` (any PDF with ≥ 10 pages
  rendered nothing).
- `DA-AC-06` → **Pass (headless, 2026-11-29, real GStreamer 1.28)** —
  `apps/player/tests/real_tools.rs` generates, discovers and plays one file per
  base codec (WAV, FLAC, Vorbis, Opus, MP3, VP8, Theora) through the real
  `gst-play-1.0`/`gst-discoverer-1.0`; found and fixed the discoverer parser that
  ignored `audio #0:` lines (the codec policy never saw a real stream).
  Audible output on the device stays open.
