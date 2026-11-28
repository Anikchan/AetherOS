# D6 — P8-T04 bootloader install plan (UEFI and legacy BIOS)

- **Task**: P8-T04 — "Bootloader install with Windows entry (UEFI and legacy BIOS)"
- **Roadmap "Done when"**: boot menu with both systems; INS-AC-04 and INS-AC-09 pass.
- **Session**: senior-developer subagent (installer territory), 2026-11-29.
- **Scope of this change**: the *plan*. Every command is generated, ordered and
  guarded in pure Rust and printed as a dry run; nothing is executed here.

## 1. Acceptance criteria read from the roadmap and the feature file

From `docs/2026/11/16/os-project/03-roadmap-plan.md` (P8-T04) and
`docs/2026/11/16/os-project/features/05-installer-dual-boot.md`:

| ID | Criterion | State after this change |
| --- | --- | --- |
| INS-06 | Boot menu shows AetherOS and Windows Boot Manager; default and timeout configurable | Generated (`grub.cfg` or `loader.conf` + entries, `--timeout`, `--boot-manager`) — implemented |
| INS-13 | Legacy BIOS install on MBR disks with GRUB; Windows BIOS installs detected and added to the menu | Generated (`grub-install --target=i386-pc` + deterministic `grub.cfg` with `chainloader +1`) — implemented |
| INS-AC-04 | Install beside Windows 11 on 3 machines; both systems boot | **Hardware-gated**: needs the live image on the owner's machines |
| INS-AC-09 | Legacy BIOS install on an MBR machine; both systems boot | **Hardware-gated**: needs an MBR machine |

## 2. What existed before

`installer/src/boot.rs` rendered systemd-boot entry files only. There was:

- no command list, so the bootloader install itself had no dry run,
- no `efibootmgr` step, so the UEFI firmware was never told about the new entry,
- no legacy BIOS path at all (INS-13 was unstarted),
- no refusal for the cases that produce a dead menu entry or a changed boot order.

## 3. Implementation

New module `installer/src/bootloader.rs` (exported from `installer/src/lib.rs`):

- `Firmware::{Uefi, LegacyBios}` with a strict parser (`uefi|efi`, `bios|legacy|legacy-bios`).
- `Manager::{Grub, SystemdBoot}` — two UEFI boot managers, `--boot-manager`.
  **Default is GRUB**, because that is what the shipped image boots:
  `os-build/board/aetheros/post-image.sh` writes a standalone GRUB to
  `\EFI\BOOT\BOOTX64.EFI` plus `boot/grub/grub.cfg` with `linux /bzImage`. A
  systemd-boot default would register an entry for a binary the image does not
  install — a guaranteed dead entry.
- `CommandStep { program, args, detail, modifies_boot }` with `render()` that
  shell-quotes, plus `mentions_boot_order()` and `deletes_entry()` predicates.
- `parse_efibootmgr()` → `Nvram { current, order, entries }` (labels, active
  flag, device paths). Unreadable output is an error, never an empty guess.
- `select_esp(disk, requested)` — refuses 0 ESPs and 2+ ESPs without `--esp-part`.
- `plan_uefi()` — directory creation, copy of the boot manager, menu file
  generation, menu syntax check, one `efibootmgr --create --disk … --part …
  --label AetherOS --loader …`, then a non-modifying `efibootmgr` read-back.
- `plan_legacy()` — `grub-install --target=i386-pc --boot-directory=… --recheck
  --no-floppy DEV`, a deterministic `grub/grub.cfg` (`menuentry 'AetherOS'` +
  `menuentry 'Windows Boot Manager'` with `chainloader +1`), and
  `grub-script-check` on the generated file. No `os-prober`, so a missing helper
  cannot silently drop the Windows entry.
- `BootPlan::guard()` — invariants enforced on every plan:
  - no `--bootorder`/`-o` argument anywhere (the one-shot `BootNext` design and
    the 2026-11-27 "entry became permanent" incident both forbid rewriting the
    order),
  - the deleted-entry list may never contain a Windows entry,
  - every NVRAM write must be preceded/followed by a read-back (the ghost-entry
    failure mode from the re-flash incident).

Refusals (`BootError`), each with its own test:

| Refusal | Why |
| --- | --- |
| `Removable` | never install a bootloader on the live USB |
| `NoEsp` / `EspTooSmall` / `AmbiguousEsp` | a UEFI entry cannot exist, would not fit, or the target is ambiguous |
| `NvramUnreadable` | creating an entry blind can duplicate or clobber one |
| `WindowsEfiMissing` | the Windows menu entry would point at a file that is not there |
| `AlreadyRegistered` (needs `--replace`) | a stale `AetherOS` entry must be replaced deliberately |
| `LegacyOnGptWithoutBiosBoot` | `grub-install i386-pc` cannot store `core.img` |
| `LegacyWithUefiWindows` | chainloading a UEFI Windows gives a dead Windows entry |
| `WindowsBootPartitionUnknown` / `RootPartitionUnknown` | no guessing of `set root=` |
| `UnknownFirmware` / `UnknownManager` | a typo must not silently pick a default |

