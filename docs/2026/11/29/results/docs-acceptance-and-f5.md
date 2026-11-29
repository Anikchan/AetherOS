# D6 — Two documentation debts closed: DA-AC-05/06 acceptance rows, F5 boot manager

- **Session**: senior-developer subagent (documentation territory), 2026-11-29.
- **Mission**: two debts other sessions recorded and could not fix themselves
  (their territory did not include these files).
  1. Flip `DA-AC-05` and `DA-AC-06` in `F8-default-apps.md` §6 using the proof
     the apps session left in
     `docs/2026/11/29/results/apps-window-proof-and-gaps.md` §7.
  2. Resolve the F5 §5 boot-manager conflict (document says systemd-boot; image
     and installer boot GRUB).
- **Changes are documentation only.** No `apps/**`, `installer/**`, `os-build/**`
  or workflow file was touched.

## 1. Changed claims and their evidence

### 1.1 `DA-AC-05` — Documents opens a 200-page PDF and searches it

| | |
| --- | --- |
| File | `docs/2026/11/17/os-addendum-1/F8-default-apps.md` §6 |
| Before | `Blocked` — "the poppler adapter is implemented and reports `NotAvailable` when `pdftoppm`/`pdftotext` are missing; no PDF tooling on the dev host" |
| After | **Pass (headless, 2026-11-29)** — `apps/documents/tests/pdf_real.rs` generates a real 200-page PDF and opens it through the real poppler adapter: 200 pages from `pdfinfo`, exactly one search hit on page 150, first page and page 150 rendered and decoded; the test found and fixed the missing `pdftoppm -singlefile` |
| Proof | `apps/documents/tests/pdf_real.rs`; the run and the bug it found are recorded in `docs/2026/11/29/results/apps-window-proof-and-gaps.md` §2 and §7 |
| Own re-run (this session) | `cargo test -p aether-documents --test pdf_real -- --nocapture` → `test a_200_page_pdf_opens_and_searches_with_real_poppler ... ok`, 1 passed in 0.50 s, **no `SKIP` line**, so the real `pdftoppm`/`pdftotext`/`pdfinfo` (Homebrew poppler) ran |

### 1.2 `DA-AC-06` — Player plays the test files for each supported format

| | |
| --- | --- |
| File | same table |
| Before | `Blocked` — "GStreamer is not installed on the dev host; transport/playlist logic is tested with the mock engine" |
| After | **Pass (headless, 2026-11-29, real GStreamer 1.28)** — `apps/player/tests/real_tools.rs` generates, discovers and plays one file per base codec (WAV, FLAC, Vorbis, Opus, MP3, VP8, Theora) through the real `gst-play-1.0`/`gst-discoverer-1.0`, with a fakesink wrapper in place of the audio device; the test found and fixed the discoverer parser that ignored `audio #0:` lines. Audible output on the device stays device-gated |
| Proof | `apps/player/tests/real_tools.rs`; `docs/2026/11/29/results/apps-window-proof-and-gaps.md` §3 and §7 |
| Own re-run (this session) | `cargo test -p aether-player --test real_tools -- --nocapture` → `PLAYED 7 formats with real GStreamer: ["wav/pcm", "flac", "vorbis/ogg", "opus/ogg", "mp3", "vp8/webm", "theora/ogg"]; not encodable on this host: []`, `test result: ok. 1 passed`, 2.72 s |

Both rows keep the qualification the apps session recorded (§5/§6 of that
document): the runs are **headless** and used host toolchains, not the device.
`DA-AC-09`/`DA-AC-10` (cold launch, idle cost) and audible playback are still
device-gated and were not touched.

### 1.3 `F8-default-apps.md` §6 evidence footer

Added `docs/2026/11/29/results/apps-window-proof-and-gaps.md` (section 7) next
to the existing 2026-11-23 evidence, so the two flipped rows cite their source
from the acceptance table itself.

### 1.4 Roadmap `P4-T13` / `P4-T14` "Done when" cells only

| File | Row | Before | After |
| --- | --- | --- | --- |
| `docs/2026/11/16/os-project/03-roadmap-plan.md` (P4 table, default-apps block) | P4-T13 | `DA-AC-05 passes` | `DA-AC-05 passes (Pass headless 2026-11-29, apps/documents/tests/pdf_real.rs)` |
| same | P4-T14 | `DA-AC-06 passes` | `DA-AC-06 passes (Pass headless 2026-11-29, apps/player/tests/real_tools.rs; audible output device-gated)` |

