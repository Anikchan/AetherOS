# D6 — Feature documents synced with what the product does (2026-11-29)

- Date: 2026-11-29 (IST)
- Session: docs-sync subagent (territory: `docs/2026/11/16/os-project/features/**`
  and this file). No code, no `03-roadmap-plan.md`, no other session's D6.
- Scope: `F1 — Desktop Shell` (`features/01-desktop-shell.md`). The code and the
  D6 evidence were the source of truth; this prompt was not.

## 1. Why

The feature documents stopped matching the product: F1 still described five layer
surfaces, no rendering path, no app-window backend, and a boot story that ended
at "hardware-gated". The corrections below are each backed by a file in the tree
or by a D6 log, and the unverified list in §4 is as important as the corrections
— nothing here is claimed beyond what was checked.

## 2. Sources read (evidence, in the order used)

| Source | Used for |
| --- | --- |
| `docs/2026/11/27/results/shell-overlays-pacing.md` | nine surfaces, lazy overlays, `--host-plan`/`--host-check`, two buffers + `wl_surface.frame` pacing, idle/click/key transcripts |
| `docs/2026/11/27/results/shell-slint-layer-pixels.md` | rendering path (one scene → crops → premultiplied ARGB), sizes/margins, frame timings |
| `docs/2026/11/27/results/shell-keyboard-pointer.md` | evdev code fix, the `+8` XKB offset, `focus=`/`ring=`, pointer router |
| `docs/2026/11/27/results/apps-launcher-and-gaps.md` | `--launch <id>` / `--launch-check`, registry, Activity Manager |
| `docs/2026/11/28/results/app-window-backend.md` | winit/Wayland per crate, softbuffer → `wl_shm`, scoping, Linux test |
| `docs/2026/11/28/results/first-ui-boot.md` | first hardware boot, DRM build mandatory, tmpfiles log dir, rescue on tty1 |
| `docs/2026/11/28/results/deploy-20261128T172608Z/compositor-live.log` | the live DRM log: six surfaces configured, `CLIENT_MAPPED`, glass `ShaderCompileError`, shell-watchdog timeout |
| `docs/2026/11/28/results/boot-switch-ubuntu-aetheros.md` | one-shot `BootNext`, the ESP marker/mode rules, `aether.boot=stay` |
| `docs/2026/11/28/overnight-summary.md`, `morning-runbook.md` | software GL, HiDPI, tmpfs settings, tty2/SSH recovery |
| `docs/2026/11/28/results/defconfig-drops.md`, `docs/2026/11/27/results/ui-image-packaging.md` | no-LLVM gallium (`softpipe`), the disabled drivers |
| `docs/2026/11/29/results/*` | P9-T05 and P8-T04: unrelated to F1, read for completeness |
| `03-roadmap-plan.md` §progress log 2026-11-29 | watchdog (`iTCO_wdt`), failsafe fired on real firmware, page-flip timeout fix |
| Code: `shell/src/layers.rs`, `host.rs`, `wayland.rs`, `spawn.rs`, `shell/ui/surfaces.slint`, `apps/*/Cargo.toml`, `apps/launcher-registry/src/lib.rs`, `shell/Cargo.toml`, `os-build/post-build.sh`, `os-build/board/aetheros/overlay/etc/systemd/**`, `os-build/board/aetheros/overlay/usr/libexec/*.sh` | the facts themselves |

## 3. Corrections, one per claim

