//! P8-T06 — execution tests for uninstall (F5 INS-09).
//!
//! The plan is run entirely through the injected [`CommandRunner`]; no disk or
//! NVRAM is touched. The fake runner simulates the partition table and the EFI
//! NVRAM so the read-back verification is exercised for real, and it can fail at
//! an exact call index to prove the run stops there.
//!
//! The four duties:
//!
//! 1. Happy path issues exactly the planned commands and verifies each step.
//! 2. A failure at step N stops and the journal names N and what was done.
//! 3. A missing `--yes` (or `--apply`) refuses before any command.
//! 4. A plan with a Windows-entry delete or a BootOrder write is rejected by the
//!    guard before any command.

use aether_installer::bootloader::{parse_efibootmgr, NvramEntry};
use aether_installer::disk::{parse_lsblk_json, Disk};
use aether_installer::{
    execute_uninstall, plan_uninstall_with_nvram, BootEntry, CommandOutput, CommandRunner,
    CommandStep, ExecuteOptions, ExecutionOutcome, StepStatus, UninstallError,
    UninstallExecuteError, UninstallMode,
};

const LSBLK_UEFI: &str = include_str!("../testdata/lsblk-win11-uefi.json");
const EFIBOOTMGR: &str = include_str!("../testdata/efibootmgr-with-aetheros.txt");

fn uefi_disk() -> Disk {
    // The fixture is a stock Windows disk; add the AetherOS root partition the
    // uninstall must remove.
    let mut disk = parse_lsblk_json(LSBLK_UEFI).unwrap().remove(0);
    let mut root = disk.partitions[2].clone();
    root.number = 4;
    root.name = "nvme0n1p4".into();
    root.os = aether_installer::OperatingSystem::AetherOs;
    root.fs = Some("ext4".into());
    root.mountpoint = Some("/".into());
    disk.partitions.push(root);
    disk
}

fn nvram_entries() -> Vec<NvramEntry> {
    parse_efibootmgr(EFIBOOTMGR).unwrap().entries
}

/// Simulates the two mutable things the plan reads back: the EFI NVRAM and the
/// partition table.
struct FakeRunner {
    calls: Vec<String>,
    nvram: Vec<NvramEntry>,
    partitions: Vec<u32>,
    fail_on_call: Option<usize>,
}

impl FakeRunner {
    fn new(disk: &Disk) -> Self {
        Self {
            calls: Vec::new(),
            nvram: nvram_entries(),
            partitions: disk.partitions.iter().map(|partition| partition.number).collect(),
            fail_on_call: None,
        }
    }

    fn failing_at(disk: &Disk, call: usize) -> Self {
        Self {
            fail_on_call: Some(call),
            ..Self::new(disk)
        }
    }

    fn arg_after<'a>(&self, command: &'a CommandStep, flag: &str) -> Option<&'a str> {
        command
            .args
            .iter()
            .position(|arg| arg == flag)
            .and_then(|index| command.args.get(index + 1))
            .map(String::as_str)
    }
}

impl CommandRunner for FakeRunner {
    fn run(&mut self, command: &CommandStep) -> Result<CommandOutput, String> {
        let call = self.calls.len();
        self.calls.push(command.render());
        if self.fail_on_call == Some(call) {
            return Ok(CommandOutput::failed("injected failure"));
        }

        match command.program.as_str() {
            "efibootmgr" => {
                if let Some(number) = self.arg_after(command, "--bootnum") {
                    self.nvram.retain(|entry| entry.number != number);
                    Ok(CommandOutput::ok(""))
                } else {
                    let mut out = format!("BootOrder: {}\n", self
                        .nvram
                        .iter()
                        .map(|entry| entry.number.clone())
                        .collect::<Vec<_>>()
                        .join(","));
                    for entry in &self.nvram {
                        out.push_str(&format!(
                            "Boot{}* {}\t{}\n",
                            entry.number, entry.label, entry.device_path
                        ));
                    }
                    Ok(CommandOutput::ok(out))
                }
            }
            "parted" => {
                if let Some(number) = self.arg_after(command, "rm") {
                    if let Ok(number) = number.parse::<u32>() {
                        self.partitions.retain(|present| *present != number);
                    }
                }
                let mut out = String::from(
                    "Number  Start   End     Size    Type     File system  Flags\n",
                );
                for number in &self.partitions {
                    out.push_str(&format!(
                        " {number}      0s      100s    100s    primary  ext4\n"
                    ));
                }
                Ok(CommandOutput::ok(out))
            }
            "ntfsresize" => Ok(CommandOutput::ok("ntfsresize 2022.10.3\n")),
            other => Err(format!("unexpected program {other}")),
        }
    }
}

