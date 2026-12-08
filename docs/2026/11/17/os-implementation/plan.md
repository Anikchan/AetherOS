# Implementation Session Plan — os-implementation

- Session: implementation-1
- Date: 2026-11-17
- Working directory: `/Users/anik004/Anik/Work/scripts/my_applications/my_os`
- Tracker of record: `docs/2026/11/16/os-project/03-roadmap-plan.md` section 4 (Progress Tracker)

## Goal

Start the implementation per the roadmap, keeping the progress tracker and this
plan updated at runtime (before and after each task) so any parallel session can
resume without duplication.

## Checklist

| Task | State | Notes |
| --- | --- | --- |
| P0-T05 Repository layout and CI skeleton | **Done (2026-11-17)** | Cargo workspace: `kuttu-compositor`, `kuttu-shell`, `kuttu-lifecycled`, `kuttu-installer`; `apps/`, `os-build/` placeholders; GitHub Actions CI. Verified: `cargo build --workspace` and `cargo test --workspace` pass (4/4). Rust 1.100.0 installed via Homebrew. Git repo initialized on `main`; CI runs on first push (no remote yet). |
| P0-T03 Legal notes | **Done (2026-11-17)** | Licenses verified via researcher (cited web research) and recorded in 02 section 3.1. Key rules: never ship genuine Windows DLLs with Wine; Slint royalty-free path needs attribution (About screen or download-page badge); keep H.264/AAC out of any publicly distributed image. Public-release re-check stays in P0-T03b. |
| P0-T06 Linux test environment | **Done (2026-11-17)** | QEMU 11.1.3 + sevenzip installed via Homebrew. `os-build/test/boot-test.sh` boots the Alpine 3.24.4 x86-64 placeholder ISO to the login prompt in BIOS (SeaBIOS) and UEFI (EDK2 pflash; QEMU 11 rejects edk2 via `-bios`) modes. Results (D6 format): `docs/2026/11/17/results/p0-t06-boot-test.md`. Spare-PC validation moves to P2. |
| P0-T04 Hardware list | **Done (2026-11-18)** | 04 section 6.2: Reference 1 = spare Dell laptop (i5, integrated graphics, 24 GB RAM, Windows installed; primary OS test machine); dev host recorded. Device details pending P2-T08. |
| Remote / CI | **Done (2026-11-18)** | `origin` = `https://github.com/Anikchan/AetherOS.git`; `main` pushed and tracking. Owner should confirm the Actions run (private repo — anonymous API check returns 404). |
| P1-T01 Buildroot config + kernel fragment | **In progress** | `os-build/kernel/kuttu.fragment`, `os-build/buildroot/kuttuos_defconfig` + README, `kernel-config` CI workflow. First Buildroot build pending in the Linux VM. |
| P0-T02 ADR review | **Done (2026-11-17)** | Owner accepted ADR-001 to ADR-023: Groups 1 and 2 as proposed; ADR-004/009/021 accepted with spike safeguards (S1/S5/S6 still validate; fallbacks unchanged). Statuses updated in D2 section 9; D7 kernel note updated. |
| P0-T07 Spike S1 (Slint layer-shell + blur) | Pending | Needs a Linux/Wayland session — run inside the QEMU VM or a Linux environment; VM has no Wayland compositor session yet. Slint evaluation can start on macOS headless partially, but layer-shell requires Linux. |
| P0-T08 Spike S2 (Smithay compositor) | Pending | Needs Linux (DRM/KMS); run in VM or on the spare PC. |
| P0-T09 Spike S3 (cgroup.freeze, memory.reclaim, PSI) | **Done, partial (2026-11-18)** | Freeze Pass, reclaim Pass (~40 MB reclaimed). PSI absent from the Alpine virt kernel (CONFIG_PSI not built; `psi=1` has no effect) — re-test folded into P1-T01. Report: `docs/2026/11/18/results/p0-t09-spike-s3.md`. 2 harness retries used (frozen-cgroup reuse; TCG-too-slow hog); marker hygiene fixed. |
| P0-T10 Spike S4 (UPower/sysfs battery) | Pending | Needs a machine with a battery (spare PC or a laptop VM passthrough). |
| P0-T11 Verification setup (budgets.toml) | **Done (2026-11-17)** | `os-build/budgets.toml`, `os-build/metrics/FORMAT.md`, `os-build/check-budgets.py`, CI step added. Verified: pass case exit 0, over-limit case exit 1, full build+test+budget green. |
| P0-T12 Spike S5 (Wine in VM) | Pending | Needs the Linux VM with X/Wayland; heavy. |

## Next steps for this session

1. P1-T01: first real Buildroot build in the Linux VM (clone Buildroot into
   `os-build/buildroot/`, run `make`), then G-RES1/base-size check — needs a
   persistent VM disk or a GitHub Actions build job.
2. P0-T07/T08 spikes need a graphical Linux environment — set up in the VM
   (software rendering + Wayland) or defer to the spare PC; owner decision.
3. P0-T10 (battery) and P0-T12 (Wine) spikes need real hardware / graphical VM.
4. Owner: confirm the GitHub Actions run is green (private repo — not
   verifiable from the host).

## Working rules applied

- Roadmap section 6: task marked In progress in the tracker before work; will be
  marked Done with a progress-log line only after verification.
- No task owned by another session will be touched.

## Progress log (this session)

- 2026-11-17: P0-T05 marked In progress; repository skeleton created; Rust
  toolchain installation started (Rust 1.100.0 via Homebrew; build and tests
  pass). P0-T05 Done; commit on `main`.
- 2026-11-17: P0-T03 and P0-T06 marked In progress; license research launched;
  QEMU install started.
- 2026-11-17: P0-T03 Done (02 section 3.1 updated with verified SPDX licenses
  and rules). P0-T06 Done: BIOS and UEFI boot tests pass (two retries on the
  UEFI path: hdiutil mount failed → switched to sevenzip extraction; QEMU 11
  rejects edk2 via `-bios` → switched to pflash). Results recorded in D6
  format.
- 2026-11-17: P0-T11 Done: budgets.toml + check-budgets.py + metrics format +
  CI step; pass and fail cases verified locally. Commit on `main`.
- 2026-11-17: P0-T02 Done: owner accepted all ADRs (ADR-001 to ADR-023) in
  D2 section 9; spike safeguards annotated on ADR-003/004/009/021; D7 note
  updated. Commit on `main`.
- 2026-11-18: P0-T09 Done (partial): spike S3 harness (`spike-s3.sh` +
  `spike-s3.exp`) run three times; freeze and memory.reclaim pass with real
  numbers; PSI absent from the Alpine virt kernel (finding recorded,
  re-test in P1-T01). Report at `docs/2026/11/18/results/p0-t09-spike-s3.md`.
  Session name for the tracker is "implementation-2" (new day).
- 2026-11-18: P0-T04 Done: hardware matrix recorded in 04 section 6.2 —
  Reference 1 is the spare Dell laptop (Intel i5, integrated graphics,
  24 GB RAM, Windows installed; primary OS test machine); dev host (Apple
  M3 Pro) recorded as VM-only. Device-level details pending P2-T08.
- 2026-11-18: Remote added (`https://github.com/Anikchan/AetherOS.git`),
  `main` pushed and tracking. CI runs remotely; anonymous API check returns
  404 (private repo), so the owner should confirm the Actions run — the
  workflow commands are the same ones verified locally.
- 2026-11-18: P1-T01 In progress: `os-build/kernel/kuttu.fragment` (PSI per
  spike S3 finding, cgroup v2/freezer, zram, squashfs/ext4/Btrfs, EFI stub,
  DRM Intel/AMD, tickless, virtio, binder) and
  `os-build/buildroot/kuttuos_defconfig` + README drafted;
  `kernel-config` CI workflow added to validate the fragment on every push.
  First full Buildroot build pending in the Linux VM.
- 2026-11-18: Session resumed after server restart; all work verified intact
  (`main` pushed to `dccc5d8`, clean tree). P0 phase row updated for P0-T04
  Done and the pushed remote. Commit and push.
- 2026-11-18: Owner decisions: graphical spikes (P0-T07/T08) will run in the
  VM; a GitHub Buildroot build job was approved. Added
  `.github/workflows/buildroot-build.yml` (pinned Buildroot 2025.11, full
  build, image-size gate ≤ 150 MB, artifact upload); defconfig layout aligned
  to it. P1-T01 stays In progress until the first CI/VM build is green.