| File / section | Claim that was wrong or incomplete | Now | Backed by |
| --- | --- | --- | --- |
| `01-desktop-shell.md` §8 | "On Linux images the shell is built with `--features pam`" | Wrong: `os-build/post-build.sh` builds `cargo build --release -p aether-shell`, and `shell/Cargo.toml` has `default = []`, so the **image runs the salted-digest prototype**. PAM is opt-in and still the remaining device step. | `os-build/post-build.sh:213`, `shell/Cargo.toml:16-21` |
| §7 | "The on-device gate … is the layer-shell host from P3-T02 plus greetd/PAM" | The host landed 2026-11-28 and maps/paints on the image; the gate is now a clean on-device session plus the PAM build. | deploy log, §9 transcript below |
| §9 intro | "The shell's chrome (menu bar, dock, launcher, notifications, control centre)" | Nine surfaces: background + those five + lazy settings/overview/lock. | `shell/src/layers.rs::specs()` |
| §9 commands | "5 tests" for `--test layer_host` | 6 tests. | `grep -c '^#\[test\]' shell/tests/layer_host.rs` → 6 |
| §9 status | "the socket-level bind runs on the image because the development host has no `libwayland-client`" (open item) | The bind ran on the image on 2026-11-28; `--host-check` against that log exits 0 with six eager surfaces bound and configured at the expected sizes and three lazy ones `ok=true`. Transcript added. | §3.1 below |
| §9 (new 9.1) | No layer/anchor/zone/size table, no lazy contract, no `LAYER_REQUEST`/`LAYER_SURFACE` contract | Table of all nine surfaces (namespace, layer number, anchor bitfield, logical size, exclusive zone, top margin, keyboard interactivity 0/1/2), text-scale growth rules, lazy creation/unmap, both marker contracts and exit codes. | `layers.rs`, `host.rs::from_spec/negotiate`, `--host-plan` transcript |
| §12 status | "the layer-shell `Platform` that maps these surfaces on a real output … still need[s] the image" | It landed; what is still missing is the **compositor consuming `AETHER_SHELL_NOHANG_TERMINATE`** (no reference to it outside the shell). | `grep -rn NOHANG_TERMINATE compositor/src` → nothing |
| §13 | "A fresh shell reads the persisted values before the first frame" | True within a boot only: `/` is read-only squashfs and `/home` + `/var` are tmpfs, so nothing survives a reboot. | `overnight-summary.md` §"still open" 5, `first-ui-boot.md` |
| §5 evidence | Only headless evidence listed | Notes the on-device surface evidence and that no acceptance row has been re-graded on the device. | deploy log |
| §14 (new) | F1 had no rendering path at all | One composed Slint scene → premultiplied ARGB canvas → per-surface `Argb8888` `wl_shm` crop; change-driven commits; `wl_surface.frame` + `wl_callback.done` gating with a 50 ms fallback; two buffers with `wl_buffer.release`; measured idle/click/key transcripts and 0.32 ms canvas cost. | `shell-slint-layer-pixels.md`, `shell-overlays-pacing.md` |
| §15 (new) | Keyboard/pointer existed only in D6s | evdev codes on the wire, `XKB_KEYCODE_OFFSET = 8` used only to index the keymap, built-in `us` keymap, per-surface keyboard policy (`none`/`exclusive`/`on_demand`), `focus=`/`ring=` split, `PointerRouter` into the scene, injection hooks. | `shell-keyboard-pointer.md`, `compositor/src/inject.rs` |
| §16 (new) | No app-window story | Eleven app crates opt into `backend-winit` + `backend-winit-wayland`; softbuffer → `wl_shm`; `--render` unchanged; `<exec> --launch <id>` / `--launch-check`; `spawn.rs` registry argv with the `sh -c` fallback; Activity Manager window path; workspace feature unification caveat. | `app-window-backend.md`, `apps/*/Cargo.toml` (11 files), `spawn.rs`, `taskmanager/src/launch.rs` |
| §17 (new) | Boot/failsafe was only in session D6s | One-shot `BootNext` loop, entry appended to `BootOrder` (not prepended) and recreated when the ESP GUID rotates, `aether.boot=stay` / `/run/aether-boot-stay` / `/etc/aether/no-auto-reboot`, the hardware watchdog timers, `OnFailure=` rescue (tty1 prompt) + failsafe (`aether-fallback.txt` + support bundle, `BootNext` → Ubuntu, 5 s, reboot), tty2/SSH as the console path, DRM build mandatory. | `boot-switch-ubuntu-aetheros.md`, `first-ui-boot.md`, `aether-watchdog.conf`, `aether-session*.service`, `aether-failsafe.sh` |
| §18 (new) | Five HW-gated notes were scattered; no honest limits section | Nine limits: software GL only (`iris: driver missing`, no Vulkan, no XWayland), glass shaders failing on softpipe (`ShaderCompileError`, `frost_px=0`), HiDPI nearest-neighbour upscale, settings lost on reboot (tmpfs), built-in `us` keymap, overlays kept after first use, idle shell tripping the 5 s shell watchdog, prototype lock auth, and the device-unverified list. | deploy log, `defconfig-drops.md`, `ui-image-packaging.md`, `overnight-summary.md`, `shell-overlays-pacing.md` §6 |