Also fixed in `installer/src/disk.rs`: the partition table was guessed as GPT
whenever any partition type name was present, so an MBR disk was reported as GPT
and the legacy plan could refuse the wrong thing. `lsblk` now requests `PTTYPE`
and the parser trusts it (`dos` → `PartitionTable::Dos`), keeping the old
heuristic only as a fallback for fixtures without the field.

CLI: `aether-installer boot-plan --disk DEV [--firmware uefi|bios]
[--boot-manager grub|systemd-boot] [--esp-part N] [--esp-mount PATH]
[--nvram FILE] [--esp-file PATH]… [--no-windows] [--windows-bios]
[--windows-boot-part N] [--bios-grub] [--root-part N] [--replace] [--timeout N]
[--grub-efi PATH] [--json]`, plus `--lsblk-json FILE` on every subcommand so a
plan can be reviewed on a host without `lsblk`. When `--esp-mount` is a real
mounted ESP the installer lists its files itself, so the Windows-loader check is
a fact rather than an assumption.

## 4. Tests

```
$ cargo test -p aether-installer
lib                                   52 passed
tests/bootloader_plan.rs               13 passed
tests/fuzz_inputs.rs                    3 passed
tests/luks_plan.rs                      5 passed
$ cargo clippy -p aether-installer --all-targets
(no warnings from the new module)
```

`installer/tests/bootloader_plan.rs` drives the real fixtures
(`installer/testdata/lsblk-win11-uefi.json`, `lsblk-win10-mbr.json`,
`efibootmgr-win11.txt`) through the same functions the live image calls:
ordering (ESP writes before the NVRAM entry, read-back last), both menu entries,
the GRUB chainloader, the manager choice, and the refusal matrix above. Two
tests inject a `--bootorder` command and a Windows entry deletion into an
otherwise valid plan and assert the guard refuses them, so a future edit cannot
reintroduce either.

## 5. Dry-run transcripts (this host, macOS — no disks touched)

UEFI with Windows 11, default manager (GRUB — matches the shipped image):

```
$ cargo run -q -p aether-installer -- boot-plan --disk /dev/nvme0n1 --firmware uefi \
    --esp-part 1 --root-part 4 --lsblk-json installer/testdata/lsblk-win11-uefi.json \
    --nvram installer/testdata/efibootmgr-win11.txt \
    --esp-file '\EFI\Microsoft\Boot\bootmgfw.efi'

Bootloader plan (dry run) — /dev/nvme0n1 — Uefi — Grub
ESP: /dev/nvme0n1p1 (536.9 MB) mounted at /mnt/aether-esp
Windows chainload: \EFI\Microsoft\Boot\bootmgfw.efi
Windows Boot Manager entry kept: true

Files (1):
  --- /mnt/aether-esp/boot/grub/grub.cfg
      set default=0
      set timeout=5

      menuentry 'AetherOS' {
        linux /boot/bzImage root=PARTUUID=<ROOT-PARTUUID> quiet loglevel=3
      }

      menuentry 'Windows Boot Manager' {
        insmod chain
        chainloader \EFI\Microsoft\Boot\bootmgfw.efi
      }

Commands (6):
  1. mkdir -p /mnt/aether-esp/EFI/aether
     Create the boot manager and menu directories on the ESP
  2. mkdir -p /mnt/aether-esp/boot/grub
     Create the boot manager and menu directories on the ESP
  3. cp /usr/lib/grub/x86_64-efi/grubx64.efi /mnt/aether-esp/EFI/aether/grubx64.efi
     Install the standalone GRUB EFI binary on the ESP
  4. grub-script-check /mnt/aether-esp/boot/grub/grub.cfg
     Validate the generated grub.cfg before the firmware is pointed at it
  5. efibootmgr --create --disk /dev/nvme0n1 --part 1 --label AetherOS --loader '\EFI\aether\grubx64.efi'
     Register AetherOS in the EFI NVRAM (appends to BootOrder, never rewrites it)
  6. efibootmgr
     Read the entries back and confirm the AetherOS entry (Boot####) exists
BOOT_PLAN_OK dry_run=true commands=6 windows_kept=true
```

UEFI with the systemd-boot manager (F5 section 5 variant, `--boot-manager systemd-boot`):

```
  4. cp /usr/lib/systemd/boot/efi/systemd-bootx64.efi /mnt/aether-esp/EFI/systemd/systemd-bootx64.efi
  5. efibootmgr --create --disk /dev/nvme0n1 --part 1 --label AetherOS --loader '\EFI\systemd\systemd-bootx64.efi'
  6. efibootmgr
BOOT_PLAN_OK dry_run=true commands=6 windows_kept=true
```