**Nothing else in `03-roadmap-plan.md` was edited.** The P4 tracker row
(section 4) still reads "T01–T18b implemented and headless-verified … T13 PDF,
T14 Player" — the coordinator owns it. Suggested coordinator edit, not applied:
append to that cell "2026-11-29: DA-AC-05/06 flipped to Pass (headless) on the
real poppler / real GStreamer tests (`apps-window-proof-and-gaps.md` §7)."

### 1.5 F5 §5 boot chain — GRUB is the default, systemd-boot is the option

| | |
| --- | --- |
| File | `docs/2026/11/16/os-project/features/05-installer-dual-boot.md` §5 |
| Before | three lines: "systemd-boot is installed to the EFI System Partition…"; "AetherOS boots through a signed unified kernel image (D4)"; "Windows keeps its own boot files…" |
| After | a decision paragraph plus six bullets: GRUB default for UEFI (standalone `\EFI\aether\grubx64.efi`, generated `boot/grub/grub.cfg`, `grub-script-check`, `efibootmgr --create` + read-back); the image's own `\EFI\BOOT\BOOTX64.EFI` + `/boot/grub/grub.cfg` + `/bzImage` layout; `--boot-manager systemd-boot` as the option; Windows chainloaded by ESP path; Secure Boot as the future signed variant (shim → systemd-boot → UKI) with no UKI built or signed today; legacy BIOS always GRUB |

**Decision: change the document, not the code.** Reason recorded in the file:
the image is the part that is built and booted, systemd-boot exists only as a
dry-run plan, and registering a manager the ESP does not boot from produces a
ghost boot entry.

Evidence that GRUB is what ships:

| Claim | Evidence (read this session) |
| --- | --- |
| The image's ESP carries standalone GRUB + `grub.cfg` + `bzImage` | `os-build/board/aetheros/post-image.sh`, header and lines 37–73: `grubx64.efi`/`grub-mkimage` → `efi-part/EFI/BOOT/BOOTX64.EFI`, `boot/grub/grub.cfg`, `cp bzImage efi-part/bzImage`; the `grub.cfg` it writes has a `menuentry "AetherOS"` with `linux /bzImage root=PARTUUID=…` and no Windows entry (that is added at install time) |
| That GRUB ESP actually boots under UEFI firmware | Roadmap P1-T05 is **Done (2026-11-23, S1)**: UEFI boot test PASS, CI run 45141636923 `S_UEFI_BOOT_OK` (33 s TCG), root cause fixed by preferring `linuxefi` over `linux` in `post-image.sh`; bare-metal screendump shows the login prompt. This session did not re-run it |
| The installer defaults to GRUB, systemd-boot selectable | `installer/src/bootloader.rs`: `Manager` enum (`Grub`, `SystemdBoot`), `BootOptions::default()` sets `manager: Manager::Grub` with the comment "The image we ship boots GRUB from the ESP, so a systemd-boot entry would point at a binary that is not installed"; test `the_default_uefi_manager_is_grub_because_that_is_what_the_image_boots` asserts `efibootmgr --create` names `GRUB_EFI_LOADER`, not `SYSTEMD_BOOT_LOADER`, and that `grub.cfg` chainloads `\EFI\Microsoft\Boot\bootmgfw.efi` |
| systemd-boot is genuinely available as an option | `os-build/buildroot/aetheros_defconfig` line 55 `BR2_PACKAGE_SYSTEMD_BOOT=y` (the binary is in the image at `/usr/lib/systemd/boot/efi/systemd-bootx64.efi`, the installer's `SYSTEMD_BOOT_SOURCE`) |
| No UKI, nothing signed | the ESP holds `/bzImage`; the previous §5 claim of a signed UKI was false for this image and is corrected; Secure Boot stays deferred (P8-T05, `docs/2026/11/26/results/p8-t05-secure-boot-deferred.md`) |

### 1.6 `plan.md` progress log

`docs/2026/11/17/os-implementation/plan.md` progress log gained one 2026-11-29
entry (S-dev docs) recording both decisions, the honest scope of the flipped
rows (headless, host toolchains, CI skips) and the ADR-010 follow-up, pointing
at this file.

## 2. What I could not verify, or had to leave to another owner

1. **Image boot not re-run here.** I read `post-image.sh` and the defconfig, and
   I did not rebuild `aetheros-efi.img` or boot it in QEMU in this session. The
   "the image boots GRUB" claim rests on the script plus the earlier P1-T05
   evidence (CI run 45141636923 `S_UEFI_BOOT_OK`, bare-metal screendump), not on
   a boot executed now. The ESP *content* (GRUB binary, `grub.cfg`, `/bzImage`)
   is what I verified directly.
2. **Linux run of `pdf_real` still not claimed.** The apps session's poppler
   evidence was the macOS host run (its Docker run died of disk exhaustion while
   linking). My re-run is also macOS. Linux poppler is not claimed.
3. **CI never runs either real-tool test.** `.github/workflows/ci.yml` installs
   neither poppler nor GStreamer, so `pdf_real` and `real_tools` print `SKIP` on
   `ubuntu-latest`. Adding `poppler-utils` and `gstreamer1.0-tools
   gstreamer1.0-plugins-{base,good,ugly}` to the workflow's system-dependency
   step would make both rows machine-checked in CI — workflow is another
   session's territory, so not done here.
4. **`installer/src/**` now disagrees with F5 in three places** (out of my
   territory, no code edited):
   - `installer/src/bootloader.rs` module docstring, line 5: "**UEFI**:
     systemd-boot is copied to the ESP…" — the first bullet still describes the
     non-default branch.
   - `installer/src/planner.rs` lines 414 and 442: the dry-run detail strings say
     "Install systemd-boot; keep the Windows Boot Manager" and "Install
     systemd-boot", and line 691 asserts `text.contains("systemd-boot")`. That
     is user-visible text telling the user the wrong manager for the default
     path. **Recommended follow-up (installer session): make the detail string
     name the chosen `Manager`.**
   - `installer/src/bin/aether-installer.rs` line 24 doc comment: "`boot-plan`
     prints the exact bootloader commands for UEFI (systemd-boot plus …)".
5. **ADR-010 and D4 still say systemd-boot.** `design/internal-architecture.md`
   line 111 (ADR-010 "Boot with systemd-boot and signed UKI", status Accepted)
   and `design/image-build-design.md` lines 133–154 (boot chain and Secure Boot
   signing) describe systemd-boot only. F5 §5 now states the implementation
   reality and names P8-T05 as the point where systemd-boot becomes the default
   again, but the ADR amendment itself is an owner/planner decision. Also
   `01-blueprint.md` line 110 and `F11-speed-and-responsiveness.md` line 21
   ("systemd-boot with no menu delay") repeat the old chain as a target.
6. **INS-AC-04/05/06/07/09 remain hardware-gated** and were not touched; nothing
   in this change claims an install was performed.

## 3. Files changed by this task

| Path | Change |
| --- | --- |
| `docs/2026/11/17/os-addendum-1/F8-default-apps.md` | §6 `DA-AC-05` and `DA-AC-06` rows flipped to Pass with their proof; evidence footer cites the 2026-11-29 apps document |
| `docs/2026/11/16/os-project/features/05-installer-dual-boot.md` | §5 rewritten: GRUB default, systemd-boot option, decision and reason, UKI claim corrected |
| `docs/2026/11/16/os-project/03-roadmap-plan.md` | only the two P4 "Done when" cells (P4-T13, P4-T14); tracker untouched |
| `docs/2026/11/17/os-implementation/plan.md` | one progress-log entry describing both decisions |
| `docs/2026/11/29/results/docs-acceptance-and-f5.md` | this D6 record |

## 4. Verification run in this session

| Check | Command | Result |
| --- | --- | --- |
| Real poppler (DA-AC-05) | `cargo test -p aether-documents --test pdf_real -- --nocapture` | 1 passed, 0.50 s, real poppler invoked (no `SKIP`) |
| Real GStreamer (DA-AC-06) | `cargo test -p aether-player --test real_tools -- --nocapture` | 1 passed, 2.72 s, 7/7 base codecs played, none reported unencodable |
| Documentation consistency | `grep -n "systemd-boot"` over `docs/`, `installer/`, `os-build/` | remaining statements are the flagged ones in §2.4 and §2.5 |