fn options(apply: bool, yes: bool) -> ExecuteOptions {
    ExecuteOptions {
        apply,
        yes,
        journal_path: None,
    }
}

#[test]
fn happy_path_issues_exactly_the_planned_commands_in_order() {
    let disk = uefi_disk();
    let nvram = parse_efibootmgr(EFIBOOTMGR).unwrap();
    let plan = plan_uninstall_with_nvram(
        &disk,
        UninstallMode::GrowWindows,
        Some(&nvram),
    )
    .unwrap();
    assert!(plan.dry_run);

    let expected: Vec<String> = plan
        .steps
        .iter()
        .flat_map(|step| {
            [
                step.dry_run.render(),
                step.action.render(),
                step.verify.render(),
            ]
        })
        .collect();
    assert!(!expected.is_empty());

    let mut runner = FakeRunner::new(&disk);
    let report = execute_uninstall(&plan, &options(true, true), &mut runner).unwrap();

    assert_eq!(runner.calls, expected);
    assert_eq!(report.outcome, ExecutionOutcome::Completed);
    assert!(report.journal.completed);
    assert_eq!(report.journal.entries.len(), plan.steps.len());
    assert!(report
        .journal
        .entries
        .iter()
        .all(|entry| entry.status == StepStatus::Verified));
    assert!(report.journal.render_text().contains("completed"));
    // The AetherOS entry is gone and the Windows entry survived.
    assert!(!runner.nvram.iter().any(|entry| entry.label == "AetherOS"));
    assert!(runner
        .nvram
        .iter()
        .any(|entry| entry.label == "Windows Boot Manager"));
    // The partition list no longer holds the AetherOS root.
    assert!(!runner.partitions.contains(&4));
    assert!(runner.partitions.contains(&3));
}

#[test]
fn a_failure_at_step_n_stops_and_the_journal_says_so() {
    let disk = uefi_disk();
    let nvram = parse_efibootmgr(EFIBOOTMGR).unwrap();
    let plan = plan_uninstall_with_nvram(
        &disk,
        UninstallMode::KeepUnallocated,
        Some(&nvram),
    )
    .unwrap();
    assert!(plan.steps.len() >= 2);

    // Step 0 is the AetherOS NVRAM delete; step 1 is the partition delete.
    // Fail on step 1's apply command: calls 0,1,2 belong to step 0.
    let failing_step = 1;
    let fail_call = 3 * failing_step + 1;
    let mut runner = FakeRunner::failing_at(&disk, fail_call);
    let report = execute_uninstall(&plan, &options(true, true), &mut runner).unwrap();

    // Nothing after the failure was attempted.
    assert_eq!(runner.calls.len(), fail_call + 1);
    assert_eq!(
        report.outcome,
        ExecutionOutcome::Failed {
            step: failing_step,
            detail: plan.steps[failing_step].detail.clone(),
            message: "command exited with Some(1): injected failure".into(),
        }
    );
    assert_eq!(report.journal.failed_step, Some(failing_step));
    assert!(!report.journal.completed);
    assert_eq!(report.journal.resume_from(), Some(failing_step));
    assert_eq!(
        report
            .journal
            .entries
            .iter()
            .filter(|entry| entry.status == StepStatus::Verified)
            .count(),
        failing_step
    );
    let failed = report
        .journal
        .entries
        .iter()
        .find(|entry| entry.index == failing_step)
        .unwrap();
    assert!(matches!(
        failed.status,
        StepStatus::Failed {
            phase: aether_installer::StepPhase::Apply,
            ..
        }
    ));
    assert!(report.journal.render_text().contains("FAILED"));
    assert!(report.journal.render_text().contains("Resume from step 2"));
}

