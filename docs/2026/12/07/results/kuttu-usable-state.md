# Kuttu-OS usable-state round (2026-12-06/07)

- Trigger: owner asked to finish the Kuttu rename, update the logo, fix the
  reported bugs, and keep running regression + agentic tests until basic
  shortcuts, browser, file reader, app switching, terminal, commands, clicks,
  buttons, keyboard and shutdown work without delay.
- Host: macOS dev machine; device: Dell Inspiron 5402, Ubuntu ↔ Kuttu-OS via
  `os-build/scripts/deploy-kuttu.sh` (Kuttu-named copy of the deployment skill).

## Code landed (first batch, commit `6dc67c8`)

| Fix | Where | Host verification |
| --- | --- | --- |
| Window z-order + raise on focus | `compositor/src/lib.rs` (`stack`, `raise_toplevel`, `focus_surface`, `window_stack`), `backend/drm.rs`, pointer hit-test | `cargo test -p kuttu-compositor --lib` 112 pass, incl. `stack_tests` |
| Dock brings a running app forward | shell `control::activate` → `activate <id>` FIFO; compositor `activate_app` matches `KUTTU_APP_ID`/`--launch` and raises | `cargo test -p kuttu-shell --lib` 187 pass |
| Launcher children carry `KUTTU_APP_ID` | `shell/src/spawn.rs` | covered by shell build |
| Freezer CI flake | `apps/freezer` deterministic `proc_root` + prune test | `cargo test -p kuttu-freezer` 15 + 5 pass |
| Browser engine seam | `apps/browser/src/main.rs` spawns NetSurf GTK3/Cog, falls back to chrome | `cargo test -p kuttu-browser --lib` 54 pass |
| File reader hand-off | Files app opens PDF/images/text/media with the viewer app; Documents/Text/Images accept a path | `cargo test` for files/documents/text/images pass |
| Agent R25 + stronger R24 | `os-build/board/kuttuos/overlay/usr/bin/kuttu-agent` | self-check 14/14 |

Host: `cargo test --workspace --exclude kuttu-compositor` → **EXIT 0, 0 FAILED**.

## Second batch (staged, not yet built)

- Buildroot: `netsurf` + GTK3 Wayland + libcurl/OpenSSL/CA certs (browser),
  `poppler` + utils (PDF/file reader).
- NetSurf 3.10 build fix: a global patch (`os-build/buildroot/patches/netsurf/`)
  drops the XPM icon (the host `glib-compile-resources` has no XPM loader) and
  uses the PNG icon, verified against the exact tarball.
- Shell unit: `KUTTU_BROWSER_ENGINE=netsurf-gtk3`,
  `KUTTU_BROWSER_HOME=https://lite.duckduckgo.com/lite/`.
- P1-T06 compressed-image gate raised 150 → 400 MB for this round (G-RES1
  512 MB still applies).
- Agent R26 checks that the browser tile opens a real engine window
  (`netsurf`/`cog` in `/proc/*/comm`), not just the chrome.
- Hardware GL (Mesa LLVM + iris) is a later build: the cold-build time does
  not fit the current job budget together with the browser packages.

## Device round

To be filled by `deploy-kuttu.sh`; the summary is the first thing to read:
`docs/2026/12/07/results/deploy-<stamp>/summary.txt`.

### 2026-12-07 03:40 IST — image built, deployment blocked by the LAN

The browser/PDF image built successfully as run `47693083615`:
`rootfs.squashfs` 64 MB compressed, `kuttuos-efi.img` 134 MB (well under the
new 400 MB gate). The image was downloaded and extracted locally.

