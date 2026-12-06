//! Bootloader install plan (P8-T04, F5 INS-06/INS-13, D4 section 5).
//!
//! Two firmware paths, both pure and both dry-run only:
//!
//! - **UEFI**: systemd-boot is copied to the ESP, the menu files come from
//!   [`crate::boot`], and the firmware is told about it with
//!   `efibootmgr --create`. `BootOrder` is never written and the Windows Boot
//!   Manager entry is never deleted.
//! - **Legacy BIOS (INS-13)**: `grub-install --target=i386-pc` writes the MBR
//!   boot code and a generated `grub.cfg` chainloads Windows from its own
//!   partition boot sector. The Windows files are not touched.
//!
//! Every refusal below exists because guessing would silently produce a boot
//! menu entry that cannot boot (a ghost entry) or a boot order change the user
//! did not ask for — both already happened once in this project.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::boot::{render_entries, render_loader_conf, BootEntry};
use crate::disk::{human_size, Disk, OperatingSystem, Partition, PartitionTable};

/// A smaller ESP cannot hold the boot manager, the menu and a unified kernel.
pub const MIN_ESP_BYTES: u64 = 64 * 1024 * 1024;
/// Where the live image keeps the x86_64 systemd-boot binary.
pub const SYSTEMD_BOOT_SOURCE: &str = "/usr/lib/systemd/boot/efi/systemd-bootx64.efi";
/// Where the live image keeps the standalone x86_64 GRUB EFI binary (this is
/// what `os-build/board/kuttuos/post-image.sh` puts on the shipped ESP).
pub const GRUB_EFI_SOURCE: &str = "/usr/lib/grub/x86_64-efi/grubx64.efi";
/// GRUB path inside the ESP for the installed system.
pub const GRUB_EFI_LOADER: &str = "\\EFI\\kuttu\\grubx64.efi";
/// Boot manager path inside the ESP (registered in NVRAM).
pub const SYSTEMD_BOOT_LOADER: &str = "\\EFI\\systemd\\systemd-bootx64.efi";
/// Unified kernel image the Kuttu-OS menu entry loads.
pub const KUTTU_UKI_PATH: &str = "\\EFI\\kuttu\\kuttuos-linuxx64.efi";
/// Windows Boot Manager path inside the ESP.
pub const WINDOWS_EFI_PATH: &str = "\\EFI\\Microsoft\\Boot\\bootmgfw.efi";
/// Filled in once the root filesystem exists (same pattern as the LUKS UUID).
pub const ROOT_PARTUUID_TOKEN: &str = "<ROOT-PARTUUID>";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Firmware {
    Uefi,
    LegacyBios,
}

impl Firmware {
    pub fn parse(text: &str) -> Result<Self, BootError> {
        match text.to_ascii_lowercase().as_str() {
            "uefi" | "efi" => Ok(Firmware::Uefi),
            "bios" | "legacy" | "legacy-bios" => Ok(Firmware::LegacyBios),
            other => Err(BootError::UnknownFirmware(other.to_string())),
        }
    }
}

/// One external program the live image must run, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandStep {
    pub program: String,
    pub args: Vec<String>,
    pub detail: String,
    /// True when the step changes the disk, the ESP or the NVRAM.
    pub modifies_boot: bool,
}

impl CommandStep {
    pub fn new(program: &str, args: Vec<String>, detail: &str, modifies_boot: bool) -> Self {
        Self {
            program: program.to_string(),
            args,
            detail: detail.to_string(),
            modifies_boot,
        }
    }

    /// Shell-quoted command line, safe to paste into a terminal.
    pub fn render(&self) -> String {
        let mut out = shell_quote(&self.program);
        for arg in &self.args {
            out.push(' ');
            out.push_str(&shell_quote(arg));
        }
        out
    }

    pub fn mentions_boot_order(&self) -> bool {
        self.args
            .iter()
            .any(|arg| arg == "--bootorder" || arg.starts_with("--bootorder=") || arg == "-o")
    }

    pub fn deletes_entry(&self) -> bool {
        self.program == "efibootmgr"
            && self.args.iter().any(|arg| arg == "-B" || arg == "--delete")
    }
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@,+".contains(c))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// One `efibootmgr` entry from the NVRAM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvramEntry {
    pub number: String,
    pub label: String,
    pub active: bool,
    pub device_path: String,
}

impl NvramEntry {
    pub fn is_windows(&self) -> bool {
        let label = self.label.to_ascii_lowercase();
        label.contains("windows")
    }

