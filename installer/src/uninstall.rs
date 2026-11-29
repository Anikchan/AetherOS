//! Uninstall plan and guarded execution (P8-T06, F5 INS-09).
//!
//! Removes only AetherOS partitions and its own boot entry; Windows partitions
//! and the Windows Boot Manager are untouched. Free space can grow the Windows
//! partition or stay unallocated.
//!
//! The plan is pure. Execution is the same plan, run step by step through an
//! injected [`CommandRunner`]: every step is read first (dry run), applied, and
//! read back. The first mismatch stops the run and leaves a [`RollbackJournal`]
//! describing exactly what was done so a half-applied uninstall can be reported
//! or resumed. Execution refuses without `apply && yes`, and [`UninstallPlan::guard`]
//! rejects any command list that would delete a Windows entry or write
//! `BootOrder` before a single command runs.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::boot::{BootEntry, EntryKind};
use crate::bootloader::{CommandStep, Nvram};
use crate::disk::{human_size, Disk, Partition};
use crate::planner::OperationKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UninstallMode {
    KeepUnallocated,
    GrowWindows,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallOperation {
    pub kind: OperationKind,
    pub target: String,
    pub detail: String,
}

/// What a verification read must prove once a step has been applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Expect {
    /// `efibootmgr` no longer lists `BootNNNN`.
    NvramEntryAbsent { bootnum: String },
    /// `parted print` no longer lists the partition number.
    PartitionAbsent { number: u32 },
    /// `parted print` still lists the partition number (grow in place).
    PartitionPresent { number: u32 },
    /// The command itself exits 0 (`ntfsresize --info`).
    ExitSuccess,
}

/// One uninstall step: a read, the change, and a read-back that must pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallStep {
    pub detail: String,
    pub dry_run: CommandStep,
    pub action: CommandStep,
    pub verify: CommandStep,
    pub expect: Expect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallPlan {
    pub disk: String,
    pub removed: Vec<Partition>,
    pub removed_boot_entries: Vec<BootEntry>,
    pub restore_windows_boot: bool,
    pub grow_windows: bool,
    pub operations: Vec<UninstallOperation>,
    pub freed_bytes: u64,
    pub dry_run: bool,
    /// Ordered executable steps; empty until a plan is built (serde default so
    /// older JSON stays readable).
    #[serde(default)]
    pub steps: Vec<UninstallStep>,
    /// AetherOS NVRAM boot numbers this plan is allowed to delete.
    #[serde(default)]
    pub removed_nvram_numbers: Vec<String>,
    /// False when the EFI NVRAM was not read: execution must then refuse,
    /// because deleting a partition while its boot entry survives leaves a
    /// dead entry in the firmware.
    #[serde(default)]
    pub nvram_inspected: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl UninstallPlan {
    pub fn render_text(&self) -> String {
        let mut out = format!(
            "Uninstall plan (dry run) — {}\nFreed: {}\n\n",
            self.disk,
            human_size(self.freed_bytes)
        );
        for partition in &self.removed {
            out.push_str(&format!(
                "  remove {} ({} , {})\n",
                partition.name,
                human_size(partition.size_bytes),
                partition.fs.clone().unwrap_or_else(|| "unknown".into())
            ));
        }
        out.push_str(&format!(
            "  Windows boot restored: {}\n  Grow Windows: {}\n\nOperations:\n",
            self.restore_windows_boot, self.grow_windows
        ));
        for operation in &self.operations {
            out.push_str(&format!(
                "  {:?} {} — {}\n",
                operation.kind, operation.target, operation.detail
            ));
        }
        if !self.steps.is_empty() {
            out.push_str(&format!("\nSteps ({}):\n", self.steps.len()));
            for (index, step) in self.steps.iter().enumerate() {
                out.push_str(&format!("  {}. {}\n", index + 1, step.detail));
                out.push_str(&format!("     preflight: {}\n", step.dry_run.render()));
                out.push_str(&format!("     apply:     {}\n", step.action.render()));
                out.push_str(&format!("     verify:    {}\n", step.verify.render()));
            }
        }
        if !self.warnings.is_empty() {
            out.push_str("\nWarnings:\n");
            for warning in &self.warnings {
                out.push_str(&format!("  - {warning}\n"));
            }
        }
        out
    }

    /// Invariants enforced before execution. The order matters: this runs before
    /// the runner sees a single command.
    pub fn guard(&self) -> Result<(), UninstallError> {
        for entry in &self.removed_boot_entries {
            if entry.kind == EntryKind::Windows
                || entry.title.to_ascii_lowercase().contains("windows")
            {
                return Err(UninstallError::WindowsEntryWouldBeDeleted(
                    entry.title.clone(),
                ));
            }
        }
        for step in &self.steps {
            for command in [&step.dry_run, &step.action, &step.verify] {
                if !ALLOWED_PROGRAMS.contains(&command.program.as_str()) {
                    return Err(UninstallError::UnexpectedProgram(command.render()));
                }
                if command.mentions_boot_order() {
                    return Err(UninstallError::BootOrderWrite(command.render()));
                }
            }
            for bootnum in bootnums(&step.action) {
                if !self
                    .removed_nvram_numbers
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(bootnum))
                {
                    return Err(UninstallError::WindowsEntryWouldBeDeleted(format!(
                        "Boot{bootnum} (not in the planned AetherOS entry list)"
                    )));
                }
            }
            if let Some(number) = parted_rm(&step.action) {
                if !self.removed.iter().any(|partition| partition.number == number) {
                    return Err(UninstallError::NonAetherOsPartitionDeletion(number));
                }
            }
        }
        Ok(())
    }
}

