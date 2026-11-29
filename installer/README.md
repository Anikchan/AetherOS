# aether-installer — installer core (P8)

Detection, pre-checks, partition planning, boot menu rendering and uninstall
planning are pure and tested. Disk writes run only from the AetherOS live
image; this crate produces and validates the dry run.

## Commands

```bash
aether-installer detect [--json]
aether-installer hardware [--json]
aether-installer plan --disk /dev/nvme0n1 --mode alongside --root-gib 64 \
  --backup-confirmed [--json]
aether-installer plan --disk /dev/nvme0n1 --mode erase --confirm /dev/nvme0n1
aether-installer boot-plan --disk /dev/nvme0n1 --firmware uefi --esp-part 1 \
  --esp-mount /mnt/aether-esp [--json]
aether-installer boot-plan --disk /dev/sda --firmware bios --windows-boot-part 1 \
  --root-part 3
aether-installer uninstall-plan --disk /dev/nvme0n1 [--grow-windows] [--nvram FILE]
aether-installer uninstall --disk /dev/nvme0n1 [--grow-windows] [--nvram FILE] \
  --apply --yes [--journal FILE]
aether-installer apply --plan plan.json   # refused outside the live image
```

`--lsblk-json FILE` and `--nvram FILE` replace the live probes with fixtures, so
the same plans can be reviewed (and tested) on a host without `lsblk`/`efibootmgr`.

## Bootloader plan (P8-T04)

`boot-plan` prints the exact commands; it never runs them.

- UEFI: `mkdir` the ESP directories, copy the boot manager, write the menu
  (`boot/grub/grub.cfg`, or `loader.conf` plus entries with
  `--boot-manager systemd-boot`), check the menu syntax, then a single
  `efibootmgr --create --disk DEV --part N --label AetherOS --loader …` and a
  read-back `efibootmgr`. `BootOrder` is never written and the Windows Boot
  Manager entry is never deleted. The default manager is GRUB because that is
  what the shipped image boots (`os-build/board/aetheros/post-image.sh`).
- Legacy BIOS (INS-13): `grub-install --target=i386-pc` on the disk plus a
  generated `grub.cfg` that chainloads Windows from its own partition boot
  sector. No `os-prober`, so a missing helper cannot silently drop the Windows
  entry.

Refusals (each one instead of guessing): a removable disk, a missing or
sub-64-MiB ESP, two ESPs without `--esp-part`, unreadable NVRAM, a Windows
partition whose `\EFI\Microsoft\Boot\bootmgfw.efi` is absent from the ESP, an
existing `AetherOS` NVRAM entry without `--replace`, GPT without a `bios_grub`
partition, and legacy BIOS over a UEFI-installed Windows.

## Uninstall execution (P8-T06)

`uninstall-plan` prints the ordered steps; `uninstall --apply --yes` runs them.
Both need `--nvram FILE` (or a live `efibootmgr`) so the plan names the exact
AetherOS boot number instead of guessing.

Each step is **read → apply → read back**, through an injected `CommandRunner`
(so the whole sequence is unit-tested without touching disks):

1. `efibootmgr` read, `efibootmgr --bootnum NNNN --delete` for the AetherOS
   entry only, then an `efibootmgr` read that must no longer list it.
2. `parted unit s print`, `parted rm N` for each AetherOS partition in reverse
   number order, then a print that must no longer list it.
3. With `--grow-windows`: `parted resizepart W 100%` followed by
   `ntfsresize --force --expand` and an `ntfsresize --info` read-back.

`UninstallPlan::guard()` runs **before the first command** and refuses a plan
that would write `BootOrder`, delete a boot entry that is not in the planned
AetherOS list, delete a partition that is not a planned AetherOS partition, or
run a program outside `efibootmgr`/`parted`/`ntfsresize`. Execution refuses
without `--apply`+`--yes`, and refuses when the NVRAM was not inspected.

A `RollbackJournal` records each step (dry-run ok, applied, verified or failed at
a phase). `--journal FILE` writes it after every step, so a half-applied
uninstall survives a crash and can be reported or resumed from the first
step that is not verified. A legacy BIOS disk with Windows is refused: restoring
the Windows boot sector is not implemented yet, so the plan cannot promise that
Windows boots after uninstall.

## Rules

- Alongside install needs ≥ 32 GiB free (64 GiB recommended), an existing ESP,
  and a confirmed backup. Without free space the planner proposes an NTFS
  shrink (20% of the Windows partition) and warns that the NTFS check must run.
- Erase install requires the disk name to be passed to `--confirm`.
- BitLocker without a saved recovery key, Fast Startup on, an unclean NTFS
  volume, low battery on DC, or too little space block the plan.
- The boot menu adds AetherOS and keeps the Windows Boot Manager entry.

## Honest limits

- The live USB image build path is ready (`installer/LIVE-USB.md`,
  `os-build/scripts/make-live-usb.sh`); a real stick boot and disk writes still
  need hardware, so INS-AC-01/03/04/05/06/07/09 stay open.
- The bootloader commands are generated and tested but never executed here:
  `efibootmgr --create`, `grub-install` and the ESP writes run only from the
  live image on the target machine (INS-AC-04, INS-AC-09).
- Uninstall execution is proven against a simulated NVRAM/partition table only;
  the real `efibootmgr --delete`, `parted rm` and `ntfsresize` runs need the live
  image on a machine with Windows (INS-AC-04/09). The legacy BIOS boot-sector
  repair path is refused until it exists.
- BitLocker/Fast Startup markers are read from a mounted Windows volume; the
  full `chkdsk`/BitLocker probing on the live image is a follow-up.
- Secure Boot (P8-T05) is deferred to the public release.