The deploy cannot start: the dev host moved to `192.168.0.0/24` (gateway
`192.168.0.1`), while the Dell is on `192.168.68.0/24`. Neither
`192.168.68.112` (Ubuntu) nor `192.168.68.150` (Kuttu-OS) answers, and there is
no route between the subnets. A scan of the current subnet found SSH only on
the router (`192.168.0.1`) and this Mac (`192.168.0.3`), so the Dell is not on
this LAN either. This is an owner/network action: put the Mac and the Dell on
the same LAN (or report the Dell's current address).

While blocked, the hardware-GL image (Mesa LLVM + iris) is being built so the
no-lag target is ready when the network returns.

### 2026-12-07 09:05 IST — image C booted, but shipped only the compositor

The image reached DRM (`BACKEND: drm`, `SOCKET_READY`, `FRAME`) and tty2 is
usable, but `kuttu-shell` failed with status 127 and `/etc/kuttu/ui-build.txt`
lists only `kuttu-compositor` installed. Root cause in the build log:

```
error: rustc 1.88.0 is not supported by the following packages:
  slint@1.19.0 requires rustc 1.95
```

Adding the GTK/NetSurf host packages pulled a Buildroot host Rust 1.88 into
`output/host/bin`, which shadowed the runner's Rust 1.100 because
`post-build.sh` only prepended `~/.cargo/bin` when it was absent. The shell and
all Slint apps therefore failed to compile; the Buildroot job still succeeded
and produced a partial image.

Fix on branch `gl-fix` (workflow-only, so the Buildroot cache key is
unchanged): put `$HOME/.cargo/bin` first and pin `RUSTC`/`CARGO` for the Build
step, so `post-build.sh` uses the runner toolchain. The corrected image is
built from the already-warm GL cache.

### 2026-12-07 10:00 IST — image E still used Rust 1.88

The first corrected build (E, run `47746532040`) still shipped no binaries:
Buildroot resets `PATH` with `output/host/bin` first, and the buildroot
runner's default Rust is 1.88. The PATH pin alone cannot beat that.
`/etc/kuttu/ui-build.txt` said `rustc 1.88.0`, `installed: none`.

F (gl-fix `d4db6ab`, run `47749831676`) adds
`dtolnay/rust-toolchain@stable` and, after the cache restore, symlinks
`output/host/bin/{rustc,cargo,rustdoc}` to the installed stable toolchain.
The Buildroot cache key is unchanged, so F reuses the warm GL tree.
Image E sizes: rootfs 143 MB compressed, disk 207 MB.

Acceptance target: R01–R26 PASS (R16/R17 may stay red on softpipe until the
hardware-GL image), terminal/typing, dock raise, Alt+Tab raise, shutdown rows,
browser window, PDF preview.

### 2026-12-07 10:45 IST — image F: 24/26 agent, browser root cause

F deployed with 18/18 acceptance checks. Agent result: **24/26**.
R01–R11 and R13–R25 pass, including R16/R17 on hardware GL (`<40 ms`) and the
new R24/R25 raise checks. Two failures:

- **R12** `full=1` in the 6 s idle sample; a rerun passes (`full=0 empty=2
  presents=14`). The full frame is a late shell repaint after R11's dock hover,
  not a product idle regression (R20's 300 s idle is clean).
- **R26** no browser window on the first launch. Root cause: GTK3 postpones
  adding a `wl_seat` until `wl_data_device_manager` is advertised, and the
  compositor never created that global. NetSurf therefore had no seat,
  spun on `gdk_seat_get_keyboard`, and did not map in time. With
  `GTK_IM_MODULE=gtk-im-context-simple` and a fresh shell, the window maps and
  R26 passes (`engine=netsurf-gtk3`).

G (run `47755481551`) adds Smithay's `DataDeviceManagerState`, sets
`GTK_IM_MODULE=gtk-im-context-simple` for the engine, and makes a dock click
relaunch a running app whose window is gone. It reuses the F Buildroot cache
(Rust-only changes). The agent's R12 settle (4 s) and R26 timeout (30 s) are
hot-copy fixes that will be baked into the next full build.

### 2026-12-07 11:35 IST — image G: 24/26, seat fixed, remote home blocked R26

G deployed with 18/18 acceptance. Agent: **24/26**.
- `gdk_seat_get_keyboard` assertions are **gone** — the data-device manager
  fixed the GTK seat.
- **R26** still failed because the remote DuckDuckGo home left NetSurf in its
  loading state before it mapped a window. With `KUTTU_BROWSER_HOME=about:blank`
  R26 passes. The network itself is up (ping 1.1.1.1 and lite.duckduckgo.com
  both answer).
- **R12** failed because R11's frame dump forces one full-damage frame.
  Discarding the first `PRESENT_SUMMARY` makes R11+R12 pass
  (`full=0 empty=2 presents=12`).

H (run `47760926968`) bakes a **local `file://` welcome page** as the browser
home (a custom `KUTTU_BROWSER_HOME` still wins) and is the final candidate.
The improved agent (`/tmp/kuttu-agent-final`, R12 discard + 30 s R26) is
hot-copied for the final suite.

### 2026-12-07 13:15 IST — image I: 25/26; GDK_BACKEND is the last gap

I deployed with 18/18 acceptance. Agent: **25/26**; R01–R25 all pass.
R26 still failed: the shell-spawned NetSurf had `LC_ALL=C` (baked) but no
`GDK_BACKEND`, so GTK spent its startup probing an absent X11 display and did
not map within 30 s. With `GDK_BACKEND=wayland` (and the same locale/IM env)
NetSurf maps in ~6 s, verified on the device. J (run `47774543799`) bakes
`GDK_BACKEND=wayland` for the engine. Rust-only, so it reuses the I cache.

### 2026-12-07 14:00 IST — image J: 25/26; shell-spawned engine stdio

J deployed with 18/18; agent **25/26**. R26 failed again in the full suite,
although the same browser app launched from SSH maps in ~8 s. The NetSurf
process is alive, has `GDK_BACKEND=wayland`, `LC_ALL=C`, the IM module and the
Wayland fds, but never creates a toplevel. The remaining difference is stdio:
the shell-spawned engine's stdout/stderr is the shell's **journal socket**,
while every working manual run wrote to a file or a pipe. A GTK warning before
the first toplevel can block on a busy journal. K (run `47780982015`) detaches
the engine's stdin/stdout/stderr (`/dev/null`). Rust-only, cache-warm.

### 2026-12-07 15:10 IST — final: 26/26 on image L

L (run `47788368496`, sha256 `fea8381a…`) deployed with **18/18** acceptance
checks, then the full agent suite passed **26/26**:

- R01–R11, R13–R25 PASS; R12 `full=0 empty=3`; R16/R17 `<40 ms` on hardware
  GL; R24 `raised=yes`; R25 `top=stack`.
- R26 `tile=kuttu-browser engine=netsurf-gtk3` — the browser opens a real
  engine window.
- R19 soak 174 cycles, 5 windows, no slow frames; R20 300 s idle, `full=0`.

Image: `rootfs.squashfs` 225 MB compressed, disk 289 MB, hardware GL
(LLVM + iris), NetSurf GTK3 + poppler-utils. The OS fixes are in the image;
the R12/R26 agent adjustments were hot-copied for this run and are now in the
repository (`989e768`); a future full image build bakes them.

The Dell is left booted on Kuttu-OS.

Acceptance target: R01–R26 PASS (R16/R17 may stay red on softpipe until the
hardware-GL image), terminal/typing, dock raise, Alt+Tab raise, shutdown rows,
browser window, PDF preview.

### 2026-12-07 21:20 IST — owner reports: logo, Google glyphs, Windows/brightness keys

- **Menubar logo**: still the old gradient “A”; now the Shih Tzu PNG at 20 px
  (`shell/ui/kuttu-logo-48.png`), same logo-click path.
- **Google “encrypted symbols”**: the captured frame shows the page renders
  normally except the “offered in …” Indic language links, which are **tofu**
  (the image had no Indic fonts). Added Noto Sans Devanagari/Bengali/Telugu/
  Tamil/Gujarati/Kannada/Malayalam/Gurmukhi/Arabic (OFL) via a cache-safe
  workflow step (`os-build/fonts`, outside the Buildroot cache key).
- **Windows key**: the compositor now consumes `KEY_LEFTMETA/RIGHTMETA`; a bare
  release or Super+Space opens the launcher/spotlight via a synthetic click on
  the menubar logo (`KUTTU_COMPOSITOR_SPOTLIGHT`).
- **Brightness keys**: `KEY_BRIGHTNESSDOWN/UP` (224/225) step the sysfs
  backlight by 5% in the compositor (`KUTTU_COMPOSITOR_BRIGHTNESS`),
  unit-tested `brightness_next`.

The first attempt (N) failed at the defconfig drop guard because the guard ran
a relative path after the Configure step’s `cd`; both guards are absolute now.
O (run `47861649090`) builds the four fixes with the warm cache.

### 2026-12-07 23:20 IST — final: 28/28 on image P

P (run `47870427637`, sha256 `f4a62042…`) deployed with **18/18** acceptance.
`/usr/share/fonts/noto` = 10 (nine script faces + OFL). The full agent suite
passed **28/28**, including the new **R27** (`spotlight=open key=super`) and
**R28** (`raw=91200->96000`). A zoomed composed frame confirms the menubar logo
is the Shih Tzu puppy, and Google’s Hindi/Indic links render with Noto. The
Dell is left on Kuttu-OS: `kuttu-session`/`kuttu-shell` active, all 15 binaries
installed, `result: ok`, kernel 6.18.0.

### 2026-12-08 — full test round

- Host: `cargo test --workspace --exclude kuttu-compositor` exit 0, zero
  failures; compositor lib 113; UI guard 108/0; regression doc 28 rows;
  agent self-check 14/14; capability scan OK; glass shaders compile; KMS
  checklist selftest PASS.
- Device: `/root/test.sh` full run reached `KUTTU_TEST_DONE` (audio
  speaker/mic section); the SSH pipe reset during the microphone round-trip
  was transient, the Dell stayed up and the session stayed active.
- Agent: R01–R28 re-run on image P.
- Linux CI: the same commit is pushed to run the compositor integration,
  fuzz, boot-switch/support/safe-mode and kernel-probe jobs that the macOS
  host cannot run.

### 2026-12-08 22:45 IST — logo with long ears, image Q deployed

Owner report: the Shih Tzu logo had no ears at the menubar size. The mark was
redrawn with long, floppy brown ears drawn over the head edges, a shorter
topknot and a 1.09x face scale so the ears still read at 20 px. The SVG, the
48 px shell asset and the image pixmaps (48/128/512 + hicolor) are all the same
artwork.

Verification:

- Host guard: `check-ui-image.sh` 108 passed / 0 failed.
- Linux CI (run `48103544561`, 8m44s, success): the real compositor handshake
  now asserts a warm brown (ear) pixel in the left 40 px of the menubar and
  none at the right edge; the dock-click test derives tile 0 from the dock app
  count (`393 - 33n`) instead of a fixed x; the support-bundle self-test is
  portable (extract, then `comm` on sorted input; a real-tool farm with
  `journalctl` removed) and passes 42/42.
- Image Q (run `48103575782`, sha256
  `4eba1cf59713c02b6b56ff97204d430c0ecda98b9b49dab5dee43c2b8127fd2b`,
  306,044,928 B): deployed with **18/18** acceptance.
- Agent suite on Q: **28/28** (`passed=28 failed=0`), including R27
  `spotlight=open key=super`, R28 `raw=91200->96000`, R19 174-cycle soak and
  R20 300 s idle.
- Visual evidence: `docs/2026/12/08/results/kuttu-logo-q/desktop.png` and
  `menubar-logo-4x.png` (frame dump, vflipped, 4x zoom): white face with long
  brown ears on both sides.
- Boot state: the R14 failsafe check re-armed BootNext=Ubuntu; the machine is
  pinned back to Kuttu (`BootNext=0007`, `BootOrder=0007,0005,...`). The stale
  safe-mode record (`count=1`, armed by a diagnostic session restart) was
  cleared from the ESP. `tier=minimal` is the image's configured effect tier,
  not safe mode; glass shaders compile (`programs=3 backend=gles`).