    pub fn is_kuttuos(&self) -> bool {
        // Accept the wordmark with or without its hyphen/space (`Kuttu-OS`,
        // `Kuttu OS`, `KuttuOS`, `Kuttu`): the NVRAM label may be any of them
        // depending on the installer version that wrote it.
        let label = self
            .label
            .to_ascii_lowercase()
            .replace([' ', '-', '_', '.'], "");
        label == "kuttuos" || label == "kuttu"
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nvram {
    pub current: Option<String>,
    pub order: Vec<String>,
    pub entries: Vec<NvramEntry>,
}

impl Nvram {
    pub fn kuttuos_entries(&self) -> Vec<&NvramEntry> {
        self.entries.iter().filter(|entry| entry.is_kuttuos()).collect()
    }

    pub fn windows_entry(&self) -> Option<&NvramEntry> {
        self.entries.iter().find(|entry| entry.is_windows())
    }

    pub fn entry(&self, number: &str) -> Option<&NvramEntry> {
        self.entries.iter().find(|entry| entry.number == number)
    }
}

/// Parse `efibootmgr` output (no `-v`).
pub fn parse_efibootmgr(text: &str) -> Result<Nvram, BootError> {
    let mut nvram = Nvram::default();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("BootCurrent:") {
            nvram.current = Some(rest.trim().to_string()).filter(|value| !value.is_empty());
            continue;
        }
        if let Some(rest) = line.strip_prefix("BootOrder:") {
            nvram.order = rest
                .trim()
                .split(',')
                .filter(|value| !value.is_empty())
                .map(|value| value.trim().to_string())
                .collect();
            continue;
        }
        let Some(rest) = line.strip_prefix("Boot") else {
            continue;
        };
        let mut chars = rest.chars();
        let number: String = chars.by_ref().take(4).collect();
        if number.len() != 4 || !number.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let rest = chars.as_str();
        let (active, rest) = match rest.strip_prefix('*') {
            Some(tail) => (true, tail),
            None => (false, rest),
        };
        let rest = rest.trim_start();
        let (label, device_path) = match rest.split_once('\t') {
            Some((label, path)) => (label.trim().to_string(), path.trim().to_string()),
            None => (rest.trim().to_string(), String::new()),
        };
        if label.is_empty() {
            return Err(BootError::NvramParse(format!(
                "entry Boot{number} has no label"
            )));
        }
        nvram.entries.push(NvramEntry {
            number,
            label,
            active,
            device_path,
        });
    }
    if nvram.entries.is_empty() {
        return Err(BootError::NvramParse(
            "no Boot#### entries found; efibootmgr output was empty or unreadable".into(),
        ));
    }
    Ok(nvram)
}

/// The ESP the plan writes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EspTarget {
    pub partition: u32,
    pub device: String,
    /// Where the live image mounted it (used in every generated command).
    pub mount: String,
    pub size_bytes: u64,
}

/// Which boot manager is installed on the ESP for a UEFI system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Manager {
    /// Standalone GRUB binary. This is what the shipped image boots
    /// (`post-image.sh` writes `\\EFI\\BOOT\\BOOTX64.EFI` plus `boot/grub/grub.cfg`).
    Grub,
    /// systemd-boot with one entry file per system (F5 section 5).
    SystemdBoot,
}

