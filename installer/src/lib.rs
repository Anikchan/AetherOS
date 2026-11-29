//! AetherOS installer and dual-boot tooling (P8, design D4/F5).
//!
//! Detection, pre-checks, planning, boot menu and uninstall planning are pure
//! and tested. Writing to disks requires the live image and is guarded.

pub mod boot;
pub mod bootloader;
pub mod disk;
pub mod planner;
pub mod precheck;
pub mod uninstall;

pub use boot::{render_entries, render_loader_conf, render_menu, BootEntry, EntryKind};
pub use bootloader::{
    parse_efibootmgr, plan as plan_bootloader, render_grub_cfg, select_esp, BootError, BootOptions,
    BootPlan, BootTarget, CommandStep, EspTarget, Firmware, Manager, Nvram, NvramEntry,
    AETHER_UKI_PATH, GRUB_EFI_LOADER, GRUB_EFI_SOURCE, MIN_ESP_BYTES, ROOT_PARTUUID_TOKEN,
    SYSTEMD_BOOT_LOADER, WINDOWS_EFI_PATH,
};
pub use disk::{
    detect_system, find_esp_mounts, human_size, inspect_windows_mount, parse_lsblk_json, Disk,
    HardwareReport, OperatingSystem, Partition, PartitionTable, WindowsInfo,
};
pub use planner::{
    plan as plan_install, plan_with_options as plan_install_with_options, aetheros_roles,
    InstallPlan, LuksEncryption, Operation, OperationKind, PartitionAllocation, PlanError,
    PlanOptions, ESP_BYTES, GIB, LUKS2_HEADER_BYTES, LUKS_UUID_TOKEN, MIB,
};
pub use precheck::{
    blocking, can_proceed, run as run_prechecks, CheckStatus, InstallMode, PreCheck,
    PreCheckInput, MIN_FREE_BYTES, RECOMMENDED_FREE_BYTES,
};
pub use uninstall::{
    device_path, execute as execute_uninstall, plan as plan_uninstall,
    plan_with_nvram as plan_uninstall_with_nvram, CommandOutput, CommandRunner, ExecuteOptions,
    ExecutionOutcome, ExecutionReport, Expect, JournalEntry, RollbackJournal, StepPhase,
    StepStatus, SystemRunner, UninstallError, UninstallExecuteError, UninstallMode,
    UninstallOperation, UninstallPlan, UninstallStep,
};