### 3.1 The verification run for this document

The doc's central new claim (nine surfaces, contract) was checked by running the
shipped binary against the real hardware log:

```
$ ./target/debug/aether-shell --host-check docs/2026/11/28/results/deploy-20261128T172608Z/compositor-live.log
LAYER_HOST output=eDP-1 logical=1920x1080
LAYER_SURFACE name=background … bound=true lazy=false configured=1920x1080 expected=1920x1080 ok=true
LAYER_SURFACE name=menubar … configured=1920x28 ok=true
LAYER_SURFACE name=dock … configured=720x64 ok=true
LAYER_SURFACE name=launcher … configured=640x420 ok=true
LAYER_SURFACE name=notifications … configured=360x1052 ok=true
LAYER_SURFACE name=control-center … configured=340x1052 ok=true
LAYER_SURFACE name=settings … bound=false lazy=true configured=none expected=1920x1080 ok=true
LAYER_SURFACE name=overview … bound=false lazy=true ok=true
LAYER_SURFACE name=lock … bound=false lazy=true ok=true
AETHER_SHELL_LAYER_HOST_OK
exit=0

$ ./target/debug/aether-shell --host-plan
LAYER_REQUEST name=background … layer=Background anchors=15 size=0x0 exclusive_zone=-1 keyboard=0
LAYER_REQUEST name=menubar … layer=Top anchors=13 size=0x28 exclusive_zone=28 keyboard=0
LAYER_REQUEST name=dock … layer=Top anchors=2 size=720x64 exclusive_zone=0 keyboard=0
LAYER_REQUEST name=launcher … layer=Overlay anchors=0 size=640x420 exclusive_zone=0 keyboard=1
LAYER_REQUEST name=notifications … layer=Top anchors=11 size=360x0 exclusive_zone=0 keyboard=2
LAYER_REQUEST name=control-center … layer=Top anchors=11 size=340x0 exclusive_zone=0 keyboard=2
LAYER_REQUEST name=settings|overview|lock … layer=Overlay anchors=15 size=0x0 exclusive_zone=-1 keyboard=1
AETHER_SHELL_LAYER_PLAN_OK
```

Every number in the §9.1 table comes from that transcript; the anchors, layers and
keyboard values were cross-read in `shell/src/host.rs` (`ANCHOR_*`, `layer_value`,
`KEYBOARD_NONE/EXCLUSIVE/ON_DEMAND`).

Static checks for the other edited claims:

```
$ grep -c '^#\[test\]' shell/tests/layer_host.rs                 → 6
$ grep -rln backend-winit-wayland apps/*/Cargo.toml | wc -l      → 11
$ grep -n 'cargo build --release -p aether-shell' os-build/post-build.sh → 213
$ sed -n 16,21p shell/Cargo.toml                                  → default = [], pam = []
$ grep -rn NOHANG_TERMINATE compositor/src | wc -l                → 0
```

and the layer-host contract test itself, to confirm the count the document
quotes:

```
$ cargo test -p aether-shell --test layer_host
running 6 tests
test report_scan_flags_a_surface_configured_before_it_bound ... ok
test host_check_reads_stdin_and_scales_for_hidpi ... ok
test host_check_accepts_a_journal_with_effect_and_frame_markers ... ok
test host_check_passes_a_complete_compositor_log ... ok
test host_plan_covers_every_required_surface ... ok
test host_check_fails_and_names_the_problem ... ok
test result: ok. 6 passed; 0 failed
```