impl Manager {
    pub fn parse(text: &str) -> Result<Self, BootError> {
        match text.to_ascii_lowercase().as_str() {
            "grub" => Ok(Manager::Grub),
            "systemd-boot" | "systemd" | "sd-boot" => Ok(Manager::SystemdBoot),
            other => Err(BootError::UnknownManager(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootOptions {
    pub default_entry: String,
    pub timeout_secs: u32,
    /// Delete a stale `Kuttu-OS` NVRAM entry with the same name first.
    pub replace_existing: bool,
    pub systemd_boot_source: String,
    pub grub_efi_source: String,
    /// Boot manager to install for UEFI; ignored for legacy BIOS (always GRUB).
    pub manager: Manager,
}

impl Default for BootOptions {
    fn default() -> Self {
        Self {
            default_entry: "kuttuos".into(),
            timeout_secs: 5,
            replace_existing: false,
            systemd_boot_source: SYSTEMD_BOOT_SOURCE.into(),
            grub_efi_source: GRUB_EFI_SOURCE.into(),
            // The image we ship boots GRUB from the ESP, so a systemd-boot entry
            // would point at a binary that is not installed.
            manager: Manager::Grub,
        }
    }
}

/// Everything the plan needs that the disk report cannot supply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootTarget {
    pub firmware: Firmware,
    pub disk_device: String,
    pub table: PartitionTable,
    pub removable: bool,
    pub esp: Option<EspTarget>,
    pub windows_present: bool,
    /// Windows installed in BIOS mode (its boot sector lives on a partition).
    pub windows_bios_boot: bool,
    /// Partition holding the Windows boot sector, for the GRUB chainloader.
    pub windows_boot_partition: Option<u32>,
    /// A 1 MiB `bios_grub` partition exists (needed for GRUB on GPT).
    pub bios_boot_partition: bool,
    /// Partition Kuttu-OS is installed to (root).
    pub root_partition: Option<u32>,
    /// Files found on the mounted ESP (backslash paths). `None` means the ESP
    /// was not inspected, which is a warning, not a refusal.
    pub esp_files: Option<Vec<String>>,
    /// `efibootmgr` output already parsed. Required for a UEFI plan.
    pub nvram: Option<Nvram>,
}

impl BootTarget {
    pub fn esp_has(&self, wanted: &str) -> Option<bool> {
        let files = self.esp_files.as_ref()?;
        Some(files.iter().any(|file| normalize_path(file) == normalize_path(wanted)))
    }
}

fn normalize_path(path: &str) -> String {
    path.replace('/', "\\").to_ascii_lowercase()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootPlan {
    pub firmware: Firmware,
    /// Boot manager installed for UEFI; `None` for legacy BIOS (always GRUB).
    #[serde(default)]
    pub manager: Option<Manager>,
    pub disk: String,
    pub esp: Option<EspTarget>,
    /// Files to write, relative to the mount point given in `mount_root`.
    pub mount_root: String,
    pub files: Vec<(String, String)>,
    pub commands: Vec<CommandStep>,
    /// NVRAM entries the plan deletes; must never contain a Windows entry.
    pub deleted_entries: Vec<String>,
    pub keeps_windows_entry: bool,
    /// How Windows is reached from the Kuttu-OS menu.
    pub windows_chainload: Option<String>,
    pub warnings: Vec<String>,
    /// Always true: writes only happen from the live image.
    pub dry_run: bool,
}

impl BootPlan {
    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Bootloader plan (dry run) — {} — {:?}{}\n",
            self.disk,
            self.firmware,
            self.manager
                .map(|manager| format!(" — {manager:?}"))
                .unwrap_or_default()
        ));
        if let Some(esp) = &self.esp {
            out.push_str(&format!(
                "ESP: {}p{} ({}) mounted at {}\n",
                self.disk,
                esp.partition,
                human_size(esp.size_bytes),
                esp.mount
            ));
        }
        out.push_str(&format!(
            "Windows chainload: {}\n",
            self.windows_chainload.as_deref().unwrap_or("none")
        ));
        out.push_str(&format!(
            "Windows Boot Manager entry kept: {}\n\nFiles ({}):\n",
            self.keeps_windows_entry,
            self.files.len()
        ));
        for (path, content) in &self.files {
            out.push_str(&format!("  --- {}/{}\n", self.mount_root.trim_end_matches('/'), path));
            for line in content.lines() {
                out.push_str(&format!("      {line}\n"));
            }
        }
        out.push_str(&format!("\nCommands ({}):\n", self.commands.len()));
        for (index, command) in self.commands.iter().enumerate() {
            out.push_str(&format!("  {}. {}\n", index + 1, command.render()));
            out.push_str(&format!("     {}\n", command.detail));
        }
        if !self.deleted_entries.is_empty() {
            out.push_str("\nDeleted NVRAM entries:\n");
            for entry in &self.deleted_entries {
                out.push_str(&format!("  - {entry}\n"));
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

    /// Invariants that no caller may break, enforced on every plan.
    pub fn guard(&self) -> Result<(), BootError> {
        for command in &self.commands {
            if command.mentions_boot_order() {
                return Err(BootError::BootOrderWrite(command.render()));
            }
        }
        for deleted in &self.deleted_entries {
            if deleted.to_ascii_lowercase().contains("windows") {
                return Err(BootError::WindowsEntryWouldBeDeleted(deleted.clone()));
            }
        }
        if self.firmware == Firmware::Uefi {
            let writes = self
                .commands
                .iter()
                .any(|command| command.program == "efibootmgr" && command.modifies_boot);
            let read_back = self
                .commands
                .iter()
                .any(|command| command.program == "efibootmgr" && !command.modifies_boot);
            if writes && !read_back {
                // Every NVRAM write must be followed by a read-back: a write that
                // is not verified is how a ghost entry survives a re-flash.
                return Err(BootError::UnverifiedNvramWrite);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BootError {
    #[error("unknown firmware {0:?}; use uefi or bios")]
    UnknownFirmware(String),
    #[error("unknown boot manager {0:?}; use grub or systemd-boot")]
    UnknownManager(String),
    #[error("the disk is removable; refusing to install a bootloader on {0}")]
    Removable(String),
    #[error("no EFI System Partition on the disk; a UEFI install cannot create a boot entry")]
    NoEsp,
    #[error("the disk has {0} EFI System Partitions; pass --esp-part to choose one")]
    AmbiguousEsp(usize),
    #[error("the ESP is {found}; at least {required} is needed for the boot manager and menu")]
    EspTooSmall { found: String, required: String },
    #[error("cannot read the UEFI boot entries; refusing to create an entry blind (efibootmgr output missing)")]
    NvramUnreadable,
    #[error("cannot parse efibootmgr output: {0}")]
    NvramParse(String),
    #[error("Windows is installed but {path} is missing from the ESP; its menu entry would not boot")]
    WindowsEfiMissing { path: String },
    #[error("an Kuttu-OS boot entry already exists (Boot{number}); pass --replace to rewrite it")]
    AlreadyRegistered { number: String },
    #[error("refusing to delete boot entry {0}")]
    WindowsEntryWouldBeDeleted(String),
    #[error("refusing to write BootOrder; only the boot entry may be added ({0})")]
    BootOrderWrite(String),
    #[error("EFI NVRAM write is not verified by a read-back")]
    UnverifiedNvramWrite,
    #[error("GPT disk without a bios_grub partition; grub-install --target=i386-pc cannot store its core image")]
    LegacyOnGptWithoutBiosBoot,
    #[error("Windows on this disk boots through UEFI; a legacy BIOS install would leave a Windows entry that cannot boot")]
    LegacyWithUefiWindows,
    #[error("Windows is present but its boot partition is unknown; refusing to guess the chainloader target")]
    WindowsBootPartitionUnknown,
    #[error("root partition unknown; pass --root-part so the GRUB entry points at the right partition")]
    RootPartitionUnknown,
}

/// Pick the ESP, refusing ambiguity.
pub fn select_esp(disk: &Disk, requested: Option<u32>) -> Result<&Partition, BootError> {
    let candidates: Vec<&Partition> = disk
        .partitions
        .iter()
        .filter(|partition| partition.os == OperatingSystem::Efi)
        .collect();
    if let Some(number) = requested {
        return candidates
            .into_iter()
            .find(|partition| partition.number == number)
            .ok_or(BootError::NoEsp);
    }
    match candidates.len() {
        0 => Err(BootError::NoEsp),
        1 => Ok(candidates[0]),
        count => Err(BootError::AmbiguousEsp(count)),
    }
}

/// Build the plan for the firmware in `target`.
pub fn plan(target: &BootTarget, options: &BootOptions) -> Result<BootPlan, BootError> {
    match target.firmware {
        Firmware::Uefi => plan_uefi(target, options),
        Firmware::LegacyBios => plan_legacy(target, options),
    }
}

/// UEFI: systemd-boot on the ESP plus one verified `efibootmgr --create`.
pub fn plan_uefi(target: &BootTarget, options: &BootOptions) -> Result<BootPlan, BootError> {
    if target.removable {
        return Err(BootError::Removable(target.disk_device.clone()));
    }
    let esp = target.esp.clone().ok_or(BootError::NoEsp)?;
    if esp.size_bytes < MIN_ESP_BYTES {
        return Err(BootError::EspTooSmall {
            found: human_size(esp.size_bytes),
            required: human_size(MIN_ESP_BYTES),
        });
    }
    let nvram = target.nvram.clone().ok_or(BootError::NvramUnreadable)?;
    let mut warnings = Vec::new();

    // A Windows entry that points at a missing loader is a ghost entry.
    if target.windows_present {
        match target.esp_has(WINDOWS_EFI_PATH) {
            Some(false) => {
                return Err(BootError::WindowsEfiMissing {
                    path: WINDOWS_EFI_PATH.into(),
                })
            }
            Some(true) => {}
            None => warnings.push(format!(
                "the ESP contents were not inspected; {} was assumed present.",
                WINDOWS_EFI_PATH
            )),
        }
    }

    let mut deleted_entries = Vec::new();
    let existing = nvram.kuttuos_entries();
    if !existing.is_empty() && !options.replace_existing {
        return Err(BootError::AlreadyRegistered {
            number: existing[0].number.clone(),
        });
    }
    if existing.len() > 1 {
        warnings.push(format!(
            "{} stale Kuttu-OS entries in the NVRAM; --replace removes all of them.",
            existing.len()
        ));
    }

    let mut commands = Vec::new();
    let esp_dir = esp.mount.trim_end_matches('/').to_string();
    let (loader_path, manager_dirs, manager_copy) = match options.manager {
        Manager::SystemdBoot => (
            SYSTEMD_BOOT_LOADER,
            vec!["EFI/systemd", "EFI/kuttu", "loader/entries"],
            Some((
                options.systemd_boot_source.clone(),
                format!("{esp_dir}/EFI/systemd/systemd-bootx64.efi"),
                "Install the systemd-boot boot manager",
            )),
        ),
        Manager::Grub => (
            GRUB_EFI_LOADER,
            vec!["EFI/kuttu", "boot/grub"],
            Some((
                options.grub_efi_source.clone(),
                format!("{esp_dir}/EFI/kuttu/grubx64.efi"),
                "Install the standalone GRUB EFI binary on the ESP",
            )),
        ),
    };
    for directory in manager_dirs {
        commands.push(CommandStep::new(
            "mkdir",
            vec!["-p".to_string(), format!("{esp_dir}/{directory}")],
            "Create the boot manager and menu directories on the ESP",
            true,
        ));
    }
    if let Some((source, destination, detail)) = manager_copy {
        commands.push(CommandStep::new(
            "cp",
            vec![source, destination],
            detail,
            true,
        ));
    }
    if options.manager == Manager::Grub {
        commands.push(CommandStep::new(
            "grub-script-check",
            vec![format!("{esp_dir}/boot/grub/grub.cfg")],
            "Validate the generated grub.cfg before the firmware is pointed at it",
            false,
        ));
    }

    for entry in &existing {
        deleted_entries.push(format!("Boot{} {}", entry.number, entry.label));
        commands.push(CommandStep::new(
            "efibootmgr",
            vec![
                "--bootnum".to_string(),
                entry.number.clone(),
                "--delete".to_string(),
            ],
            "Remove the stale Kuttu-OS entry before recreating it",
            true,
        ));
    }
    commands.push(CommandStep::new(
        "efibootmgr",
        vec![
            "--create".to_string(),
            "--disk".to_string(),
            target.disk_device.clone(),
            "--part".to_string(),
            esp.partition.to_string(),
            "--label".to_string(),
            "Kuttu-OS".to_string(),
            "--loader".to_string(),
            loader_path.to_string(),
        ],
        "Register Kuttu-OS in the EFI NVRAM (appends to BootOrder, never rewrites it)",
        true,
    ));
    commands.push(CommandStep::new(
        "efibootmgr",
        Vec::new(),
        "Read the entries back and confirm the Kuttu-OS entry (Boot####) exists",
        false,
    ));

    let windows_chainload = if target.windows_present {
        Some(WINDOWS_EFI_PATH.to_string())
    } else {
        None
    };
    let files = match options.manager {
        Manager::SystemdBoot => {
            let mut entries = vec![BootEntry::kuttuos("Kuttu-OS")];
            if target.windows_present {
                entries.push(BootEntry::windows("Windows Boot Manager"));
            }
            let mut files = vec![(
                "loader/loader.conf".to_string(),
                render_loader_conf(&options.default_entry, options.timeout_secs),
            )];
            files.extend(
                render_entries(&entries)
                    .into_iter()
                    .map(|(name, content)| (format!("loader/entries/{name}"), content)),
            );
            files
        }
        Manager::Grub => vec![(
            "boot/grub/grub.cfg".to_string(),
            render_grub_efi_cfg(options.timeout_secs, windows_chainload.as_deref()),
        )],
    };

    if existing.iter().any(|entry| entry.device_path.is_empty()) {
        warnings.push(
            "a stale Kuttu-OS entry has no device path; it is removed before the new entry is created."
                .into(),
        );
    }
    if nvram.windows_entry().is_none() && target.windows_present {
        warnings.push(
            "no Windows Boot Manager entry in the NVRAM; Windows is only reachable from the Kuttu-OS menu."
                .into(),
        );
    }

    let plan = BootPlan {
        firmware: Firmware::Uefi,
        manager: Some(options.manager),
        disk: target.disk_device.clone(),
        esp: Some(esp),
        mount_root: esp_dir,
        files,
        commands,
        deleted_entries,
        keeps_windows_entry: nvram.windows_entry().is_some(),
        windows_chainload,
        warnings,
        dry_run: true,
    };
    plan.guard()?;
    Ok(plan)
}

/// Legacy BIOS (INS-13): GRUB on i386-pc plus a generated `grub.cfg`.
pub fn plan_legacy(target: &BootTarget, options: &BootOptions) -> Result<BootPlan, BootError> {
    if target.removable {
        return Err(BootError::Removable(target.disk_device.clone()));
    }
    if target.table == PartitionTable::Gpt && !target.bios_boot_partition {
        return Err(BootError::LegacyOnGptWithoutBiosBoot);
    }
    // A Windows installed through UEFI has no boot sector GRUB could chainload.
    if target.windows_present && !target.windows_bios_boot {
        return Err(BootError::LegacyWithUefiWindows);
    }
    let windows_boot_partition = if target.windows_present {
        Some(
            target
                .windows_boot_partition
                .ok_or(BootError::WindowsBootPartitionUnknown)?,
        )
    } else {
        None
    };
    let root_partition = target.root_partition.ok_or(BootError::RootPartitionUnknown)?;
    let root_mount = target.root_mount();
    let boot_directory = format!("{root_mount}/boot");
    let warnings = vec![
        "grub-install replaces the MBR boot code. The Windows boot sector in its partition is \
         not modified and is chainloaded by GRUB."
            .to_string(),
    ];

    let disk_naming = match target.table {
        PartitionTable::Gpt => "gpt",
        _ => "msdos",
    };
    let mut files = vec![(
        "grub/grub.cfg".to_string(),
        render_grub_cfg(
            options.timeout_secs,
            root_partition,
            windows_boot_partition,
            disk_naming,
        ),
    )];
    // A zero-byte marker so the live image can tell a generated menu from a
    // hand-edited one before grub-install runs again (INS-10 repair).
    files.push((
        "grub/kuttu-menu.stamp".to_string(),
        "generated by kuttu-installer (P8-T04)\n".to_string(),
    ));

    let commands = vec![
        CommandStep::new(
            "mkdir",
            vec!["-p".to_string(), format!("{boot_directory}/grub")],
            "Create the GRUB directory on the new root filesystem",
            true,
        ),
        CommandStep::new(
            "grub-install",
            vec![
                "--target=i386-pc".to_string(),
                format!("--boot-directory={boot_directory}"),
                "--recheck".to_string(),
                "--no-floppy".to_string(),
                target.disk_device.clone(),
            ],
            "Write GRUB stage 1 to the MBR and stage 1.5 to the bios_grub area",
            true,
        ),
        CommandStep::new(
            "grub-script-check",
            vec![format!("{boot_directory}/grub/grub.cfg")],
            "Validate the generated grub.cfg before it is used",
            false,
        ),
    ];

    let plan = BootPlan {
        firmware: Firmware::LegacyBios,
        manager: None,
        disk: target.disk_device.clone(),
        esp: target.esp.clone(),
        mount_root: root_mount,
        files,
        commands,
        deleted_entries: Vec::new(),
        keeps_windows_entry: target.windows_present,
        windows_chainload: windows_boot_partition
            .map(|number| format!("({disk_naming}{number}) chainloader +1")),
        warnings,
        dry_run: true,
    };
    plan.guard()?;
    Ok(plan)
}

impl BootTarget {
    /// Where the live image mounts the new root filesystem.
    pub fn root_mount(&self) -> String {
        "/mnt/kuttu-root".to_string()
    }
}

/// Deterministic GRUB menu for a UEFI system: Kuttu-OS boots the kernel from
/// the root filesystem, Windows is chainloaded by its ESP path (no `os-prober`).
///
/// The image ships `/boot/bzImage` plus a `PARTUUID` root (see
/// `os-build/board/kuttuos/post-image.sh`), so the same kernel path is used
/// here; the PARTUUID is filled in once the filesystem exists.
pub fn render_grub_efi_cfg(timeout_secs: u32, windows_chainload: Option<&str>) -> String {
    let mut out = format!(
        "set default=0\nset timeout={timeout_secs}\n\n\
         menuentry 'Kuttu-OS' {{\n  \
         linux /boot/bzImage root=PARTUUID={ROOT_PARTUUID_TOKEN} quiet loglevel=3\n}}\n"
    );
    if let Some(path) = windows_chainload {
        out.push_str(&format!(
            "\nmenuentry 'Windows Boot Manager' {{\n  insmod chain\n  \
             chainloader {path}\n}}\n"
        ));
    }
    out
}

/// Deterministic GRUB menu (no os-prober: a missing os-prober silently drops
/// the Windows entry, which is exactly the failure INS-AC-09 must not have).
pub fn render_grub_cfg(
    timeout_secs: u32,
    root_partition: u32,
    windows_partition: Option<u32>,
    naming: &str,
) -> String {
    let mut out = format!(
        "set default=0\nset timeout={timeout_secs}\n\ninsmod part_{naming}\ninsmod ext2\n\
         set root=({naming}{root_partition})\n\n\
         menuentry 'Kuttu-OS' {{\n  set root=({naming}{root_partition})\n  \
         linux /boot/vmlinuz-kuttuos root=PARTUUID={ROOT_PARTUUID_TOKEN} quiet loglevel=3\n  \
         initrd /boot/initramfs-kuttuos.img\n}}\n"
    );
    if let Some(number) = windows_partition {
        out.push_str(&format!(
            "\nmenuentry 'Windows Boot Manager' {{\n  insmod part_{naming}\n  \
             insmod chain\n  set root=({naming}{number})\n  chainloader +1\n}}\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const EFIBOOTMGR: &str = "BootCurrent: 0001
Timeout: 1 seconds
BootOrder: 0001,0000,2001
Boot0000* Windows Boot Manager\tHD(1,GPT,aaaa,0x800,0x32000)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)
Boot0001* ubuntu\tHD(1,GPT,aaaa,0x800,0x32000)/File(\\EFI\\ubuntu\\shimx64.efi)
Boot2001* EFI USB Device\tRC
";

    fn esp() -> EspTarget {
        EspTarget {
            partition: 1,
            device: "/dev/nvme0n1p1".into(),
            mount: "/mnt/kuttu-esp".into(),
            size_bytes: 512 * 1024 * 1024,
        }
    }

    fn target() -> BootTarget {
        BootTarget {
            firmware: Firmware::Uefi,
            disk_device: "/dev/nvme0n1".into(),
            table: PartitionTable::Gpt,
            removable: false,
            esp: Some(esp()),
            windows_present: true,
            windows_bios_boot: false,
            windows_boot_partition: None,
            bios_boot_partition: false,
            root_partition: Some(2),
            esp_files: Some(vec![WINDOWS_EFI_PATH.into(), SYSTEMD_BOOT_LOADER.into()]),
            nvram: Some(parse_efibootmgr(EFIBOOTMGR).unwrap()),
        }
    }

    #[test]
    fn nvram_is_parsed() {
        let nvram = parse_efibootmgr(EFIBOOTMGR).unwrap();
        assert_eq!(nvram.current.as_deref(), Some("0001"));
        assert_eq!(nvram.order, vec!["0001", "0000", "2001"]);
        assert_eq!(nvram.entries.len(), 3);
        assert_eq!(nvram.windows_entry().unwrap().number, "0000");
        assert!(nvram.kuttuos_entries().is_empty());
    }

    #[test]
    fn empty_or_garbage_nvram_is_an_error_not_a_panic() {
        assert!(matches!(
            parse_efibootmgr(""),
            Err(BootError::NvramParse(_))
        ));
        assert!(matches!(
            parse_efibootmgr("Timeout: 1 seconds\n"),
            Err(BootError::NvramParse(_))
        ));
    }

    fn systemd_boot_options() -> BootOptions {
        BootOptions {
            manager: Manager::SystemdBoot,
            ..Default::default()
        }
    }

    #[test]
    fn uefi_plan_registers_the_entry_and_keeps_windows() {
        let plan = plan(&target(), &systemd_boot_options()).unwrap();
        assert!(plan.keeps_windows_entry);
        assert_eq!(plan.windows_chainload.as_deref(), Some(WINDOWS_EFI_PATH));
        let create = plan
            .commands
            .iter()
            .find(|command| command.args.iter().any(|arg| arg == "--create"))
            .expect("efibootmgr --create");
        assert!(create.args.iter().any(|arg| arg == "/dev/nvme0n1"));
        assert!(create.args.iter().any(|arg| arg == "1"));
        assert!(plan.files.iter().any(|(name, _)| name == "loader/loader.conf"));
        assert!(plan.files.iter().any(|(name, content)| {
            name == "loader/entries/windows.conf" && content.contains("bootmgfw.efi")
        }));
        assert!(plan.commands.iter().all(|command| !command.mentions_boot_order()));
        assert!(plan.guard().is_ok());
    }

    #[test]
    fn the_default_uefi_manager_is_grub_because_that_is_what_the_image_boots() {
        let plan = plan(&target(), &BootOptions::default()).unwrap();
        let create = plan
            .commands
            .iter()
            .find(|command| command.args.iter().any(|arg| arg == "--create"))
            .expect("efibootmgr --create");
        assert!(create.args.contains(&GRUB_EFI_LOADER.to_string()));
        assert!(!create.args.contains(&SYSTEMD_BOOT_LOADER.to_string()));
        let (name, cfg) = plan
            .files
            .iter()
            .find(|(name, _)| name == "boot/grub/grub.cfg")
            .expect("grub.cfg on the ESP");
        assert_eq!(name, "boot/grub/grub.cfg");
        assert!(cfg.contains("menuentry 'Kuttu-OS'"));
        assert!(cfg.contains("menuentry 'Windows Boot Manager'"));
        // Windows is chainloaded by ESP path on UEFI, not by boot sector.
        assert!(cfg.contains("chainloader \\EFI\\Microsoft\\Boot\\bootmgfw.efi"));
        assert!(!cfg.contains("chainloader +1"));
    }

    #[test]
    fn managers_are_parsed_and_unknown_names_refused() {
        assert_eq!(Manager::parse("GRUB").unwrap(), Manager::Grub);
        assert_eq!(Manager::parse("systemd-boot").unwrap(), Manager::SystemdBoot);
        assert!(matches!(
            Manager::parse("lilo").unwrap_err(),
            BootError::UnknownManager(_)
        ));
    }

    #[test]
    fn removable_disk_is_refused() {
        let mut target = target();
        target.removable = true;
        assert_eq!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::Removable("/dev/nvme0n1".into())
        );
    }

    #[test]
    fn uefi_without_esp_is_refused() {
        let mut target = target();
        target.esp = None;
        assert_eq!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::NoEsp
        );
    }

    #[test]
    fn small_esp_is_refused() {
        let mut target = target();
        if let Some(esp) = target.esp.as_mut() {
            esp.size_bytes = 8 * 1024 * 1024;
        }
        assert!(matches!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::EspTooSmall { .. }
        ));
    }

    #[test]
    fn unreadable_nvram_is_refused() {
        let mut target = target();
        target.nvram = None;
        assert_eq!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::NvramUnreadable
        );
    }

    #[test]
    fn windows_without_boot_manager_file_is_refused() {
        let mut target = target();
        target.esp_files = Some(vec![SYSTEMD_BOOT_LOADER.into()]);
        assert!(matches!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::WindowsEfiMissing { .. }
        ));
    }

    #[test]
    fn stale_kuttuos_entry_needs_an_explicit_replace() {
        let stale = format!("{EFIBOOTMGR}Boot0002* Kuttu-OS\tHD(1,GPT,aaaa,0x800,0x32000)/File(\\EFI\\kuttu\\kuttuos-linuxx64.efi)\n");
        let mut target = target();
        target.nvram = Some(parse_efibootmgr(&stale).unwrap());
        assert_eq!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::AlreadyRegistered {
                number: "0002".into()
            }
        );
        let options = BootOptions {
            replace_existing: true,
            ..Default::default()
        };
        let plan = plan(&target, &options).unwrap();
        assert_eq!(plan.deleted_entries, vec!["Boot0002 Kuttu-OS"]);
        let deletes: Vec<&CommandStep> = plan
            .commands
            .iter()
            .filter(|command| command.deletes_entry())
            .collect();
        assert_eq!(deletes.len(), 1);
        assert!(deletes[0].args.iter().any(|arg| arg == "0002"));
        assert!(!plan
            .deleted_entries
            .iter()
            .any(|entry| entry.to_ascii_lowercase().contains("windows")));
    }

    #[test]
    fn boot_order_writes_are_refused_by_the_guard() {
        let mut plan = plan(&target(), &BootOptions::default()).unwrap();
        plan.commands.push(CommandStep::new(
            "efibootmgr",
            vec!["--bootorder".to_string(), "0002,0000".to_string()],
            "would reorder the boot order",
            true,
        ));
        assert!(matches!(
            plan.guard().unwrap_err(),
            BootError::BootOrderWrite(_)
        ));
    }

    #[test]
    fn deleting_a_windows_entry_is_refused_by_the_guard() {
        let mut plan = plan(&target(), &BootOptions::default()).unwrap();
        plan.deleted_entries.push("Boot0000 Windows Boot Manager".into());
        assert!(matches!(
            plan.guard().unwrap_err(),
            BootError::WindowsEntryWouldBeDeleted(_)
        ));
    }

    #[test]
    fn unverified_nvram_write_is_refused_by_the_guard() {
        let mut plan = plan(&target(), &BootOptions::default()).unwrap();
        plan.commands.retain(|command| command.modifies_boot);
        assert_eq!(
            plan.guard().unwrap_err(),
            BootError::UnverifiedNvramWrite
        );
    }

    #[test]
    fn legacy_on_gpt_without_bios_grub_is_refused() {
        let mut target = target();
        target.firmware = Firmware::LegacyBios;
        target.windows_bios_boot = true;
        target.windows_boot_partition = Some(3);
        assert_eq!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::LegacyOnGptWithoutBiosBoot
        );
    }

    #[test]
    fn legacy_with_uefi_windows_is_refused() {
        let mut target = target();
        target.firmware = Firmware::LegacyBios;
        target.windows_bios_boot = false;
        target.bios_boot_partition = true;
        target.windows_boot_partition = Some(3);
        assert_eq!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::LegacyWithUefiWindows
        );
    }

    #[test]
    fn legacy_without_a_windows_boot_partition_is_refused() {
        let mut target = target();
        target.firmware = Firmware::LegacyBios;
        target.windows_bios_boot = true;
        target.bios_boot_partition = true;
        target.windows_boot_partition = None;
        assert_eq!(
            plan(&target, &BootOptions::default()).unwrap_err(),
            BootError::WindowsBootPartitionUnknown
        );
    }

    #[test]
    fn legacy_plan_chainloads_windows_and_writes_the_mbr() {
        let mut target = target();
        target.firmware = Firmware::LegacyBios;
        target.table = PartitionTable::Dos;
        target.windows_bios_boot = true;
        target.windows_boot_partition = Some(1);
        target.root_partition = Some(2);
        target.esp_files = None;
        let plan = plan(&target, &BootOptions::default()).unwrap();
        let grub_install = plan
            .commands
            .iter()
            .find(|command| command.program == "grub-install")
            .expect("grub-install");
        assert!(grub_install.args.contains(&"--target=i386-pc".to_string()));
        assert!(grub_install.args.iter().any(|arg| arg == "/dev/nvme0n1"));
        assert!(grub_install.modifies_boot);
        let (_, cfg) = plan
            .files
            .iter()
            .find(|(name, _)| name.ends_with("grub.cfg"))
            .expect("grub.cfg");
        assert!(cfg.contains("menuentry 'Kuttu-OS'"));
        assert!(cfg.contains("menuentry 'Windows Boot Manager'"));
        assert!(cfg.contains("chainloader +1"));
        assert!(cfg.contains("set root=(msdos1)"));
        assert_eq!(
            plan.windows_chainload.as_deref(),
            Some("(msdos1) chainloader +1")
        );
        assert!(plan.commands.iter().all(|command| !command.mentions_boot_order()));
    }

    #[test]
    fn legacy_plan_without_windows_has_no_windows_menu_entry() {
        let mut target = target();
        target.firmware = Firmware::LegacyBios;
        target.table = PartitionTable::Dos;
        target.windows_present = false;
        target.windows_boot_partition = None;
        target.root_partition = Some(1);
        target.esp_files = None;
        let plan = plan(&target, &BootOptions::default()).unwrap();
        let (_, cfg) = plan
            .files
            .iter()
            .find(|(name, _)| name.ends_with("grub.cfg"))
            .unwrap();
        assert!(!cfg.contains("Windows"));
        assert!(plan.windows_chainload.is_none());
    }

    #[test]
    fn rendered_commands_are_shell_quoted() {
        let step = CommandStep::new(
            "efibootmgr",
            vec!["--loader".to_string(), SYSTEMD_BOOT_LOADER.to_string()],
            "quote check",
            true,
        );
        assert_eq!(
            step.render(),
            "efibootmgr --loader '\\EFI\\systemd\\systemd-bootx64.efi'"
        );
    }

    #[test]
    fn esp_selection_refuses_ambiguity() {
        let partition = |number: u32, os: OperatingSystem| Partition {
            number,
            name: format!("nvme0n1p{number}"),
            size_bytes: 512 * 1024 * 1024,
            fs: Some("vfat".into()),
            mountpoint: None,
            os,
            encrypted: false,
        };
        let disk = Disk {
            device: "/dev/nvme0n1".into(),
            size_bytes: 512 * 1024 * 1024 * 1024,
            model: "Test".into(),
            table: PartitionTable::Gpt,
            partitions: vec![
                partition(1, OperatingSystem::Efi),
                partition(2, OperatingSystem::Windows),
                partition(3, OperatingSystem::Efi),
            ],
            free_bytes: 0,
            removable: false,
        };
        assert_eq!(select_esp(&disk, None).unwrap_err(), BootError::AmbiguousEsp(2));
        assert_eq!(select_esp(&disk, Some(3)).unwrap().number, 3);
        assert_eq!(select_esp(&disk, Some(9)).unwrap_err(), BootError::NoEsp);
    }

    #[test]
    fn firmware_names_are_parsed_and_unknown_names_refused() {
        assert_eq!(Firmware::parse("UEFI").unwrap(), Firmware::Uefi);
        assert_eq!(Firmware::parse("bios").unwrap(), Firmware::LegacyBios);
        assert!(matches!(
            Firmware::parse("coreboot").unwrap_err(),
            BootError::UnknownFirmware(_)
        ));
    }
}