Legacy BIOS, MBR machine:

```
$ cargo run -q -p aether-installer -- boot-plan --disk /dev/sda --firmware bios \
    --lsblk-json installer/testdata/lsblk-win10-mbr.json --windows-boot-part 1 --root-part 3

Bootloader plan (dry run) — /dev/sda — LegacyBios
Windows chainload: (msdos1) chainloader +1
Windows Boot Manager entry kept: true

Files (2):
  --- /mnt/aether-root/grub/grub.cfg
      set default=0
      set timeout=5
      insmod part_msdos
      insmod ext2
      set root=(msdos3)
      menuentry 'AetherOS' {
        set root=(msdos3)
        linux /boot/vmlinuz-aetheros root=PARTUUID=<ROOT-PARTUUID> quiet loglevel=3
        initrd /boot/initramfs-aetheros.img
      }
      menuentry 'Windows Boot Manager' {
        insmod part_msdos
        insmod chain
        set root=(msdos1)
        chainloader +1
      }
  --- /mnt/aether-root/grub/aether-menu.stamp
      generated by aether-installer (P8-T04)

Commands (3):
  1. mkdir -p /mnt/aether-root/boot/grub
  2. grub-install --target=i386-pc --boot-directory=/mnt/aether-root/boot --recheck --no-floppy /dev/sda
  3. grub-script-check /mnt/aether-root/boot/grub/grub.cfg
BOOT_PLAN_OK dry_run=true commands=3 windows_kept=true
```

Refusals (all exit 1, no writes):

```
$ boot-plan --disk /dev/nvme0n1 --firmware bios --lsblk-json …/lsblk-win11-uefi.json --windows-boot-part 1 --root-part 4
BOOT_PLAN_REFUSED GPT disk without a bios_grub partition; grub-install --target=i386-pc cannot store its core image

$ boot-plan --disk /dev/nvme0n1 --firmware uefi --esp-part 1 --lsblk-json … \
    --nvram …/efibootmgr-win11.txt --esp-file '\EFI\systemd\systemd-bootx64.efi'
BOOT_PLAN_REFUSED Windows is installed but \EFI\Microsoft\Boot\bootmgfw.efi is missing from the ESP; its menu entry would not boot

$ boot-plan --disk /dev/nvme0n1 --firmware uefi --esp-part 1 --lsblk-json …   (no efibootmgr on macOS, no --nvram)
BOOT_PLAN_REFUSED cannot read the UEFI boot entries; refusing to create an entry blind (efibootmgr output missing)

$ boot-plan --disk /dev/nvme0n1 --firmware uefi --esp-part 1 --boot-manager lilo …
BOOT_PLAN_REFUSED unknown boot manager "lilo"; use grub or systemd-boot
```

## 6. What remains hardware-gated, and the exact command

The generated commands are not executed by the tests. On the AetherOS live USB
on the target machine, with the ESP and the new root already mounted by the
installer:

```bash
# UEFI machine with Windows (INS-AC-04) — print the plan first, then execute it
sudo /usr/bin/aether-installer boot-plan \
  --disk /dev/nvme0n1 --firmware uefi --esp-part 1 \
  --esp-mount /mnt/aether-esp --root-part 4
# after reviewing it, the printed commands in order, ending with:
sudo efibootmgr            # read-back: the AetherOS Boot#### entry must be listed

# Legacy BIOS machine (INS-AC-09)
sudo /usr/bin/aether-installer boot-plan \
  --disk /dev/sda --firmware bios --windows-boot-part 1 --root-part 3
sudo grub-install --target=i386-pc --boot-directory=/mnt/aether-root/boot --recheck --no-floppy /dev/sda
sudo grub-script-check /mnt/aether-root/boot/grub/grub.cfg
```

Still open, and why:

- **INS-AC-04 / INS-AC-09**: need real firmware, the real ESP and a real Windows
  install; only the machine can prove that a firmware boots from the entry.
- **The live image must execute the plan**: the installer UI still only prints
  the dry run; wiring "Install" to run these steps is image-side work
  (`installer/LIVE-USB.md`), not this module.
- **`/boot/bzImage` and the root `PARTUUID`**: the generated menu uses the kernel
  path the image ships and the `<ROOT-PARTUUID>` token, which the install step
  must fill in after `mkfs` (same pattern as the LUKS UUID).
- **F5 section 5 says systemd-boot**; the shipped image boots GRUB. Both are
  implemented, GRUB is the default. One of the two documents must be updated
  after the first hardware install (flagged for the planner).
- **Secure Boot** stays deferred (P8-T05): neither generated entry is signed.
