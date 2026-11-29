# D6 — P8-T06 uninstall execution (guarded, journaled, runner seam)

- **Task**: P8-T06 — "Uninstall and repair"
- **Feature**: F5 `INS-09` — "Removes AetherOS partitions and boot entry.
  Windows boot entry is restored." (`docs/2026/11/16/os-project/features/05-installer-dual-boot.md` §6)
- **Roadmap "Done when"**: Windows boots after uninstall.
- **Session**: senior-developer subagent (installer territory), 2026-11-29.
- **Scope of this change**: the **execution side** of the uninstall plan. Every
  change goes through an injected `CommandRunner`, so the full sequence is
  proven in tests without touching a disk, an NVRAM or a filesystem. Real
  firmware/disk validation stays hardware-gated (INS-AC-04/05/06/07/09).

## 1. Acceptance criteria and what this change covers

| ID | Criterion | State after this change |
| --- | --- | --- |
| INS-09 | Removes AetherOS partitions and boot entry; Windows boot entry restored | **Execution implemented and unit-tested**: ordered read → apply → read-back steps for the AetherOS NVRAM entry, the AetherOS partitions, and (optionally) growing Windows |
| INS-AC-05 | Uninstall restores Windows boot and removes AetherOS partitions | **Hardware-gated**: the simulated runner proves the sequence; a real machine must confirm the firmware state |
| INS-AC-06 | 10/10 install + uninstall cycles on 3 machines | **Hardware-gated** |
| INS-AC-07 | Windows data unchanged after install/uninstall | **Hardware-gated** (file hash check) |
| INS-AC-04 / INS-AC-09 | UEFI/legacy install beside Windows | Install side from P8-T04; still hardware-gated |

## 2. What existed before

`installer/src/uninstall.rs` could only *plan*: an ordered `operations` list of
`WipeDisk` / `InstallBootloader` / `ShrinkPartition` entries rendered as text.
There was no command list, no runner, no post-step verification, no guard on the
operations, and no journal. Nothing could execute, and nothing proved that a
future edit would not delete the Windows entry or rewrite `BootOrder`.

## 3. Design

### 3.1 The plan now carries executable steps

`UninstallPlan` gained (all `#[serde(default)]`, so older JSON stays readable):

- `steps: Vec<UninstallStep>` — each step is
  `{ detail, dry_run: CommandStep, action: CommandStep, verify: CommandStep, expect: Expect }`.
- `removed_nvram_numbers: Vec<String>` — the **only** boot numbers execution may
  delete.
- `nvram_inspected: bool` — false when `efibootmgr` was not read.
- `warnings: Vec<String>`.

`plan_with_nvram(disk, mode, Option<&Nvram>)` builds the steps; `plan()` keeps
the old signature and passes `None`. The CLI reads `--nvram FILE` or the live
`efibootmgr` and shows the steps in `uninstall-plan` / `uninstall` dry run.

Step order (safe order, boot entry first):

1. For each **AetherOS** NVRAM entry: read `efibootmgr`, `efibootmgr --bootnum
   NNNN --delete`, read `efibootmgr` and require `BootNNNN` to be gone.
2. For each AetherOS partition, reverse number order: `parted unit s print`,
   `parted rm N`, print again and require partition `N` to be gone.
3. With `--grow-windows`: `parted resizepart W 100%` + print (partition still
   present), then `ntfsresize --force --expand` + `ntfsresize --info`.
4. Keep-unallocated mode adds a warning; the Windows partition is not touched.

The boot entry is removed before the partitions because deleting a partition
while the firmware still points at it is exactly the dead-entry failure the
P8-T04 install plan refuses (`fff4abf`).

### 3.2 Runner seam

```rust
pub trait CommandRunner {
    fn run(&mut self, command: &CommandStep) -> Result<CommandOutput, String>;
}
```

`SystemRunner` shells out with `std::process::Command` and is only reachable
from `execute(...)`; the integration tests inject a fake that simulates the
partition table and the EFI NVRAM, so the read-back verification is exercised
for real (not mocked away).

### 3.3 Guard: before any command

`UninstallPlan::guard()` runs first in `execute`, before the runner sees a
single command. It refuses:

- a deleted-entry list naming Windows (`EntryKind::Windows` or a "windows"
  title),
- any command mentioning `--bootorder` / `-o` (BootOrder rewrites),
- an `efibootmgr --delete` whose boot number is not in
  `removed_nvram_numbers` (i.e. any non-AetherOS entry),