No code was changed. That one test target is the only test run for this pass;
everything else is documentation checked against code, logs and D6 files.

## 4. Claims I could not verify (as important as §3)

1. **A fully green on-device session.** The last collected round
   (`deploy-20261128T172608Z`) ends with `aether-session.service: failed` /
   `aether-shell.service: failed` and `test.sh` reporting
   `no /var/log/aether/compositor.log`, while that same round's
   `compositor-live.log` shows the shell mapped and painting. No D6 after it
   records a session that stayed up. The documents say "binds and paints", not
   "a working desktop session".
2. **Whether glass still fails to compile.** `compositor/src/glass_shader.rs`
   and the three `.frag` sources are modified in the shared worktree
   (2026-11-29, per-program degradation to "tint-only") but **uncommitted**. §18
   therefore states the limit as of the 2026-11-28 hardware log and says a fix is
   in flight. Re-check after those land.
3. **Whether the idle shell keeps tripping the compositor's 5 s shell watchdog.**
   One `AETHER_COMPOSITOR_SHELL_WATCHDOG: state=timeout idle_ms=5001 timeouts=1`
   is in the log; nothing shows whether it recurs per boot or whether three
   stalls actually armed safe mode.
4. **Real page-flip pacing and `wl_buffer.release` counts on DRM.** The device
   log has `AETHER_COMPOSITOR_FRAME` n=1, n=2 and
   `AETHER_COMPOSITOR_FRAME_CALLBACKS` n=3, but no
   `FRAME_STATS … buffers_released=` from hardware, so §14's numbers stay labelled
   headless.
5. **App window creation on the device.** Only the Linux-gated
   `window_wayland.rs` test exists; no Dell evidence of a mapped app toplevel.
6. **Focus return after Settings/Overview/Lock unmap**, the `on_demand` panel
   behaviour over a focused terminal, and the real libinput → xkbcommon path.
   §15 lists these as hardware-gated; I could not narrow them.
7. **A second display / 2× scale.** `scale=2` is unit-tested only.
8. **`aether.boot=stay`, the auto-failsafe and the hardware watchdog have never
   fired on the Dell.** Their behaviour is read from the scripts and units plus
   the 2026-11-29 progress-log note ("auto-failsafe — hardware watchdog + session
   failure writes evidence to the ESP"); no `aether-fallback.txt` from a real
   failure exists in the tree.
9. **Dock surface width.** The surface is 720 px but the `.slint` dock is
   `max(96, 16 + n·56 + (n−1)·10)`; with the registry's twelve launcher entries
   that is 798 px. The shipped pixel test asserts the four-pinned 270 px case, so
   whether a full dock clips or the surface is meant to grow is unverified — the
   document deliberately quotes only the 720×64 surface.
10. **`AETHER_SHELL_LAYER_HOST_READY planned=9 created=7`** (an overlay opened
    with `--act settings`) comes from the 2026-11-27 D6 transcript, not from a run
    I performed.

Deliberately left alone:

- `03-roadmap-plan.md` — the coordinator owns the tracker.
- `features/05-installer-dual-boot.md` — its boot chain is the installer's
  systemd-boot/GRUB plan (P8-T04), a different mechanism from the image's
  `BootNext` test loop; no claim there is contradicted by the evidence.
- `features/03-app-compatibility.md` — its Wayland residual note is about Wine
  GUI apps, not the native window backend that §16 documents.
- `features/04-customization.md` / `06-lightweight-resources.md` — the tmpfs
  persistence limit and the "no GPU shaders → Minimal" rule are design inputs,
  not contradicted claims; the persistence consequence is recorded in F1 §18 for
  the shell's own settings.
- Every other session's D6 file, including the ones this pass quotes.

## 5. Reproduce

```bash
cd /Users/anik004/Anik/Work/scripts/my_applications/my_os
./target/debug/aether-shell --host-check docs/2026/11/28/results/deploy-20261128T172608Z/compositor-live.log
./target/debug/aether-shell --host-plan
cargo test -p aether-shell --test layer_host          # 6 tests
```
