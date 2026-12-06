# Rename: AetherOS → Kuttu-OS

- Date: 2026-12-06
- Trigger: owner asked to name the OS after their pet, "Kuttu-OS", with a
  matching icon.
- Branch: `rename/kuttu-os` (backup of the pre-rename tree: `backup/pre-kuttu`).

## Name availability

| Check | Result |
| --- | --- |
| Exact "Kuttu-OS" | **No existing OS found.** |
| "kutu OS" (single t) | An Arch-based desktop distro project exists (`github.com/kutuso/os`, PyPI `kutu-doctor`, Sep 2026). Different spelling; noted as a near-name. |
| "Kuttu" | A Windows garment-shop application (`kuttu.org`). Not an OS. |
| "Kutter OS" | A Kubernetes distro. Different name. |

Conclusion: "Kuttu-OS" (double t) is free as an OS name; the single-t "kutu OS"
is a near-name to be aware of.

## What was renamed

- **Crate/package prefix**: `aether-*` → `kuttu-*`, imports `aether_*` →
  `kuttu_*`.
- **Environment variables**: `AETHER_*` → `KUTTU_*` (219 files).
- **Binaries**: `aether-compositor` → `kuttu-compositor`, `aether-shell-host` →
  `kuttu-shell-host`, `aether-agent` → `kuttu-agent`, `aetherctl` →
  `kuttuctl`, and so on.
- **Build tree**: `os-build/board/aetheros/` → `os-build/board/kuttuos/`,
  `aetheros_defconfig` → `kuttuos_defconfig`, `aether.fragment` →
  `kuttu.fragment`.
- **Systemd units and symlinks**: `aether-*.service/.timer` → `kuttu-*`, with
  `Wants=` and symlink targets rewritten.
- **Runtime paths**: `/run/aether*`, `/etc/aether*`, `/var/log/aether*` →
  `/run/kuttu*`, `/etc/kuttu*`, `/var/log/kuttu*`.
- **Docs**: current design, roadmap, plan and `REGRESSION.md` now use
  Kuttu-OS / `kuttu-*` commands.
- **Totals**: 74 paths (one directory move plus 53 file renames) and 476 tracked
  text files rewritten; 3 remaining `AetherOS` strings are the GitHub remote
  URL, intentionally kept.

## Deliberately not changed

- `docs/2026/11/17/branding/` — owner-created files (project rule 9); recorded
  and left for the owner.
- `docs/**/results/**` — historical evidence logs, left truthful to the build
  they describe.
- The GitHub remote `https://github.com/Anikchan/AetherOS.git` — the repository
  still has that name; renaming it on GitHub is an owner action.

## Icon

Original puppy-face mark, no reused logo:

- Source: `ui/assets/kuttu-logo.svg`
- Runtime: `os-build/board/kuttuos/overlay/usr/share/pixmaps/kuttu-logo.svg`
  plus 48/128/512 px PNGs, and an hicolor scalable copy.
- Preview: `docs/2026/12/06/results/kuttu-logo-512.png`
- Design: a 5-month-old Shih Tzu puppy — white head, long brown floppy ears,
  wide-set black eyes, a white topknot, short white muzzle, tiny tongue, and a
  teal collar with a gold "K" tag. It is an original drawing matched to the
  owner's pet Kuttu.

## Verification

- `cargo check --workspace` (with `LIBRARY_PATH=$(brew --prefix)/lib`):
  **PASS** (warnings only, 34.79 s).
- `cargo test --workspace --exclude kuttu-compositor`: **PASS** (exit 0,
  zero FAILED lines). Two rename-side fixtures were corrected: the installer
  now recognises `Kuttu-OS` (hyphenated) NVRAM labels as its own, and the shell
  search test uses a query that is still a late subsequence of `KuttuPad`.

## Open / next

- Owner: confirm the icon should be a dog (vs. the pet's actual species/colour)
  and whether to rename the GitHub repository to KuttuOS.
- Developer: after tests, commit and push; then resume the reported dock-raise
  and Alt+Tab-raise fixes (R24/R25) and the browser-engine decision.