- a `parted rm N` where `N` is not one of the plan's AetherOS partitions
  (deleting the Windows partition is at least as bad as deleting its entry),
- a program outside `efibootmgr` / `parted` / `ntfsresize`.

### 3.4 Preconditions: never without `--apply --yes`

`execute` returns an error and issues **zero** commands unless all hold:

- `options.apply` (`--apply`),
- `options.yes` (`--yes`),
- the plan passes the guard,
- `nvram_inspected` is true (on a UEFI disk). Without a read NVRAM the boot
  number is unknown; guessing it is refused. A legacy BIOS disk with Windows is
  refused earlier, at plan time, because the Windows boot sector cannot be
  restored yet (`LegacyWindowsBootRepairUnsupported`).

### 3.5 Rollback journal

`RollbackJournal { disk, steps_total, entries, completed, failed_step, warnings }`
holds one `JournalEntry` per step with status `DryRunOk`, `Applied`, `Verified`
or `Failed { phase, message }`. `--journal FILE` writes the JSON after every
phase, so a power loss leaves an accurate record. `resume_from()` returns the
first step that did not reach `Verified`; the journal renders "Resume from step
N". The per-step read preflights make a resumed step safe to re-enter.

## 4. Tests (11 new; 84 total)

Unit (`installer/src/uninstall.rs`):

1. `planned_steps_delete_the_boot_entry_before_the_partitions`
2. `legacy_windows_repair_is_refused_instead_of_leaving_windows_unbootable`
3. `execution_guard_rejects_a_boot_order_write`
4. `execution_guard_rejects_a_windows_entry_delete`
5. `execution_guard_rejects_deleting_a_non_aetheros_partition`
6. (existing plan tests kept: `removes_only_aetheros_and_keeps_windows`,
   `missing_installation_is_reported`, `grow_without_windows_is_rejected`,
   `partitions_are_removed_in_reverse_order`)

Integration (`installer/tests/uninstall_apply.rs`, fake runner + fixtures
`lsblk-aetheros-installed.json`, `efibootmgr-with-aetheros.txt`):

7. `happy_path_issues_exactly_the_planned_commands_in_order` — the runner sees
   exactly the plan's 12 commands in order, every step verifies, the AetherOS
   entry is gone and the Windows entry survives.
8. `a_failure_at_step_n_stops_and_the_journal_says_so` — fails step 1's apply;
   no later command runs, `failed_step == Some(1)`, `resume_from == Some(1)`,
   the journal names the phase and message.
9. `a_missing_yes_refuses_before_any_command` — `--apply` without `--yes`,
   `--yes` without `--apply`, and neither all refuse with zero runner calls.
10. `a_boot_order_write_is_rejected_by_the_guard_before_any_command`
11. `a_windows_entry_delete_is_rejected_by_the_guard_before_any_command` —
   includes a plan whose deleted-entry list names Windows, both with zero calls.
12. `an_uninspected_nvram_refuses_execution`

Run:

```
cargo test -p aether-installer
# 57 lib + 13 bootloader + 3 fuzz + 5 luks + 6 uninstall = 84 passed
```

`cargo clippy -p aether-installer --lib --bins --test uninstall_apply` reports no
warning in `uninstall.rs` or the new test (only pre-existing warnings in
`tests/fuzz_inputs.rs`).

## 5. Dry-run transcript (fixtures, no disk touched)

```
$ aether-installer uninstall-plan --disk /dev/nvme0n1 \
    --lsblk-json installer/testdata/lsblk-aetheros-installed.json \
    --nvram installer/testdata/efibootmgr-with-aetheros.txt --grow-windows

Uninstall plan (dry run) — /dev/nvme0n1
Freed: 100.0 GB

  remove nvme0n1p4 (100.0 GB , ext4)
  Windows boot restored: true
  Grow Windows: true

Operations:
  InstallBootloader ESP — Remove the AetherOS boot entry; keep the Windows Boot Manager
  WipeDisk nvme0n1p4 — Delete the AetherOS partition
  ShrinkPartition windows — Grow the Windows partition by 100.0 GB

Steps (4):
  1. Remove the AetherOS boot entry Boot0002 from the EFI NVRAM
     preflight: efibootmgr
     apply:     efibootmgr --bootnum 0002 --delete
     verify:    efibootmgr
  2. Delete the AetherOS partition nvme0n1p4
     preflight: parted --script /dev/nvme0n1 unit s print
     apply:     parted --script /dev/nvme0n1 rm 4
     verify:    parted --script /dev/nvme0n1 unit s print
  3. Grow the Windows partition nvme0n1p3 into the freed space
     preflight: parted --script /dev/nvme0n1 unit s print
     apply:     parted --script /dev/nvme0n1 resizepart 3 '100%'
     verify:    parted --script /dev/nvme0n1 unit s print
  4. Grow the NTFS filesystem on nvme0n1p3 to fill the partition
     preflight: ntfsresize --info /dev/nvme0n1p3
     apply:     ntfsresize --force --expand /dev/nvme0n1p3
     verify:    ntfsresize --info /dev/nvme0n1p3
UNINSTALL_PLAN_OK dry_run=true steps=4 nvram_inspected=true
```