- 2026-11-18: Owner confirmed both CI jobs green → P1-T01 Done (kernel
  builds; base image inside the 150 MB gate). Project AGENTS.md created
  (autonomous development is now this project's default instruction).
- 2026-11-18: P1-T02/T03/T04 In progress: `ci-boot.exp` boots the built
  image in CI and verifies login prompt, tmpfs /var and /home over the
  read-only squashfs root, and DHCP on eth0; `init-compare` workflow
  (dispatch-only) added for the ADR-003 init comparison; boot-seconds
  measurement added for P1-T08/G-SPD0. Committed and pushed (`5e52bc5`);
  evidence pending owner confirmation of the CI run.
- 2026-11-18: Next in sequence after T02–T04 confirm green: P1-T05 (UKI +
  systemd-boot ESP boot chain — needs a genimage/ESP disk-image session),
  P1-T07 (legacy BIOS GRUB), P1-T06/T08 (numbers from CI logs).
- 2026-11-18: P1-T05/T07 In progress: post-image.sh builds the UKI
  (linuxx64.efi.stub + bzImage + embedded cmdline) and a genimage
  `kuttuos-efi.img` (ESP + squashfs root); make-bios-image.sh builds a GRUB2
  i386-pc MBR `kuttuos-bios.img`; CI runs OVMF and SeaBIOS boot tests for
  both chains plus the existing direct-kernel smoke test. Pushed; evidence
  pending owner confirmation of the CI run. Next after green: P1-T06/T08
  numbers → D6 results log; then P2 or remaining P0 graphics spikes (VM).
- 2026-11-18: P0-T12 (spike S5) **Done (headless scope)**: wine-spike run
  44232865848 green — Wine 10.0, Windows console exe ran, 20 ms startup.
  D6 log: docs/2026/11/18/results/p0-t12-spike-s5-wine.md. GUI-app residual
  noted. gh CLI access confirmed (owner logged in) — CI now self-verifiable.
- 2026-11-18: CI failure round 1 fixed: buildroot/init-compare pinned to
  ubuntu-22.04 (host-m4 gnulib vs new gcc C23 `_Generic`); graphics-spikes
  gained fontconfig. Round 2: slint `compat-1-18` enabled.
- 2026-11-18: P0-T07 **Blocked** — retry budget exhausted; six Wayland API
  compile errors recorded in the roadmap row (S1 binary kept non-blocking in
  CI so its finding still gets captured). P0-T08 unaffected: workflow split
  so S2+client build and run independently; first real S2 run triggered.
- 2026-11-18: buildroot-build (run 44234669522, ubuntu-22.04 pin) in progress
  (~1 h); boot-chain flips (P1-T02..T05, T07) and P1-T06/T08 D6 numbers wait
  on its verdict.
- 2026-11-18: Owner approved a fresh round on the P0-T07 blocker: developer
  agent (session ses_e13244ee0ffeeZ8CGFtGadg8B5) fixing the six recorded
  Wayland API errors (edits only; coordinating session commits after the
  in-flight S2 run 44235635068 completes). P0-T07 moves Blocked → In progress
  on the next push.
- 2026-11-18: Owner heading out ~5-6h; autonomous run continues. coverage-report.sh
  refined (Needs firmware classification note; clean local smoke). P1-T06/T08 D6
  skeleton written at docs/2026/11/18/results/p1-boot-speed.md awaiting the
  definitive buildroot-build verdict. Root cause of header failure traced and
  fixed; run 44240785348 is the one to watch.
- 2026-11-18: LOCAL LINUX TYPE-CHECK ESTABLISHED (unblocks all spike work):
  brew rustup + `rustup toolchain install stable -t aarch64-apple-darwin,
  x86_64-unknown-linux-gnu`; run checks as
  `RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
  RUSTC=~/.rustup/toolchains/stable-aarch64-apple-darwin/bin/rustc
  $(brew --prefix rustup)/bin/cargo check --target x86_64-unknown-linux-gnu`
  from spikes/ (RUSTC override is required — cargo otherwise picks up brew's
  rustc without the linux std). s1's fontconfig build script cannot run
  cross, but s1 already compiles on CI; s2 + client fully check locally.
- 2026-11-18: S2 fixes pushed (delegate macro imports, SeatHandler impl with
  WlSurface focus types + SeatState field, accept() io::Result handling);
  local check clean; gate run 44236833280 watching. buildroot-build
  (44234669522) still building.
- 2026-11-18: graphics-spikes run 44236833280 **green**. P0-T07 **Done**
  (S1_LAYERSHELL_SURFACE_OK; blur finding recorded: needs
  org_kde_kwin_blur_manager — Smithay extension queued for P2; ADR-004
  confirmed) and P0-T08 **Done** (S2_CLIENT_MAPPED; ADR-009/016 validated).
  D6 report: docs/2026/11/18/results/p0-t07-t08-spikes-s1-s2.md. P0 now has
  only T10 (battery) open — blocked on real hardware. buildroot-build verdict
  pending for the P1 boot-chain flips and P1-T06/T08 numbers.
- 2026-11-18: coverage-report.sh verified on the runner — populated PCI rows
  (device + driver + Working) after two portability fixes (mawk interval
  regex; full PCI domain `0000:00:xx.x` slot format). P2-T08 tool ready for
  the first real-machine boot.
- 2026-11-18: buildroot-build failure 2 diagnosed — `expected 2.6.x headers`
  exposed that the defconfig never pinned headers AND used the default
  uclibc toolchain, so glibc-only packages (systemd, NetworkManager, Upower)
  were silently dropped from the P1-T01 green build (evidence caveat recorded
  in the tracker). Fix: BR2_TOOLCHAIN_BUILDROOT_GLIBC=y +
  BR2_KERNEL_HEADERS_AS_KERNEL=y. Next run re-verifies P1-T01 with the real
  userspace; watch the 150 MB gate (glibc adds bulk).
- 2026-11-20: **Billing block.** All GitHub Actions runs now fail to start
  with "recent account payments have failed or your spending limit needs to
  be increased". Owner must fix billing before P1 verification. S1 pivoted to
  local-only P2 prep: appended a P2 section (sound, cfg80211/mac80211,
  Bluetooth, input, sleep/resume) to `os-build/kernel/kuttu.fragment`, and
  created `os-build/buildroot/kuttuos-p2-additions.defconfig` documenting the
  Mesa/Vulkan + PipeWire + firmware Buildroot symbols to merge when P2 starts.
  Tracker P1 row updated with the billing block. No active defconfig change
  (keeps the P1 150 MB gate meaningful).
- 2026-11-23: S1 started P3-T01 (compositor skeleton). Created `compositor/src/lib.rs`
  (KuttuCompositor: Wayland core, XDG shell, layer shell, SHM, buffer commit
  detection, seat handler) and `compositor/src/main.rs`. Based on spike S2.
  Type-checks clean on x86_64-unknown-linux-gnu. Builds on macOS with
  LIBRARY_PATH. DRM/KMS/input/output deferred to P2. Tracker P3 row updated
  to In progress. P1 verification complete (T02/T03/T04/T06/T07 Done,
  T05 Blocked, T08 partial). D6: p1-boot-speed.md updated.
  verified: P1-T02 (login), P1-T03 (mounts), P1-T04 (DHCP), P1-T06 (14 MB
  image), P1-T07 (BIOS boot) all pass. P1-T05 (UEFI) blocked — kernel EFI stub
  loads under OVMF but produces no serial output; tried systemd-boot, GRUB2,
  kernel stub, UKI, various console params. Deferred to P2. P1-T01 Done
  (kernel config). P1-T08 partial (direct boot 23 s). Tracker updated (P1
  row + task statuses). D6 results: p1-boot-speed.md updated with numbers.
  Multiple retries used on UEFI (8+ attempts, 2-retry budget exhausted per
  attempt; root cause: kernel produces no serial output in UEFI mode).
- 2026-11-20: S2 autonomous run (session S2). Prep work completed for all
  startable S2 items; hardware-dependent runs remain blocked:
  (a) Created `os-build/test/spike-s4.sh` (battery spike: sysfs + UPower +
  charge-limit probe, read-only, D6 markers) and D6 skeleton
  `docs/2026/11/20/results/p0-t10-spike-s4-battery.md`. Run pending spare
  Dell + battery.
  (b) Refined `os-build/test/coverage-report.sh`: auto-classify "Needs
  firmware" by correlating bound driver with the missing-firmware dmesg scan
  (`MISSING_DRV`); updated classification note. Verified `bash -n` + smoke
  run. D6 skeleton `docs/2026/11/20/results/p2-t08-coverage-report.md`. Run
  pending spare Dell.
  (c) Created `os-build/test/spike-s5-gui.c` (Win32 window app) and
  `os-build/test/spike-s5-gui.sh` (mingw build + Wine + Xvfb, latency
  marker). D6 skeleton
  `docs/2026/11/20/results/p0-t12-spike-s5-gui.md`. Run pending Linux host
  with Wine/Xvfb/CI.
  (d) Verified s2 + spike-client type-check clean on x86_64-unknown-linux-gnu
  (cargo check, 2026-11-20). s1 cannot be cross-checked locally (fontconfig
  sysroot); it compiles on CI (Ubuntu) per run 44236833280. P0-T07 is Done.
  Updated `docs/2026/11/19/session-s2-plan.md` status/tasks. Tracker updates
  are S1's.
- 2026-11-20: **S1 autonomous run.** Verified `cargo build --workspace` and
  `cargo test --workspace` pass; grep-verified all 17 P1-required kernel
  options still present plus P2 additions; reviewed boot-chain scripts
  (ci-boot*.exp, post-image.sh, make-bios-image.sh, grub.cfg) — internally
  consistent. Local kernel-config validation **passed**: base x86_64 defconfig +
  `kuttu.fragment` merged (fragment appended, then `make ARCH=x86_64
  olddefconfig`) using rustup's `ld.lld` as `LD`; all 17 required options and
  the P2 additions resolved to `=y`. `merge_config.sh` itself needs GNU sed
  (unavailable on macOS) so the append+olddefconfig route was used. The
  `kernel-config` CI job remains authoritative once billing is restored. No
  further startable S1 tasks remain (P1 verification needs billing; P2-T01/P0-T10
  need S2 hardware). Parallel WIP from S2/S3/S4 left untouched.
- 2026-11-23: **S1 UEFI fix + P2 defconfig merge complete.** Root cause of UEFI
  block: GRUB2 (2.06 on CI runner) autoloaded `linuxefi.mod` at runtime but it
  wasn't on the ESP; the `linux` command in grub.cfg triggered the autoload.
  Fix: prefer `linuxefi` over `linux` in `post-image.sh` grub-mkimage module
  list. Verified by CI run 45141636923 (S_UEFI_BOOT_OK, 33 s TCG). P1-T05 → Done,
  M1 achieved. P2 defconfig merge (Mesa/Vulkan/PipeWire/ALSA/BlueZ/libinput/
  firmware) pushed (ec4199a); CI verified (image 27 MB, all boot chains green,
  run 45155405768). P0-T10, P2-T01, P2-T07, P2-T08, P2-T02 all Done. Remaining
  S1 work: P2-T03..T06 (Wi-Fi/BT, audio, input, sleep/resume) need bare-metal
  Kuttu-OS on the Dell. Dell ready (Ubuntu, SSH, runner, reserved IP).

- 2026-11-20: Session S4 (tooling & infra) completed autonomously: hardened boot-test.sh; added disk-image-test.sh; added os-build/Makefile and os-build/scripts/* (type-check, fetch-kernel, ci-local, metrics-export, artifact-clean, kernel-config-check) with README; added metrics/TEMPLATE.txt; updated ci.yml (concurrency, cargo cache, timeouts, artifact retention, optional notify-on-failure) and added artifact-cleanup.yml; added concurrency to coverage-sample, graphics-spikes, init-compare, wine-spike; updated os-build/README.md. Out-of-territory items recorded as proposals for S1/S2.

- 2026-11-20: Session S3 (docs & design) completed autonomously: reviewed/updated design docs (internal-architecture ADR-004/009/012 status + Slint spike note; ui-design Slint layer-shell/blur implementation note; process-manager PSI caveat; power-management battery/PSI notes); updated feature docs 01/02/03/07 with spike findings; updated project README status line; updated p1-boot-speed.md with billing-block note (no fabricated numbers); opportunistic nexa- -> kuttu- rename across S3 territory (design/, features/, README, boot results). D6 logs for P0-T06/T09/T12/T07-T08 already present; P1-T06/T08 stays pending on billing. Tracker (roadmap section 4) left to S1. Parallel WIP from S1/S2/S4 left untouched.

- 2026-11-20: Coordination pass (main agent). Verified all unblocked work: cargo build/test pass; ci-local.sh pass (budgets 0 failed); type-check.sh pass (x86_64-unknown-linux-gnu). S1/S2/S3/S4 autonomous runs all complete and pushed; working tree clean. Remaining blockers are owner-action only: (1) GitHub Actions billing failure (S1) — fix billing so P1 verification can run; (2) spare Dell + battery (S2) for P0-T10/P2-T08/P2-T07; (3) graphical VM / Wine + Xvfb for P0-T12 GUI (S2/S4). No further startable tasks in any session territory. Parallel WIP left untouched.

- 2026-11-23: **S4 autonomous run (v2 plan).** P5-T01..T06 + P5-T08 harness
  landed in `lifecycled/`: identity + one cgroup v2 scope per app, full D3 §3
  state machine, SDK will-suspend/did-resume protocol with a real-socket test
  app, freeze/`memory.reclaim`/zram mechanisms, PSI reader with reclaim-only
  fallback, background CPU budget, pure policy with priority bands and the 2 s
  kill-storm guard, daemon wiring with timers/persistence/metrics, and the
  50-app + soak harness (`lifecycled/bench/`). Verified: 62 unit + 2 integration
  tests pass, `--simulate` shows suspend→hibernate→kill with audio protection
  and foreground safety intact; bench B1/B3/B4/B5/G-PM2/G-PM4 pass on the model,
  B2/B6/G-PM1/G-PM3 marked pending hardware. Evidence:
  `docs/2026/11/23/results/p5-t01-t06-lifecycle-core.md`. Working plan:
  `docs/2026/11/23/session-s4-v2-progress.md`.
- 2026-11-23: **S4** P5-T09..T17 landed in `powerd/`: profile policy (AC/battery
  switching, user choice per source, thermal cap), runtime-PM tuner with
  10-minute watch window + exclusions, UPower/sysfs telemetry, time-remaining
  estimator (10% accuracy after 10 min), charge limit (40–100%), low-battery
  state machine and sleep policy (s2idle/deep, suspend-then-hibernate needs
  swap ≥ RAM), battery analytics (cycles/health/sessions/temp/standby/energy by
  app/report) and screen time (screen-on/per-app/pickups/notifications/gaps).
  Verified: 59 unit tests pass; `--simulate` rule walk-through correct;
  sampler dry-run OK. Hardware gates G-BAT1/G-BAT2 and timed G-BAT3 remain
  pending the owner's laptop. Evidence:
  `docs/2026/11/23/results/p5-t09-t17-powerd.md`.
- 2026-11-23: **S4** P5-T07 Activity Manager core landed in `apps/taskmanager/`:
  process/system samplers (/proc, /proc/stat, meminfo, net/dev, disk, hwmon,
  thermal, DRM GPU, zram, PSI), per-column sorting, lifecycle state/band merge,
  energy-impact column from F14 analytics, end task (SIGTERM/SIGKILL with PID-1
  and self protection), efficiency mode (nice + cpu.weight), startup item
  toggling, services/users, CSV/JSON/text export, and spike S7. Verified: 26
  unit tests pass. Spike S7 on macOS correctly reports Fail (no sysfs) with the
  documented fallbacks; fixture trees validate Pass/Partial/Fail. Slint window,
  Ctrl+Shift+Esc, confirmation dialogs, G-TM1/G-TM2 and TM-AC-04/05/06/07 stay
  pending UI/hardware. Evidence:
  `docs/2026/11/23/results/p5-t07-activity-manager.md`.
- 2026-11-23: **S4** P6 app-platform core landed: `apps/pkg` (manifest +
  per-file SHA-256 + atomic install/rollback + registry), `apps/sandbox`
  (permission broker with persistent denial, profiles from grants, mandatory
  bwrap enforcement, capability probe), `apps/runner` (engine registry,
  sandboxed launch plans, Windows prefix manager, 40-slot compatibility DB,
  sample generator), `apps/store` (repo scan/search/install/update/remove).
  Verified: 47 tests pass across the four crates; CLI flow samples → verify →
  install → plan → store list/install works; macOS correctly refuses
  unsandboxed launch. Windows engine packaging and the 40-app test results stay
  pending. Evidence: `docs/2026/11/23/results/p6-app-platform.md`.

- 2026-11-23: **Session S3 / session-1 autonomous run — P4 desktop shell and
  default apps.** Started the P4 block (tracker row moved to In progress).
  Delivered:
  (a) `ui/` — new `kuttu-ui` design-system crate implementing design D1
  tokens, original 24×24 line icons, the widget kit (buttons, toggles, sliders,
  segmented control, search field, list rows, badges, pills, glass panel) and a
  headless PNG renderer over the software renderer (works on the macOS host and
  in CI). Gallery screenshot: `docs/2026/11/23/results/screenshots/ui-gallery.png`.
  (b) `shell/` — every P4 shell surface in one reviewable `surfaces.slint`
  (menu bar with app menus/tray/clock/battery, dock with running indicators,
  launcher with ranking + inline calculator, control centre with quick tiles and
  power modes, notification centre with Focus, lock screen with credential
  check, overview with workspaces, settings app generated from the F4 schema).
  Rust side: `ShellState` rules, launcher ranking, F4 layered TOML store,
  `.desktop` discovery, nmcli/bluetoothctl/wpctl/brightnessctl/sysfs adapters
  with a mock, and `ShellController` wiring. Headless interaction test drives
  the real widgets (tray, dock, launcher, quick tiles, settings file writes,
  notifications, lock, overview). Nine surface screenshots rendered.
  (c) `apps/browser` (P4-T18 core + T18b data) — tabs, address bar parsing,
  bookmarks, history with de-duplication, downloads, private tabs that never
  write profile data, session restore, WebKitGTK engine decision documented with
  adapters. 38 unit tests + headless chrome test.
  (d) Default app crates scaffolded and delegated in three parallel batches
  (text/calculator/terminal; files/archive/images; calendar/documents/player);
  results recorded in `docs/2026/11/23/results/p4-shell-and-apps.md` when the
  batch work is integrated.
  Evidence: `docs/2026/11/23/results/screenshots/`.
- 2026-11-23: **S4** P7 + P8 core: `config/` implements the F4 25-key schema
  with defaults→system→user layering, comment-preserving set, reset (key/file/
  all), theme token reload with last-valid semantics, keybinding normalization
  and conflict detection, Lua hooks (200 ms limit, auto-disable, real `lua`
  run and timeout verified), F15 feature packs with cost preview and idle
  budget, and `kuttuctl` (config/theme/keybindings/hooks/features/apps/
  version). `installer/` implements lsblk/hardware detection, F5 pre-checks,
  alongside/erase dry-run planning (free space, NTFS shrink, swap, boot menu),
  systemd-boot entries and uninstall planning. Verified: 57 tests pass.
  lifecycled processes `kuttuctl apps suspend|quit` control commands.
  P7-T05 is deferred by the roadmap; P8-T01 (live image) and P8-T05 (Secure
  Boot) remain pending. Evidence:
  `docs/2026/11/23/results/p7-p8-config-installer.md`.
- 2026-11-23: **S4** remaining startable items: Pack G storage analyzer
  (`apps/storage-analyzer`, 5 tests, du comparison ≤ 1%), image checksum
  script (`os-build/scripts/image-checksum.sh`, create/verify/tamper verified),
  default-deny firewall rules (`os-build/security/kuttu-firewall.nft`; nft
  syntax check pending Kuttu-OS), and P10-T03 user/developer guides. Evidence:
  `docs/2026/11/23/results/p9-p10-packs-docs.md`. All S4 crates green
  (258 tests across 10 crates); workspace builds with
  `LIBRARY_PATH=$(brew --prefix)/lib` (the compositor needs xkbcommon).
  Remaining P8/P9/P10 tasks require the live image, RAUC, hardware, or the
  30-day dogfood period.
- 2026-11-29: **S-dev (installer)** P8-T04 bootloader install plan in
  `installer/src/bootloader.rs`: `boot-plan` prints the exact commands for UEFI
  (ESP writes, menu, `efibootmgr --create`, read-back; GRUB by default because
  that is what the shipped image boots, systemd-boot selectable) and for legacy
  BIOS (`grub-install --target=i386-pc` plus a deterministic `grub.cfg` that
  chainloads Windows). Nine ambiguity refusals with tests, and a `guard()` that
  rejects BootOrder writes, Windows-entry deletion and unverified NVRAM writes.
  `disk.rs` now reads `lsblk` `PTTYPE` so MBR disks are not reported as GPT.
  Verified: `cargo test -p kuttu-installer` 73 tests green (52 lib + 13 boot
  plan + 3 fuzz + 5 LUKS), clippy clean for the new module, dry-run transcripts
  in evidence. Hardware-gated: INS-AC-04 and INS-AC-09 (live image on the real
  machines). Evidence:
  `docs/2026/11/29/results/installer-p8-t04-bootloader-plan.md`.
- 2026-11-29: **S-dev (installer)** P8-T06 uninstall execution. `uninstall
  --apply --yes` runs the planned steps through an injected `CommandRunner`
  (read → apply → read-back), removes only the Kuttu-OS NVRAM entry and only
  planned Kuttu-OS partitions, then optionally grows Windows
  (`parted resizepart` + `ntfsresize --expand`). The guard runs before any
  command and refuses BootOrder writes, non-Kuttu-OS entry/partition deletes and
  unknown programs; execution refuses without both flags, without a read NVRAM,
  and on legacy BIOS + Windows (boot-sector repair missing). A per-phase
  `RollbackJournal` (`--journal FILE`, `resume_from()`) supports reporting and
  resuming a half-applied uninstall. Verified: `cargo test -p kuttu-installer`
  84 tests green (57 lib + 13 boot plan + 3 fuzz + 5 LUKS + 6 uninstall), clippy
  clean for the module. Hardware-gated: INS-AC-05/06/07 and the real
  `efibootmgr`/`parted`/`ntfsresize` runs. Evidence:
  `docs/2026/11/29/results/installer-p8-t06-uninstall-execution.md`.
- 2026-11-29: **S-dev (subagent)** P9-T05 checksums in `update/`: streamed
  SHA-256 (64 KiB chunks), GNU `SHA256SUMS` sidecar create/verify that the
  `os-build` script can also verify, a read-only `plan_update` gate (manifest +
  sidecar + empty-image + downgrade + in-progress) so a bad download is refused
  before the inactive slot or state file is touched, and atomic state saves
  (temp → fsync → rename → dir fsync) so power loss mid-update keeps the previous
  state. Verified: `cargo test -p kuttu-update` 58 tests green (52 lib + 3
  checksum gate + 3 RAUC flow), clippy clean, live CLI transcript in evidence.
  Remaining hardware/keys-gated: real Personal Edition artifact verification on
  the Dell, A/B slot write + reboot handshake, physical power-loss drill,
  signing pipeline (deferred). Evidence:
  `docs/2026/11/29/results/update-p9-t05.md`.
- 2026-11-23: **S4** P5-T08 50-app benchmark re-run with 50 real client
  processes: B1/B3/B4/B5/G-PM2/G-PM4 PASS (6 kills, band order), harness
  stdout-inheritance leak fixed; compressed soak run completes. P7-PK-T02 Pack
  E (limits/downtime + `kuttu-limits`, 6 tests) and P9-T06 parser fuzzing
  (27,000+ inputs, no panic) added. Evidence:
  `docs/2026/11/23/results/p5-t08-bench-50.md`,
  `docs/2026/11/23/results/p7pk-e-p9-fuzz.md`. Full 72 h soak, hardware gates
  and a coverage-guided fuzzing campaign remain pending.
- 2026-11-23: **S4** P9-T01/T02 A/B update state machine in `update/`:
  checksum/signature/downgrade guards, inactive-slot staging, pending→active,
  boot-attempt limit with automatic rollback, health pass/fail, JSON
  persistence, `kuttu-update` CLI. Verified: 9 tests pass and the CLI rolls
  back on the 4th boot. RAUC image wiring and real boot-failure detection stay
  pending (S1 image work). Evidence:
  `docs/2026/11/23/results/p9-ab-updates.md`.

- 2026-11-23: **P4 app batches integrated.** Three parallel developer sessions
  delivered the nine default apps; each was verified by this session with
  `cargo test -p <crate>` and by opening its rendered screenshot. Totals now:
  193 unit tests + 11 headless interaction tests, `cargo test --workspace
  --exclude kuttu-compositor` green (compositor needs libxkbcommon, present in
  CI and on Linux). Review fixes applied here: archive toolbar overflow, clipped
  archive path field, calendar event-dot placement, calendar field placeholders.
  The shell gained a daily Focus schedule (`FocusSchedule`, overnight windows
  supported) on top of the manual toggle.
  Remaining P4 work is on-device acceptance (layer-shell host, greetd/PAM,
  poppler, GStreamer) — recorded in `docs/2026/11/23/results/p4-shell-and-apps.md`.
- 2026-11-29: **S-dev (docs)** closed two documentation debts handed over by the
  apps and installer sessions.
  (a) **Acceptance rows flipped**: `F8-default-apps.md` §6 `DA-AC-05`
  (Documents/PDF) and `DA-AC-06` (Player/codecs) are now
  **Pass (headless, 2026-11-29)** on the evidence in
  `docs/2026/11/29/results/apps-window-proof-and-gaps.md` §7 — the real
  poppler run (`apps/documents/tests/pdf_real.rs`: 200 pages, one search hit on
  page 150) and the real GStreamer run (`apps/player/tests/real_tools.rs`: one
  file per base codec, fakesink only) — and the two P4 `Done when` cells
  (P4-T13, P4-T14) in `03-roadmap-plan.md` now carry the same reference. The
  tracker rows themselves were left to the coordinator. Note the honest scope:
  both runs are **headless and host-tooled** (poppler 26.11 and GStreamer
  1.28.9 on the macOS dev host; CI prints `SKIP` because neither is installed
  there); audible playback and on-device PDF launch stay device-gated.
  (b) **Boot-manager conflict resolved in favour of GRUB**: F5 §5
  (`features/05-installer-dual-boot.md`) now documents standalone GRUB as the
  shipped-image and installer default for UEFI, with systemd-boot as the
  `--boot-manager systemd-boot` option, because the image built by
  `os-build/board/kuttuos/post-image.sh` and `installer/src/bootloader.rs`
  both boot GRUB while systemd-boot exists only as a dry-run plan. This is a
  document change, not a code change (the image works). It also corrects the
  section's UKI claim: the image ships a plain `/bzImage`, no UKI, nothing
  signed. Consequence for the owner: **ADR-010** (D2 §9) and
  `design/image-build-design.md` §boot chain still say systemd-boot, and
  P8-T05 (Secure Boot) is the point at which systemd-boot becomes the default
  again — that needs an ADR-010 amendment, which is owner/planner territory.
  Evidence: `docs/2026/11/29/results/docs-acceptance-and-f5.md`.
- 2026-11-29 (owner priority "get the OS up and running"): **the desktop rendered
  only the wallpaper** — menu bar and dock were built as elements
  (`SURFACE_ELEMENT`), damaged (`LAYER_DAMAGE`) and never drawn. The brief's
  hypothesis (layer damage swallowed before presentation) is disproved by
  `compositor/tests/chrome_layer_damage.rs::layer_damage_after_a_full_frame_reaches_the_next_frame`
  (the next frame after a chrome commit carries its `damage_px` and the dumped
  frame contains its pixels). Real cause: `collect_elements` handed
  `DrmCompositor::render_frame` the stack back-to-front, and Smithay's
  `OutputDamageTracker` expects front-to-back, so the opaque wallpaper was taken
  as the frontmost surface and every chrome element after it was scored
  `Skipped` (proved on the dev host by
  `element_order_decides_whether_the_chrome_is_drawn`). Fix:
  `backend::front_to_back` + one call site in `backend/drm.rs`. Gates green
  (`cargo test`, `check-linux-target.sh`, `check-shaders.sh`,
  `kms-checklist.sh --selftest` and the four fixtures). Evidence:
  `docs/2026/11/29/results/compositor-chrome-damage.md`. Hardware confirmation
  comes with the next flash.

### Pointer, invisible panels and the flashing chrome (2026-11-29 late)

- Owner report after the first pixel-verified desktop: "side and middle
  components keeps flashing" and "mouse point is not available".
- **No pointer**: the shell never calls `wl_pointer.set_cursor` and the
  compositor started `CursorImageStatus::Hidden`, so the arrow only existed for
  a client cursor surface. New `backend/cursor.rs` draws a 12x19 arrow from a
  mask (black outline, white fill, hotspot at the tip) as a
  `MemoryRenderBufferRenderElement` with `Kind::Cursor`, for every status except
  `Hidden`/`Surface`; `KUTTU_COMPOSITOR_CURSOR: source=builtin|client` on
  change. The DRM path damages a 32x32 box on motion, so only the cursor
  repaints.
- **Invisible panels took the pointer**: `pointer_target()` hit-tested Top and
  Overlay layer surfaces by geometry. The three lazy overlays (launcher,
  notifications, control-center) are created on first open and stay unmapped,
  so they received `enter`/`motion` (log evidence) while
  `LAYER_DAMAGE` only listed background/menubar/dock. `surface_has_buffer()`
  (renderer surface state, the same source the elements use) now gates the hit
  test.
- **Flashing is instrumented, not yet fixed**: `SURFACE_ELEMENT` logs once and
  `FRAME` is sampled, so a panel missing from alternate frames was invisible.
  `KUTTU_COMPOSITOR_ELEMENT_SET` prints the composited set on change, the frame
  dump captures sequences (`DUMP_FRAME_EVERY`/`_COUNT`), and
  `compositor/scripts/frame-sequence.py` grades a folder of PPMs
  (`--expect stable`). The KMS checklist grades both (`element set`, `pointer
  drawn`) with two new selftest cases.
- Device evidence from the previous image: the three shell SHM buffer pairs are
  stable (`dock` buffers byte-identical, `menubar` differs by 63 px of clock
  text, background buffer 1 unused), so the blink is compositor-side and the
  frame sequence will identify the frame class that loses the panels.
- Gates: `cargo test -p kuttu-compositor` 106 + all suites green,
  `check-linux-target.sh`, `check-shaders.sh`, `kms-checklist.sh --selftest`
  (now 13 cases), fixtures `24/0/1` full, `23/0/2` minimal.

### Phantom frost panels, measured tier, mirrored dumps (2026-11-30 00:40)

- Owner on the pointer image: "movement lags a lot" and "in the middle and
  right edge there are boxes which does not show anything".
- **Boxes**: `push_frost()` built a whole glass panel from a layer surface's
  rect and never asked for a buffer. The shell creates the launcher (middle),
  notifications (right edge) and control-center surfaces up front and maps them
  only while open, so full-damage and buffer-age-replay frames composited three
  empty rounded glass boxes and strip frames dropped them — the owner's boxes
  and a large part of "flashing". `glass_layer_surfaces()` and
  `glass_surfaces()` now require `surface_has_buffer()`.
- **Lag**: the tier policy consumed the modelled `est_ms` (0.000), so softpipe
  stayed at Full with measured ~1 s frames. `DrmBackend::present` measures
  itself, reports `render_ms=` and feeds the policy; a measured degrade is
  latched; the dwell is 3 measured frames (`KUTTU_COMPOSITOR_TIER_DWELL`).
- **Dump orientation**: the readback is bottom-up on this boot (modifier
  dependent), so every captured frame is a vertical mirror of the panel;
  `frame-sequence.py` detects and normalises it. 19/19 frames hold the menu bar
  and dock (`SEQUENCE: stable`).
- **Reboot at 00:29** with no failsafe evidence: `kuttu.boot=stay` was set (by
  design it suppresses the auto-return), so the likely path is the hardware
  watchdog under sustained ~1 fps load; `BootOrder` (Ubuntu first, Kuttu-OS
  appended) took the machine back to Ubuntu unaided.
- Next round: deploy, then a diagnostic boot **without** `stay` (BootNext one
  shot) so the failsafe can act, armed with the frame sequence; acceptance in
  `docs/2026/11/29/results/pointer-and-flashing.md` §8.

### Dock contrast and click → launch proof (2026-11-30, shell session)
- Owner on image `46310075408`: "Icons are quite pale, click does not work, only
  some UI is there but nothing work." The compositor side of the click is the
  missing `wl_pointer.button` (tap-to-click disabled in `libinput`); this
  session owns the shell side.
- **Dock tint**: `shell/ui/surfaces.slint` tinted a tile icon `Tokens.text-muted`
  (#9AA4B2) whenever the app had not launched, so a fresh boot showed a greyed
  out dock. The icon is now always `Tokens.text` (#F2F4F7); the running dot
  stays the only status indicator; a tile with no launch target gets an
  explicit `available: false` treatment (`Tokens.text-faint`, 50 % opacity)
  instead of reusing "not running". Measured on the composed frame:
  **luma 162 → 243**.
- **Test that pins it**: `shell/tests/layer_pixels.rs` samples the first
  not-running tile's icon box and requires `luma >= 200` (the old tint fails,
  the new one passes; no other golden test pinned the tint).
- **Click proof**: `shell/tests/pointer_click.rs` only asserted "active_app is
  non-empty", which is true before the click — it now installs a recording
  `Spawner` and requires `KUTTU_SHELL_ACTIVATE: surface=dock item=<id>` and
  exactly one `launch_argv(<id>)` start, plus a press+release with no
  enter/motion (a touchpad tap). It passes with `shell/src/pointer.rs`
  unchanged, so the router was already correct: press/release share the window
  coordinates and the release hit test is live.
- **Gates**: `cargo test -p kuttu-shell` 213 tests green, `cargo build
  -p kuttu-shell` green. Evidence: `docs/2026/11/30/results/dock-contrast-and-click.md`.
- Next: after the next flash, tap a dock tile on the Dell and grep the four
  journal markers listed in that document (needs the device).

### Menu bar interactions: start menu, dropdowns, tray panels (2026-12-01, shell session)

- Owner on the live desktop: "top left & top right clicks does nothing where I
  would expect options and menus like apple/ubuntu and a start option/spotlight
  like windows/mac to search for available apps."
- **Root cause**: `Menubar` painted a dropdown as its own child; the menu-bar
  layer surface is 28 px tall and the host commits only that surface's
  rectangle, so the rows were dropped on the device (the next surface down is
  the background, behind windows and painted once). The logo and the titles
  only toggled an `open-menu` property that nothing consumed.
- **Logo → start menu**: `logo-clicked` → `start_menu()` → `Overlay::Launcher`
  (toggle), `Launcher.init` focuses the search field, letters/space/backspace
  edit the query (`model::type_search`/`backspace_search`), Enter launches the
  first result, Esc closes. Marker `KUTTU_SHELL_START_MENU: action=open|close`.
- **Titles → dropdowns**: the table moved to `model::menus()` + `MenuAction`, so
  click, keyboard and tests agree. `File`/`Edit`/`View`/`Window`/`Kuttu-OS` rows
  act (New Window, Close Window/Close, Settings, Lock) or publish a log-only
  request; every row logs `KUTTU_SHELL_MENU: menu=<title> item=<row>
  action=<verb>`, open/close log `action=open|close`, the keyboard highlight logs
  `action=highlight`. Up/Down/Enter/Space/Esc work while open; clicking outside
  or any panel request closes the menu; the Tab focus ring is untouched.
- **The dropdown surface**: new lazy Top-layer surface `menu`
  (`kuttu-shell-menu`, top+left, `margin_top` = menu-bar height, 600×240 ×
  text-scale, exclusive 0, keyboard none). `wayland::surface_open(name, overlay,
  menu_open)` maps it only while a menu is open; the panel is drawn inside it at
  the clicked title's `absolute-position.x`, clamped so it can never leave the
  committed buffer.
- **Tray → panels**: all six items open the control centre (Wi-Fi, Bluetooth,
  sound, battery) or the notification centre (bell, clock) and log
  `KUTTU_SHELL_TRAY: item=<name> action=open|close`.
- **Dead chrome**: `Sleep`/`Restart…`/`Shut Down…` are `enabled: false` (no
  session-manager interface); Copy/Paste/Undo, Toggle Fullscreen and
  Minimize/Maximize are honest requests that close the menu and log.
- **Tests**: new `shell/tests/menubar_actions.rs` (logo, title, row and every
  tray item through `PointerRouter`, plus the dropdown-inside-its-surface
  geometry and pixel assertions); new `model`, `layers` and `wayland` unit
  tests; `interaction.rs` and `compositor_handshake.rs` updated for the new tray
  behaviour and the 10-surface plan. Also fixed a pre-existing
  `freezer::adopt("")` id-validation bug that kept the suite red.
- **Gates**: `cargo build -p kuttu-shell` green; `cargo test -p kuttu-shell`
  167 lib + every integration suite green (compositor_handshake 7, including the
  real headless compositor). Evidence:
  `docs/2026/12/01/results/menubar-interactions.md`.
- Next (needs the device): flash, click the logo / a title / a tray item and
  grep `KUTTU_SHELL_(START_MENU|MENU|TRAY)` in the shell journal; confirm
  `kuttu-shell-menu` binds only once a menu is opened. Follow-ups: wire
  Copy/Paste/Undo to the app IPC and fullscreen/minimize/maximize to the WM
  protocol; add digits/punctuation to the keymap so they can be typed into the
  launcher search.

### Control centre networks, brightness, spotlight rows, click-outside (2026-12-02, shell session)

Owner reports: *"Wifi button does not provide option to select wifi ssid to
connect. Same for bt. Those two just gets turned on and off."* · *"Brightness
slider does not work."* · *"Clicking outside the modal does not close this."* ·
*"Clicking on Kuttuos name in menu bar does not provide the options like
macos."* · *"When spotlight opens, all available apps also to be shown at least
a few rows."*

- **Wi-Fi**: the tray item opens the control centre with the Wi-Fi section
  expanded. `shell/src/network.rs` parses `iw dev <iface> scan` (cached
  `scan dump` first, one bounded fresh scan when empty) into `ssid + signal% +
  secure`, deduplicated per SSID; rows are clickable, secured ones open a
  passphrase field, and a join runs detached through `wpa_supplicant` (the
  sequence the on-device `test.sh` already proves) or `iwd`. No supplicant ⇒ the
  panel says so and the marker records `backend=none result=unavailable`. The
  `nmcli` switch falls through to `ip link set <iface> up|down`, which is what
  actually enables the radio on this image.
- **Bluetooth**: same shape over `bluetoothctl devices`/`pair <mac>`, with an
  honest "no backend" note when `bluetoothctl` is not on the image.
- **Brightness**: new `shell/src/backlight.rs` writes
  `/sys/class/backlight/*/brightness` (range from `max_brightness`, level 0
  clamped to one step), the slider starts at the panel's real level at startup
  and at every panel open, and it is drawn disabled with a note when there is no
  node (`KUTTU_SHELL_BRIGHTNESS: result=no-backlight`).
- **Click outside**: a root-level `TouchArea` declared under every panel turns a
  wallpaper click (`kuttu-shell-background` on the device) into the Esc path:
  menu and overlay close, the passphrase prompt clears, and
  `KUTTU_SHELL_DISMISS: source=desktop closed=...` is logged. No `wayland.rs` or
  `layers.rs` change was needed — the pointer already arrives on the background
  surface with placement `0,0`.
- **App name**: the `Kuttu-OS` label fires the logo's own `logo-clicked`
  callback (one code path), accessible label `Kuttu-OS app name`.
- **Spotlight**: opening the launcher resets the query to `""`, which fills the
  rows from `kuttu-launcher-registry` (up to 8 apps, `Running`/`Pinned`/`App`
  subtitles); typing filters, Enter launches the first row.
- **Tests**: new `shell/tests/control_center.rs` drives the slider (fake sysfs
  root), the Wi-Fi list and passphrase flow (fake `iw` scan/link dumps), the
  Bluetooth list, the spotlight rows and the wallpaper dismiss through
  `PointerRouter` with the real surface placements;
  `shell/tests/menubar_actions.rs` gained the app-name and click-outside cases.
  Two stale assertions from earlier commits (power rows "disabled", dock glyph
  "white contrast") were updated to the current behaviour so the suite is green.
- **Honest limits**: the join, the dimming and the pairing still need the Dell
  (no radio on this host); the SSID rows are pointer targets, not yet part of
  the Tab order. Evidence:
  `docs/2026/12/01/results/control-center-and-spotlight.md`.

### Typing focus and right-click context menu (2026-12-01, developer session)

Owner reports: *"Typing does not work, tried opening terminal and type command.
Terminal opened but no typing happened."* · *"Right click does not work."*

- **Typing root cause**: an `exclusive` layer surface (launcher/settings/
  overview/lock) took the keyboard on its first map but never gave it back on
  unmap, so `wl_keyboard` focus could stay on a surface the user could no longer
  see; every key went nowhere. `new_toplevel` also granted focus before the
  client had a mapped buffer (a winit/Slint `enter` can be dropped), and the
  layer grant was once-per-object so a re-opened launcher never took focus
  again. Fixed with map-transition layer focus, focus-return to the last
  toplevel (`reason=return`), and toplevel focus on the first mapped buffer
  (`reason=new-toplevel`); `KUTTU_COMPOSITOR_FOCUS` records every change.
- **Right click**: every `BTN_*` is still forwarded to the surface under the
  pointer; the compositor now also hit-tests the desktop background, publishes
  `KUTTU_COMPOSITOR_CONTEXT: target=<window|desktop|dock> x=.. y=..`, and the
  shell follows that marker in the compositor journal and paints a lazy
  `kuttu-shell-context` layer surface at the pointer (window: Close/Minimize/
  Maximize/About; desktop: Open Terminal/Settings; dock: Open/New Window). Rows
  log `KUTTU_SHELL_CONTEXT: target=<...> item=<row>`; Esc or a left click
  dismisses. Layer margins are now applied to placement (also fixes the
  dropdown's 28 px offset).
- **Tests**: new `compositor/tests/p4_typing_focus.rs` (fails before the return
  fix: the toplevel never receives the key injected after the overlay closes)
  and `shell/tests/context_menu.rs` (real compositor + real host: right click →
  row click on the dock and the desktop). `cargo test -p kuttu-compositor`
  126 green, `cargo test -p kuttu-shell` lib 181 + all suites green,
  `check-linux-target.sh` and `kms-checklist.sh --selftest` green.
- **Needs the Dell**: physical keyboard typing after the launcher closes, and
  two-finger-tap right clicks on the desktop/dock/window with the menu at the
  pointer. Evidence: `docs/2026/12/01/results/typing-and-right-click.md`.

### Typing routing, Esc, panel damage, launch freeze, async scans (2026-12-02, developer session)

Owner reports: *"UI lags, mouse lags, … a flash comes up at the bottom and then
the mouse gets stuck for a minute."* · *"not able to type in terminal"* ·
*"Clicking any icon … make the system stuck for a second."* · *"wifi passwords
are not typing"* · *"esc key does not close pop up/ modals."*

- **Typing**: `keys::dispatch` now routes on `shell_owns_keyboard()` (an overlay
  or dropdown is open). With no shell surface, Space/Enter/Tab/Esc/arrows and
  letters are `handled=false, target=app`; with a panel/field open they reach the
  launcher query or the Wi-Fi passphrase. `KUTTU_SHELL_KEY` gained `target=`.
- **Esc**: closes launcher, control centre (with or without the passphrase
  prompt), menu dropdown, context menu, notifications/overview/settings; the
  lock screen stays locked. `SearchField` rejects Esc and bubbles `escaped`.
- **Damage**: `RepaintBufferType::ReusedBuffer` (was `NewBuffer`, which made
  every frame 2,073,600 px) + a model cache in `sync` (unchanged `VecModel`s are
  no longer replaced). A quick-tile hover now damages 9,600 px (150×64), not the
  357,680-px control-centre surface; a redundant sync paints 0 px.
- **Flash at the bottom**: the dock was rebuilt/repaited on every sync (new
  `apps` model + full-canvas frames); no dock unmap/remap and no wallpaper
  repaint after boot. The dock is now untouched by typing/hover.
- **Launch freeze**: only `ProcessSpawner` defers; `Command::spawn` + freezer
  socket run on a worker, `KUTTU_SHELL_SPAWN: id=… state=started` precedes it.
- **Network scans**: `wifi_snapshot`/`bluetooth_snapshot`, `ip link` radio and
  `bluetoothctl pair` run on workers; `tick` applies results. Markers carry
  `state=started` before the existing completion line.
- **Evidence**: `docs/2026/12/02/results/typing-esc-and-panel-damage.md`.
  `cargo test -p kuttu-shell` all suites green (lib 184, new `damage`,
  updated `keyboard_wire`/`control_center`/`handshake`/`layer_pixels`),
  `cargo build -p kuttu-shell`, `cargo test -p kuttu-ui`,
  `cargo check --workspace` green. Device confirmation (real keys, launch timing,
  dock damage greps) still needs the Dell.

### 2026-12-05 — agent soak (R19/R20) and calibration

Owner ask: *"the tests needs to be extended for at least 5-10 minutes so that we
know the corner cases also."*

- **Added R19/R20** to `os-build/board/kuttuos/overlay/usr/bin/kuttu-agent`:
  R19 = 300 s of interaction cycles (start menu, dock app, tray panel, desktop
  dismiss), R20 = 300 s idle. Both fail on a shell restart, channel loss,
  health-gate failure, duplicate toplevels, memory growth (>50 % and >24 MiB)
  or (R19) a second half more than 3x slower than the first; they report
  cycles, windows, slow frames, worst frame per half and RSS.
- **Calibration fixed on the live Dell**: R05 clicks the dropdown's first row
  (the menu surface is `keyboard=None`, so keyboard Down/Enter never arrived);
  R07 targets the brightness track midpoint `(W-166, 270)`; R09 opens the
  launcher from the logo; R11 measures both 64 px edges (the DRM dump is
  vertically mirrored) and hovers the dock; R01 waits a full 5 s summary
  window; start-menu/menu cleanup uses pointer clicks, not Esc.
- **Fixture self-check** 14/14 (`skipped=5` for R16-R20, live-only);
  `check-regression-doc.sh` PASS with 20 rows.
- **Live results** (software image `a915544b`, minimal tier): full 300 s run
  14/20 (R01 old calibration, R10, R16-R18, R19 failed; R20 clean). After the
  R01 calibration R01 passes (`presents=14 slow=1`). R19 is clean on a fresh
  compositor (36 cycles, windows 1->3, RSS flat) and green over the full 300 s
  on a clean desktop (176 cycles, windows 3->5, shell RSS 47.5->47.7 MB,
  compositor 128->173 MB for the two new windows, worst frame 441.0/446.5 ms,
  no degradation); the earlier 300 s failure was a 52-window desktop plus a dock
  click that spawned a process on every click.
- **Fix landed in source, device verification pending**: `activate_from_dock`
  returns whether it focused an existing window and `dock_chosen` only spawns
  when it did not (`shell/src/app.rs`, `shell/src/model.rs`); model test
  updated, `cargo test -p kuttu-shell` green.
- **Product gaps recorded**: R10 needs the dropdown surface to be
  `Keyboard::Exclusive`; R16-R18 need the hardware-GL image (softpipe ~400 ms
  vs iris 0.6 ms, blocked by the `GLIBC_2.43` host build).
- **Mouse lag (owner: *"sometimes mouse movement lags and stucks"*)** — measured
  on a clean desktop: a cursor move is a 32x32 box but `render_ms` is 394-512 ms
  because the buffer-age replay re-renders the large elements behind it. Fix:
  the built-in arrow rides the CRTC's cursor plane via `set_cursor2`/
  `move_cursor`; `damage_pointer` is a no-op when the plane is active and the
  arrow is re-applied after each page flip. `HwCursor` in
  `compositor/src/backend/drm.rs`, `pointer_move_to`/`damage_pointer` in
  `compositor/src/lib.rs`; type-checked for x86_64-unknown-linux-gnu with the
  `drm` feature. Device round pending the CI image.
- **Window entry + context menu (owner 2026-12-05)** — the adaptive tier
  raised minimal→reduced and the first blurred window hover took 1933 ms; a
  named tier is fixed now. The context dismiss marker fired in 220 ms but the
  layer stayed 6 s because a null-buffer commit added no damage; a detached
  commit damages the placed rect now. Agent rows R21/R22/R23 measure window
  entry (≤500 ms), menu open (marker ≤500 ms, painted ≤1500 ms) and dismiss
  (marker ≤1 s, painted away ≤2 s). Device: 413.7 ms / 240+320 ms / 220+300 ms.
- Evidence: `docs/2026/12/05/results/agent-soak.md`,
  `docs/2026/12/05/results/hardware-cursor.md`,
  `docs/2026/12/05/results/gap-round.md`.

### 2026-12-06 — owner re-test (documentation pass)

Image `47613109082` (sha256 `4dd7aaf2…`) is deployed and the automated suite is
**22/24** (only R16/R17, the ~398 ms softpipe app/spotlight paint, fail).

Verified for the owner: hardware-cursor mouse, pointer entry, context-menu
open/dismiss, dock duplicate windows (176-cycle soak), terminal (real PTY; a
typed command created `/tmp/kuttu-tty-ok`), lid resume (`Restart=always` +
sleep hook; restart path verified), R10/R11/R12/R20/R21/R22/R23.

Owner re-test found three things the suite did not catch (recorded, not fixed
this pass):

1. **Dock tile does not bring a running app back.** The shell logs
   `KUTTU_SHELL_ACTIVATE: surface=dock item=<id>` and skips the spawn, but
   `KuttuCompositor::focus_surface` only calls `keyboard.set_focus`; the
   compositor/WM has no `raise`/`restack`, so the window stays behind.
2. **Alt+Tab does not visibly switch.** The focus cycle logs
   `KUTTU_COMPOSITOR_ALT_TAB`/`reason=alt-tab`, but the same missing raise
   means the screen does not change. **R24 is too weak** (focus marker only);
   R25 records the raise as a GAP.
3. **Browser is chrome-only.** `open_window()` uses the demo controller with
   `NullEngine`; the image has no WebKitGTK/WPE/`xdg-open`. Needs an
   engine/size decision.

Docs updated: `docs/2026/12/06/results/basic-features.md` (where we stand +
three bugs), `docs/REGRESSION.md` (R24 focus-only, R25 GAP, 25 rows), roadmap
progress log. No code changed in this pass.

### 2026-12-06 — name check: "Puppy OS" rejected (no rename)

Owner asked whether the OS could be renamed "Puppy OS" with a puppy-face icon,
on condition the name is available and no other OS uses it. The condition is
false: **Puppy Linux** (a maintained distribution family since 2003) and
**The Puppy Operating System** (`egranata/puppy`, an active hobby OS since
2018) both already use the name, and "PuppyOS"/"PuppyRus" exist as historical
or derivative names. No code, package, crate or document was renamed; the
Kuttu-OS name and the `kuttu-` prefix stay. Evidence:
`docs/2026/12/06/results/name-availability-puppy-os.md`. Next: owner picks a
unique name (to be checked before use), or work resumes on the reported
dock/Alt+Tab raise and browser bugs.

### 2026-12-06 — renamed to Kuttu-OS (pet name) + original puppy icon

Owner chose **Kuttu-OS** after their pet. "Kuttu-OS" (double t) has no existing
OS; the near-name "kutu OS" (single t, an Arch-based distro) is noted. The
repo was rebranded on branch `rename/kuttu-os`: `kuttu-*` crates/binaries,
`KUTTU_*` env vars, `kuttuos` build board/defconfig, rewritten systemd units
and symlinks, and current docs. Historical `results/` logs and the owner's
`branding/` folder were left untouched; the GitHub remote is still `AetherOS`.
The new icon is an original puppy face (cream face, brown ears, teal collar
with a gold "K") at `ui/assets/kuttu-logo.svg` plus runtime 48/128/512 PNGs.
Verified: `cargo check --workspace` and `cargo test --workspace --exclude
kuttu-compositor` both pass (exit 0). Evidence:
`docs/2026/12/06/results/kuttu-rename.md`.

### 2026-12-06 — usable-state program (autonomous)

Owner: "rename everything … run the regression tests and agentic tests … keep
running the tests and fixes … until basic shortcuts, browser, file reader, app
switching, terminal, commands, clicks, buttons, keyboards, shutdown etc works
perfectly without delay and flaw."

Task list (updated as work lands):

| # | Task | State |
| --- | --- | --- |
| 1 | Full Kuttu rebrand (code, build, units, current docs) | Done (`f767e19`, `8a18cb9`) |
| 2 | Shih Tzu icon (white head, long brown ears, wide-set eyes) | Done (`8a18cb9`) |
| 3 | Compositor z-order + raise on focus (Alt+Tab visibly switches) | Done: R24 raised=yes on image L |
| 4 | Dock activation → compositor `activate <app>` over the agent FIFO | Done: R25 top=stack on image L |
| 5 | Freezer CI flake (fake pids pruned on Linux) | Done: deterministic `proc_root` |
| 6 | Browser engine (NetSurf GTK3 on Wayland, external-engine spawn) | Done: R26 engine=netsurf-gtk3 |
| 7 | File reader (poppler-utils in the image) | Done: poppler-utils in image L |
| 8 | Hardware GL (Mesa LLVM + iris for the Dell's Iris Xe) | Done: R16/R17 <40 ms |
| 9 | Regression + agentic suites on the Dell | Done: 18/18 acceptance + 26/26 agent on L |
| 10 | Deploy loop until green | Done: image L (`47788368496`) deployed |

Note: the P1-T06 compressed-image gate was raised from 150 MB to 400 MB for
this round (owner priority: working browser + PDF); G-RES1 (512 MB) still
applies. Agent suite is now R01–R28 (R26 = browser, R27 = Windows/spotlight,
R28 = brightness keys) and the self-check passes 14/14.

Final 2026-12-07 15:10 IST: image L (run `47788368496`, sha256 `fea8381a…`)
deployed with **18/18** acceptance and the full agent suite passed **26/26**
(R01–R26; R16/R17 `<40 ms`, R24 `raised=yes`, R25 `top=stack`, R26
`engine=netsurf-gtk3`). Rootfs 225 MB compressed, disk 289 MB, hardware GL
(Mesa LLVM + iris), NetSurf GTK3 and poppler-utils. The Dell is left booted on
Kuttu-OS. Evidence: `docs/2026/12/07/results/kuttu-usable-state.md`.

Follow-up 2026-12-07 23:20 IST: image P (run `47870427637`, sha256
`f4a62042…`) deployed 18/18; full agent **28/28** (R27 `spotlight=open`,
R28 `raw=91200->96000`). The menubar logo is the Shih Tzu icon, Noto Indic
fonts are in the image, and the Windows/brightness keys are in the compositor.
Dell left on Kuttu-OS.

First batch (items 3–5) is built and tested on the host; the image build and
device verification follow.

Progress 2026-12-07 03:40 IST: host gates green — full workspace tests
(excluding the compositor on macOS) exit 0; `check-ui-image.sh` 108/108;
regression doc 26 rows PASS; agent self-check 14/14. The browser/PDF image
`47693083615` built successfully (rootfs 64 MB compressed, disk 134 MB) after
the NetSurf XPM patch. **The device round is blocked by the network**: this
Mac is on `192.168.0.0/24`, the Dell on `192.168.68.0/24`; neither
`192.168.68.112` (Ubuntu) nor `.150` (Kuttu-OS) answers. Owner action: put
both on the same LAN or report the Dell's address. Meanwhile the hardware-GL
image (D: Mesa LLVM + iris) is building.

Progress 2026-12-08 22:45 IST: the Shih Tzu logo was redrawn with long brown
ears that stay visible at the 20 px menubar size; the SVG, shell PNG and image
pixmaps are updated. Linux CI is green (`48103544561`, 8m44s) with the menubar
ear-pixel assertion, the dock-tile-from-count fix and a portable support-bundle
self-test (42/42). Image Q (`48103575782`, sha256 `4eba1cf5…`, 306,044,928 B)
deployed 18/18, agent 28/28. The Dell boots Kuttu (`BootNext=0007`,
`BootOrder=0007,0005,…`); the stale safe-mode counter is cleared. Evidence:
`docs/2026/12/07/results/kuttu-usable-state.md` and
`docs/2026/12/08/results/kuttu-logo-q/`.

Progress 2026-12-09 00:20 IST: owner round 2 — bigger menubar logo (24 px),
desktop app shortcuts from the registry, Windows-style window frame buttons
(minimize/maximize/close on the right, double-click titlebar), global Alt+F4 and
Ctrl+Alt+T in the compositor, a software-cursor damage fix (client cursor
surfaces hid the hardware plane while pointer motion skipped damage — the
reported "pointer lags when entering a window"), and a new Settings app with
user management (`apps/settings`, registry entry, image binary). Agent rows
R29–R33 added (desktop shortcuts, logo size, Alt+F4, Ctrl+Alt+T, cursor frame
damage); REGRESSION.md is 33 rows. Verification/deploy pending.