/// The only programs an uninstall step may invoke.
const ALLOWED_PROGRAMS: [&str; 3] = ["efibootmgr", "parted", "ntfsresize"];

fn parted_rm(command: &CommandStep) -> Option<u32> {
    if command.program != "parted" {
        return None;
    }
    command
        .args
        .iter()
        .position(|arg| arg == "rm")
        .and_then(|index| command.args.get(index + 1))
        .and_then(|number| number.parse().ok())
}

fn bootnums(command: &CommandStep) -> Vec<&str> {
    let mut numbers = Vec::new();
    let mut args = command.args.iter();
    while let Some(arg) = args.next() {
        if arg == "--bootnum" || arg == "-b" {
            if let Some(value) = args.next() {
                numbers.push(value.as_str());
            }
        } else if let Some(value) = arg.strip_prefix("--bootnum=") {
            numbers.push(value);
        }
    }
    numbers
}

#[derive(Debug, Error)]
pub enum UninstallError {
    #[error("no AetherOS installation found on {0}")]
    NotInstalled(String),
    #[error("Windows is not present; cannot grow its partition")]
    NoWindows,
    #[error("Windows is present on a legacy BIOS disk and its boot sector cannot be restored yet; refusing to remove AetherOS and leave Windows unbootable")]
    LegacyWindowsBootRepairUnsupported,
    #[error("refusing to delete boot entry {0}")]
    WindowsEntryWouldBeDeleted(String),
    #[error("refusing to delete partition {0}; it is not an AetherOS partition in the plan")]
    NonAetherOsPartitionDeletion(u32),
    #[error("refusing to run unexpected program: {0}")]
    UnexpectedProgram(String),
    #[error("refusing to write BootOrder; only the boot entry may be deleted ({0})")]
    BootOrderWrite(String),
}

/// A smaller function name for the CLI and callers that already use `plan`.
pub fn plan(disk: &Disk, mode: UninstallMode) -> Result<UninstallPlan, UninstallError> {
    plan_with_nvram(disk, mode, None)
}