#[test]
fn a_missing_yes_refuses_before_any_command() {
    let disk = uefi_disk();
    let nvram = parse_efibootmgr(EFIBOOTMGR).unwrap();
    let plan = plan_uninstall_with_nvram(
        &disk,
        UninstallMode::KeepUnallocated,
        Some(&nvram),
    )
    .unwrap();

    let mut runner = FakeRunner::new(&disk);
    let error = execute_uninstall(&plan, &options(true, false), &mut runner).unwrap_err();
    assert!(matches!(error, UninstallExecuteError::MissingConfirmation));
    assert!(runner.calls.is_empty());

    let mut runner = FakeRunner::new(&disk);
    let error = execute_uninstall(&plan, &options(false, true), &mut runner).unwrap_err();
    assert!(matches!(error, UninstallExecuteError::NotApplied));
    assert!(runner.calls.is_empty());

    let mut runner = FakeRunner::new(&disk);
    let error = execute_uninstall(&plan, &options(false, false), &mut runner).unwrap_err();
    assert!(matches!(error, UninstallExecuteError::NotApplied));
    assert!(runner.calls.is_empty());
}

#[test]
fn a_boot_order_write_is_rejected_by_the_guard_before_any_command() {
    let disk = uefi_disk();
    let nvram = parse_efibootmgr(EFIBOOTMGR).unwrap();
    let mut plan = plan_uninstall_with_nvram(
        &disk,
        UninstallMode::KeepUnallocated,
        Some(&nvram),
    )
    .unwrap();
    plan.steps[0].action = CommandStep::new(
        "efibootmgr",
        vec!["--bootorder".to_string(), "0002,0000".to_string()],
        "injected reorder",
        true,
    );

    let mut runner = FakeRunner::new(&disk);
    let error = execute_uninstall(&plan, &options(true, true), &mut runner).unwrap_err();
    assert!(matches!(
        error,
        UninstallExecuteError::Guard(UninstallError::BootOrderWrite(_))
    ));
    assert!(runner.calls.is_empty());
}

#[test]
fn a_windows_entry_delete_is_rejected_by_the_guard_before_any_command() {
    let disk = uefi_disk();
    let nvram = parse_efibootmgr(EFIBOOTMGR).unwrap();
    let mut plan = plan_uninstall_with_nvram(
        &disk,
        UninstallMode::KeepUnallocated,
        Some(&nvram),
    )
    .unwrap();
    plan.steps[0].action = CommandStep::new(
        "efibootmgr",
        vec![
            "--bootnum".to_string(),
            "0000".to_string(),
            "--delete".to_string(),
        ],
        "injected Windows delete",
        true,
    );

    let mut runner = FakeRunner::new(&disk);
    let error = execute_uninstall(&plan, &options(true, true), &mut runner).unwrap_err();
    assert!(matches!(
        error,
        UninstallExecuteError::Guard(UninstallError::WindowsEntryWouldBeDeleted(_))
    ));
    assert!(runner.calls.is_empty());

    // The same guard covers a plan whose deleted-entry list names Windows.
    let mut plan = plan_uninstall_with_nvram(
        &disk,
        UninstallMode::KeepUnallocated,
        Some(&nvram),
    )
    .unwrap();
    plan.removed_boot_entries
        .push(BootEntry::windows("Windows Boot Manager"));
    let mut runner = FakeRunner::new(&disk);
    let error = execute_uninstall(&plan, &options(true, true), &mut runner).unwrap_err();
    assert!(matches!(
        error,
        UninstallExecuteError::Guard(UninstallError::WindowsEntryWouldBeDeleted(_))
    ));
    assert!(runner.calls.is_empty());
}

#[test]
fn an_uninspected_nvram_refuses_execution() {
    let disk = uefi_disk();
    let plan = aether_installer::plan_uninstall(&disk, UninstallMode::KeepUnallocated).unwrap();
    assert!(!plan.nvram_inspected);
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("EFI NVRAM was not inspected")));

    let mut runner = FakeRunner::new(&disk);
    let error = execute_uninstall(&plan, &options(true, true), &mut runner).unwrap_err();
    assert!(matches!(error, UninstallExecuteError::NvramNotInspected));
    assert!(runner.calls.is_empty());
}