Execution refuses on the same CLI without the confirmation:

```
$ aether-installer uninstall --disk /dev/nvme0n1 \
    --lsblk-json installer/testdata/lsblk-aetheros-installed.json \
    --nvram installer/testdata/efibootmgr-with-aetheros.txt --apply
UNINSTALL_REFUSED: --apply also needs --yes; nothing was run
# exit 2
```

## 6. Execution transcript (fake runner; from the integration tests)

Happy path journal:

```
Uninstall journal — /dev/nvme0n1 — 4/4 — completed
  1. [verified] Remove the AetherOS boot entry Boot0002 from the EFI NVRAM
     efibootmgr --bootnum 0002 --delete
  2. [verified] Delete the AetherOS partition nvme0n1p4
     parted --script /dev/nvme0n1 rm 4
  3. [verified] Grow the Windows partition nvme0n1p3 into the freed space
     parted --script /dev/nvme0n1 resizepart 3 '100%'
  4. [verified] Grow the NTFS filesystem on nvme0n1p3 to fill the partition
     ntfsresize --force --expand /dev/nvme0n1p3
```

Failure at step 2 (index 1) apply; step 3 and 4 never ran:

```
Uninstall journal — /dev/nvme0n1 — 1/2 — incomplete
  1. [verified] Remove the AetherOS boot entry Boot0002 from the EFI NVRAM
     efibootmgr --bootnum 0002 --delete
  2. [FAILED at Apply: command exited with Some(1): injected failure] Delete the AetherOS partition nvme0n1p4
     parted --script /dev/nvme0n1 rm 4
Resume from step 2.
```

## 7. What still needs real firmware (INS-AC-04/05/06/07/09)

- **Real EFI NVRAM:** the fixture names `Boot0002 AetherOS`; live labels vary.
  The plan reads `efibootmgr` and only deletes the entries `is_aetheros()`
  recognises (AetherOS / Aether OS / Aether). A machine with a differently named
  entry must be checked and, if needed, the matcher extended.
- **Real partition table:** `parted --script DEV rm N` and `resizepart` are
  exercised only against the fake. Need one real uninstall on the reference Dell
  (Windows 11 + AetherOS), then Windows boot confirmation.
- **NTFS resize:** `ntfsresize --force --expand` must run on a clean, unmounted
  volume; a dirty/hibernated Windows volume must be refused by a pre-check in the
  live image (P8-T07 pre-checks) before execution is offered.
- **Windows integrity (INS-AC-07):** hash a known file set before and after to
  prove the Windows partition data is unchanged in keep-unallocated mode.
- **Power-loss resume:** the journal is written per phase; a real interruption
  test (kill between apply and verify) still needs hardware.
- **Legacy BIOS:** refused at plan time because restoring the Windows boot sector
  is not implemented. This is honest: the plan cannot yet promise "Windows boots
  after uninstall" on an MBR machine (INS-AC-09 stays open).
- **10 cycles (INS-AC-06)** on 3 Windows machines remain the exit gate; nothing
  in this change can substitute for those runs.

## 8. Files changed

- `installer/src/uninstall.rs` — executable steps, guard, runner seam, execution
  loop, verification, rollback journal, new unit tests.
- `installer/src/lib.rs` — re-exports.
- `installer/src/bin/aether-installer.rs` — `uninstall` command, `--apply`,
  `--yes`, `--journal`, `--nvram` for the plan.
- `installer/tests/uninstall_apply.rs` — new integration tests.
- `installer/testdata/lsblk-aetheros-installed.json`,
  `installer/testdata/efibootmgr-with-aetheros.txt` — reviewable fixtures.
- `installer/README.md` — CLI and execution contract.