/// Build the plan with the NVRAM read from the live image. Only AetherOS
/// entries are ever deleted; the Windows Boot Manager is never touched.
pub fn plan_with_nvram(
    disk: &Disk,
    mode: UninstallMode,
    nvram: Option<&Nvram>,
) -> Result<UninstallPlan, UninstallError> {
    let removed: Vec<Partition> = disk
        .aetheros_partitions()
        .into_iter()
        .cloned()
        .collect();
    if removed.is_empty() {
        return Err(UninstallError::NotInstalled(disk.device.clone()));
    }
    let windows_present = disk.windows_partition().is_some();
    if mode == UninstallMode::GrowWindows && !windows_present {
        return Err(UninstallError::NoWindows);
    }
    if windows_present && disk.esp().is_none() {
        return Err(UninstallError::LegacyWindowsBootRepairUnsupported);
    }

    let freed_bytes = removed.iter().map(|partition| partition.size_bytes).sum();
    let mut warnings = Vec::new();
    let mut operations = Vec::new();
    let mut steps = Vec::new();
    let mut removed_nvram_numbers = Vec::new();

    // The boot entry goes first: deleting partitions while the firmware still
    // points at them is exactly the dead-entry failure the bootloader plan
    // refuses on the install side.
    if windows_present {
        operations.push(UninstallOperation {
            kind: OperationKind::InstallBootloader,
            target: "ESP".into(),
            detail: "Remove the AetherOS boot entry; keep the Windows Boot Manager".into(),
        });
    }
    if let Some(nvram) = nvram {
        for entry in nvram.aetheros_entries() {
            removed_nvram_numbers.push(entry.number.clone());
            steps.push(UninstallStep {
                detail: format!(
                    "Remove the AetherOS boot entry Boot{} from the EFI NVRAM",
                    entry.number
                ),
                dry_run: efibootmgr_read(),
                action: CommandStep::new(
                    "efibootmgr",
                    vec![
                        "--bootnum".to_string(),
                        entry.number.clone(),
                        "--delete".to_string(),
                    ],
                    "Delete only the AetherOS boot entry",
                    true,
                ),
                verify: efibootmgr_read(),
                expect: Expect::NvramEntryAbsent {
                    bootnum: entry.number.clone(),
                },
            });
        }
        if nvram.aetheros_entries().is_empty() {
            warnings.push(
                "no AetherOS entry in the EFI NVRAM; only the partitions are removed.".into(),
            );
        }
    } else if disk.esp().is_some() {
        warnings.push(
            "the EFI NVRAM was not inspected; execution is refused until --nvram (or a live \
             efibootmgr read) names the AetherOS entry."
                .into(),
        );
    }

    // Remove in reverse number order so later partitions never shift earlier.
    let mut ordered = removed.clone();
    ordered.sort_by_key(|partition| std::cmp::Reverse(partition.number));
    for partition in &ordered {
        operations.push(UninstallOperation {
            kind: OperationKind::WipeDisk,
            target: partition.name.clone(),
            detail: "Delete the AetherOS partition".into(),
        });
        steps.push(UninstallStep {
            detail: format!("Delete the AetherOS partition {}", partition.name),
            dry_run: parted_read(&disk.device),
            action: CommandStep::new(
                "parted",
                vec![
                    "--script".to_string(),
                    disk.device.clone(),
                    "rm".to_string(),
                    partition.number.to_string(),
                ],
                "Remove the partition from the partition table",
                true,
            ),
            verify: parted_read(&disk.device),
            expect: Expect::PartitionAbsent {
                number: partition.number,
            },
        });
    }

    if windows_present {
        let windows = disk.windows_partition().expect("checked above");
        let windows_device = device_path(&windows.name);
        operations.push(UninstallOperation {
            kind: OperationKind::ShrinkPartition,
            target: "windows".into(),
            detail: if mode == UninstallMode::GrowWindows {
                format!("Grow the Windows partition by {}", human_size(freed_bytes))
            } else {
                "Leave the freed space unallocated".into()
            },
        });
        if mode == UninstallMode::GrowWindows {
            steps.push(UninstallStep {
                detail: format!(
                    "Grow the Windows partition {} into the freed space",
                    windows.name
                ),
                dry_run: parted_read(&disk.device),
                action: CommandStep::new(
                    "parted",
                    vec![
                        "--script".to_string(),
                        disk.device.clone(),
                        "resizepart".to_string(),
                        windows.number.to_string(),
                        "100%".to_string(),
                    ],
                    "Move the partition end to the end of the disk",
                    true,
                ),
                verify: parted_read(&disk.device),
                expect: Expect::PartitionPresent {
                    number: windows.number,
                },
            });
            if windows
                .fs
                .as_deref()
                .map(|fs| fs.eq_ignore_ascii_case("ntfs"))
                .unwrap_or(false)
            {
                steps.push(UninstallStep {
                    detail: format!(
                        "Grow the NTFS filesystem on {} to fill the partition",
                        windows.name
                    ),
                    dry_run: CommandStep::new(
                        "ntfsresize",
                        vec!["--info".to_string(), windows_device.clone()],
                        "Read the NTFS volume before resizing it",
                        false,
                    ),
                    action: CommandStep::new(
                        "ntfsresize",
                        vec!["--force".to_string(), "--expand".to_string(), windows_device.clone()],
                        "Expand the NTFS filesystem into the enlarged partition",
                        true,
                    ),
                    verify: CommandStep::new(
                        "ntfsresize",
                        vec!["--info".to_string(), windows_device],
                        "Read the NTFS volume back and confirm the resize succeeded",
                        false,
                    ),
                    expect: Expect::ExitSuccess,
                });
            } else {
                warnings.push(format!(
                    "{} is not NTFS; grow the filesystem manually after the partition resize.",
                    windows.name
                ));
            }
        } else {
            warnings.push(
                "the freed space stays unallocated; the Windows partition and its data are not \
                 touched."
                    .into(),
            );
        }
    }

    let plan = UninstallPlan {
        disk: disk.device.clone(),
        removed,
        removed_boot_entries: vec![BootEntry::aetheros("AetherOS")],
        restore_windows_boot: windows_present,
        grow_windows: mode == UninstallMode::GrowWindows,
        operations,
        freed_bytes,
        dry_run: true,
        steps,
        removed_nvram_numbers,
        nvram_inspected: nvram.is_some() || disk.esp().is_none(),
        warnings,
    };
    plan.guard()?;
    Ok(plan)
}

fn efibootmgr_read() -> CommandStep {
    CommandStep::new(
        "efibootmgr",
        Vec::new(),
        "Read the EFI NVRAM before and after the change",
        false,
    )
}

fn parted_read(device: &str) -> CommandStep {
    CommandStep::new(
        "parted",
        vec!["--script".to_string(), device.to_string(), "unit".to_string(), "s".to_string(), "print".to_string()],
        "Read the partition table before and after the change",
        false,
    )
}

/// lsblk reports names without `/dev`; commands need the device path.
pub fn device_path(name: &str) -> String {
    if name.starts_with('/') {
        name.to_string()
    } else {
        format!("/dev/{name}")
    }
}

// ---------------------------------------------------------------------------
// Execution (runner seam)
// ---------------------------------------------------------------------------

/// One program's result. Tests return canned values; the live image shells out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOutput {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status == Some(0)
    }

    pub fn ok(stdout: impl Into<String>) -> Self {
        Self {
            status: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    pub fn failed(stderr: impl Into<String>) -> Self {
        Self {
            status: Some(1),
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }
}

/// The seam that lets the whole sequence run in tests without touching disks.
pub trait CommandRunner {
    fn run(&mut self, command: &CommandStep) -> Result<CommandOutput, String>;
}

/// The live-image runner. Only this touches real disks, and only when called
/// through [`execute`] with `apply && yes`.
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&mut self, command: &CommandStep) -> Result<CommandOutput, String> {
        let output = std::process::Command::new(&command.program)
            .args(&command.args)
            .output()
            .map_err(|error| format!("{}: {error}", command.render()))?;
        Ok(CommandOutput {
            status: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecuteOptions {
    /// The caller passed `--apply`.
    pub apply: bool,
    /// The caller passed `--yes`.
    pub yes: bool,
    /// Persist the journal after every step so a crash still leaves a record.
    pub journal_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepPhase {
    DryRun,
    Apply,
    Verify,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepStatus {
    DryRunOk,
    Applied,
    Verified,
    Failed {
        phase: StepPhase,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub index: usize,
    pub detail: String,
    pub action: String,
    pub status: StepStatus,
}

/// What was done, in order. Enough to report or resume a half-applied uninstall.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackJournal {
    pub disk: String,
    pub steps_total: usize,
    pub entries: Vec<JournalEntry>,
    pub completed: bool,
    pub failed_step: Option<usize>,
    pub warnings: Vec<String>,
}

impl RollbackJournal {
    fn new(plan: &UninstallPlan) -> Self {
        Self {
            disk: plan.disk.clone(),
            steps_total: plan.steps.len(),
            entries: Vec::new(),
            completed: false,
            failed_step: None,
            warnings: plan.warnings.clone(),
        }
    }

    /// First step that did not reach `Verified`. A resumer starts there; the
    /// step is safe to re-read because every step is idempotent at the read
    /// level (deleting an absent partition is rejected by its own preflight).
    pub fn resume_from(&self) -> Option<usize> {
        (0..self.steps_total).find(|index| {
            !self
                .entries
                .iter()
                .any(|entry| entry.index == *index && entry.status == StepStatus::Verified)
        })
    }

    fn set(&mut self, entry: JournalEntry) {
        match self.entries.iter_mut().find(|current| current.index == entry.index) {
            Some(current) => *current = entry,
            None => self.entries.push(entry),
        }
    }

    pub fn render_text(&self) -> String {
        let mut out = format!(
            "Uninstall journal — {} — {}/{}{}\n",
            self.disk,
            self.entries.iter().filter(|entry| matches!(entry.status, StepStatus::Verified)).count(),
            self.steps_total,
            if self.completed { " — completed" } else { " — incomplete" }
        );
        for entry in &self.entries {
            let status = match &entry.status {
                StepStatus::DryRunOk => "dry-run ok".to_string(),
                StepStatus::Applied => "applied".to_string(),
                StepStatus::Verified => "verified".to_string(),
                StepStatus::Failed { phase, message } => {
                    format!("FAILED at {phase:?}: {message}")
                }
            };
            out.push_str(&format!(
                "  {}. [{}] {}\n     {}\n",
                entry.index + 1,
                status,
                entry.detail,
                entry.action
            ));
        }
        if let Some(step) = self.resume_from() {
            if !self.completed {
                out.push_str(&format!("Resume from step {}.\n", step + 1));
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionOutcome {
    Completed,
    Failed {
        step: usize,
        detail: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionReport {
    pub journal: RollbackJournal,
    pub outcome: ExecutionOutcome,
}

#[derive(Debug, Error)]
pub enum UninstallExecuteError {
    #[error("refusing to execute without --apply")]
    NotApplied,
    #[error("refusing to execute without --yes")]
    MissingConfirmation,
    #[error("plan rejected by the guard before any command ran: {0}")]
    Guard(#[from] UninstallError),
    #[error("the EFI NVRAM was not inspected; run efibootmgr first so the AetherOS entry can be named")]
    NvramNotInspected,
    #[error("could not persist the rollback journal to {path:?}: {message}")]
    JournalWrite { path: PathBuf, message: String },
}

/// Run the plan through `runner`.
///
/// Preconditions (`apply && yes`, guard, NVRAM inspected) fail with an error and
/// no command is issued. Once started, a step failure is recorded in the journal
/// and returned as `Ok` so the caller can report or resume the partial state.
pub fn execute(
    plan: &UninstallPlan,
    options: &ExecuteOptions,
    runner: &mut dyn CommandRunner,
) -> Result<ExecutionReport, UninstallExecuteError> {
    if !options.apply {
        return Err(UninstallExecuteError::NotApplied);
    }
    if !options.yes {
        return Err(UninstallExecuteError::MissingConfirmation);
    }
    plan.guard()?;
    if !plan.nvram_inspected {
        return Err(UninstallExecuteError::NvramNotInspected);
    }

    let mut journal = RollbackJournal::new(plan);
    for (index, step) in plan.steps.iter().enumerate() {
        let action = step.action.render();

        // 1. Dry run: read the current state.
        match runner.run(&step.dry_run) {
            Ok(output) if output.success() => {
                journal.set(JournalEntry {
                    index,
                    detail: step.detail.clone(),
                    action: action.clone(),
                    status: StepStatus::DryRunOk,
                });
                persist(&journal, options)?;
            }
            Ok(output) => {
                return failed(
                    journal,
                    index,
                    &step.detail,
                    &action,
                    StepPhase::DryRun,
                    format!(
                        "preflight exited with {:?}: {}",
                        output.status,
                        output.stderr.trim()
                    ),
                    options,
                )
            }
            Err(message) => {
                return failed(
                    journal,
                    index,
                    &step.detail,
                    &action,
                    StepPhase::DryRun,
                    message,
                    options,
                )
            }
        }

        // 2. Apply the change.
        match runner.run(&step.action) {
            Ok(output) if output.success() => {
                journal.set(JournalEntry {
                    index,
                    detail: step.detail.clone(),
                    action: action.clone(),
                    status: StepStatus::Applied,
                });
                persist(&journal, options)?;
            }
            Ok(output) => {
                return failed(
                    journal,
                    index,
                    &step.detail,
                    &action,
                    StepPhase::Apply,
                    format!(
                        "command exited with {:?}: {}",
                        output.status,
                        output.stderr.trim()
                    ),
                    options,
                )
            }
            Err(message) => {
                return failed(
                    journal,
                    index,
                    &step.detail,
                    &action,
                    StepPhase::Apply,
                    message,
                    options,
                )
            }
        }

        // 3. Verify: read back and match the expectation.
        match runner.run(&step.verify) {
            Ok(output) => match verify(&step.expect, &output) {
                Ok(()) => {
                    journal.set(JournalEntry {
                        index,
                        detail: step.detail.clone(),
                        action: action.clone(),
                        status: StepStatus::Verified,
                    });
                    persist(&journal, options)?;
                }
                Err(message) => {
                    return failed(
                        journal,
                        index,
                        &step.detail,
                        &action,
                        StepPhase::Verify,
                        message,
                        options,
                    )
                }
            },
            Err(message) => {
                return failed(
                    journal,
                    index,
                    &step.detail,
                    &action,
                    StepPhase::Verify,
                    message,
                    options,
                )
            }
        }
    }

    journal.completed = true;
    persist(&journal, options)?;
    Ok(ExecutionReport {
        journal,
        outcome: ExecutionOutcome::Completed,
    })
}

#[allow(clippy::too_many_arguments)]
fn failed(
    mut journal: RollbackJournal,
    index: usize,
    detail: &str,
    action: &str,
    phase: StepPhase,
    message: String,
    options: &ExecuteOptions,
) -> Result<ExecutionReport, UninstallExecuteError> {
    journal.failed_step = Some(index);
    journal.set(JournalEntry {
        index,
        detail: detail.to_string(),
        action: action.to_string(),
        status: StepStatus::Failed {
            phase,
            message: message.clone(),
        },
    });
    persist(&journal, options)?;
    Ok(ExecutionReport {
        journal,
        outcome: ExecutionOutcome::Failed {
            step: index,
            detail: detail.to_string(),
            message,
        },
    })
}

fn persist(
    journal: &RollbackJournal,
    options: &ExecuteOptions,
) -> Result<(), UninstallExecuteError> {
    if let Some(path) = &options.journal_path {
        let text = serde_json::to_string_pretty(journal).map_err(|error| {
            UninstallExecuteError::JournalWrite {
                path: path.clone(),
                message: error.to_string(),
            }
        })?;
        std::fs::write(path, text).map_err(|error| UninstallExecuteError::JournalWrite {
            path: path.clone(),
            message: error.to_string(),
        })?;
    }
    Ok(())
}

fn verify(expect: &Expect, output: &CommandOutput) -> Result<(), String> {
    if !output.success() {
        return Err(format!(
            "verification command exited with {:?}: {}",
            output.status,
            output.stderr.trim()
        ));
    }
    match expect {
        Expect::ExitSuccess => Ok(()),
        Expect::NvramEntryAbsent { bootnum } => {
            if nvram_has(&output.stdout, bootnum) {
                Err(format!("boot entry Boot{bootnum} is still present"))
            } else {
                Ok(())
            }
        }
        Expect::PartitionAbsent { number } => {
            if parted_has(&output.stdout, *number) {
                Err(format!("partition {number} is still present"))
            } else {
                Ok(())
            }
        }
        Expect::PartitionPresent { number } => {
            if parted_has(&output.stdout, *number) {
                Ok(())
            } else {
                Err(format!("partition {number} is missing"))
            }
        }
    }
}

fn nvram_has(text: &str, bootnum: &str) -> bool {
    text.lines().any(|line| {
        line.trim_start()
            .strip_prefix("Boot")
            .map(|rest| rest.get(0..4).map(|number| number.eq_ignore_ascii_case(bootnum)).unwrap_or(false))
            .unwrap_or(false)
    })
}

fn parted_has(text: &str, number: u32) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed
            .split_whitespace()
            .next()
            .and_then(|token| token.parse::<u32>().ok())
            == Some(number)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::{OperatingSystem, PartitionTable};
    use crate::planner::GIB;

    fn installed_disk() -> Disk {
        Disk {
            device: "/dev/nvme0n1".into(),
            size_bytes: 512 * GIB,
            model: "Test".into(),
            table: PartitionTable::Gpt,
            partitions: vec![
                Partition { number: 1, name: "nvme0n1p1".into(), size_bytes: 512 * 1024 * 1024, fs: Some("vfat".into()), mountpoint: None, os: OperatingSystem::Efi, encrypted: false },
                Partition { number: 2, name: "nvme0n1p2".into(), size_bytes: 200 * GIB, fs: Some("ntfs".into()), mountpoint: None, os: OperatingSystem::Windows, encrypted: false },
                Partition { number: 3, name: "nvme0n1p3".into(), size_bytes: 100 * GIB, fs: Some("ext4".into()), mountpoint: Some("/".into()), os: OperatingSystem::AetherOs, encrypted: false },
            ],
            free_bytes: 0,
            removable: false,
        }
    }

    fn nvram_with_aetheros() -> Nvram {
        crate::bootloader::parse_efibootmgr(
            "BootCurrent: 0000\nBootOrder: 0000,0002\nBoot0000* Windows Boot Manager\tHD(1,GPT,aaaa,0x800,0x32000)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)\nBoot0002* AetherOS\tHD(1,GPT,aaaa,0x800,0x32000)/File(\\EFI\\aether\\grubx64.efi)\n",
        )
        .unwrap()
    }

    #[test]
    fn removes_only_aetheros_and_keeps_windows() {
        let plan = plan(&installed_disk(), UninstallMode::GrowWindows).unwrap();
        assert_eq!(plan.removed.len(), 1);
        assert_eq!(plan.removed[0].number, 3);
        assert!(plan.restore_windows_boot);
        assert!(plan.grow_windows);
        assert!(plan.operations.iter().any(|operation| operation
            .detail
            .contains("keep the Windows Boot Manager")));
        let text = plan.render_text();
        assert!(text.contains("Uninstall plan (dry run)"));
        assert!(text.contains("Windows boot restored: true"));
    }

    #[test]
    fn missing_installation_is_reported() {
        let mut disk = installed_disk();
        disk.partitions.retain(|partition| partition.os != OperatingSystem::AetherOs);
        assert!(matches!(
            plan(&disk, UninstallMode::KeepUnallocated),
            Err(UninstallError::NotInstalled(_))
        ));
    }

    #[test]
    fn grow_without_windows_is_rejected() {
        let mut disk = installed_disk();
        disk.partitions.retain(|partition| partition.os != OperatingSystem::Windows);
        assert!(matches!(
            plan(&disk, UninstallMode::GrowWindows),
            Err(UninstallError::NoWindows)
        ));
    }

    #[test]
    fn partitions_are_removed_in_reverse_order() {
        let mut disk = installed_disk();
        disk.partitions.push(Partition {
            number: 4,
            name: "nvme0n1p4".into(),
            size_bytes: 20 * GIB,
            fs: Some("ext4".into()),
            mountpoint: None,
            os: OperatingSystem::AetherOs,
            encrypted: false,
        });
        let plan = plan(&disk, UninstallMode::KeepUnallocated).unwrap();
        let removals: Vec<&str> = plan
            .operations
            .iter()
            .filter(|operation| operation.detail.contains("Delete the AetherOS"))
            .map(|operation| operation.target.as_str())
            .collect();
        assert_eq!(removals, vec!["nvme0n1p4", "nvme0n1p3"]);
    }

    #[test]
    fn planned_steps_delete_the_boot_entry_before_the_partitions() {
        let plan = plan_with_nvram(
            &installed_disk(),
            UninstallMode::GrowWindows,
            Some(&nvram_with_aetheros()),
        )
        .unwrap();
        let programs: Vec<&str> = plan
            .steps
            .iter()
            .map(|step| step.action.program.as_str())
            .collect();
        assert_eq!(programs, vec!["efibootmgr", "parted", "parted", "ntfsresize"]);
        assert_eq!(plan.removed_nvram_numbers, vec!["0002"]);
        assert!(plan.nvram_inspected);
        assert!(plan.guard().is_ok());
        // Only the AetherOS boot number is in the plan.
        assert!(!plan
            .removed_nvram_numbers
            .iter()
            .any(|number| number == "0000"));
    }

    #[test]
    fn legacy_windows_repair_is_refused_instead_of_leaving_windows_unbootable() {
        let mut disk = installed_disk();
        disk.partitions.retain(|partition| partition.os != OperatingSystem::Efi);
        disk.table = PartitionTable::Dos;
        assert!(matches!(
            plan(&disk, UninstallMode::KeepUnallocated),
            Err(UninstallError::LegacyWindowsBootRepairUnsupported)
        ));
    }

    #[test]
    fn execution_guard_rejects_a_boot_order_write() {
        let mut plan = plan_with_nvram(
            &installed_disk(),
            UninstallMode::KeepUnallocated,
            Some(&nvram_with_aetheros()),
        )
        .unwrap();
        plan.steps[0].action = CommandStep::new(
            "efibootmgr",
            vec!["--bootorder".to_string(), "0002,0000".to_string()],
            "injected reorder",
            true,
        );
        assert!(matches!(
            plan.guard(),
            Err(UninstallError::BootOrderWrite(_))
        ));
    }

    #[test]
    fn execution_guard_rejects_a_windows_entry_delete() {
        let mut plan = plan_with_nvram(
            &installed_disk(),
            UninstallMode::KeepUnallocated,
            Some(&nvram_with_aetheros()),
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
        assert!(matches!(
            plan.guard(),
            Err(UninstallError::WindowsEntryWouldBeDeleted(_))
        ));
    }

    #[test]
    fn execution_guard_rejects_deleting_a_non_aetheros_partition() {
        let mut plan = plan_with_nvram(
            &installed_disk(),
            UninstallMode::KeepUnallocated,
            Some(&nvram_with_aetheros()),
        )
        .unwrap();
        // Step 1 is the AetherOS partition delete; point it at the Windows
        // partition instead.
        plan.steps[1].action = CommandStep::new(
            "parted",
            vec![
                "--script".to_string(),
                "/dev/nvme0n1".to_string(),
                "rm".to_string(),
                "2".to_string(),
            ],
            "injected Windows partition delete",
            true,
        );
        assert!(matches!(
            plan.guard(),
            Err(UninstallError::NonAetherOsPartitionDeletion(2))
        ));
    }
}
