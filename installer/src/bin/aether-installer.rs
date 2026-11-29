//! `aether-installer` — detection, dry-run plan, uninstall plan (P8).
//!
//! Usage:
//!   aether-installer detect [--json]
//!   aether-installer hardware [--json]
//!   aether-installer plan --disk DEV [--mode alongside|erase] [--root-gib N]
//!                         [--confirm DEV] [--json] [--backup-confirmed]
//!                         [--fast-startup] [--bitlocker] [--recovery-key-saved]
//!                         [--on-battery PERCENT] [--ram-gib N] [--force]
//!                         [--encrypt] [--luks-mapper NAME]
//!   aether-installer uninstall-plan --disk DEV [--grow-windows] [--nvram FILE] [--json]
//!   aether-installer uninstall --disk DEV [--grow-windows] [--nvram FILE]
//!                         [--apply --yes] [--journal FILE] [--json]
//!   aether-installer boot-plan --disk DEV [--firmware uefi|bios] [--esp-part N]
//!                         [--esp-mount PATH] [--nvram FILE] [--esp-file PATH]...
//!                         [--no-windows] [--windows-bios] [--windows-boot-part N]
//!                         [--bios-grub] [--root-part N] [--replace] [--json]
//!                         [--boot-manager grub|systemd-boot] [--grub-efi PATH]
//!   aether-installer apply --plan FILE     (refused outside the live image)
//!
//! `--encrypt` plans a LUKS2 container around the root filesystem (P9-T03).
//! The passphrase is never taken from argv; the live image prompts for it.
//!
//! `boot-plan` prints the exact bootloader commands for UEFI (systemd-boot plus
//! one verified `efibootmgr --create`) or legacy BIOS (GRUB on i386-pc); it
//! never writes. `--lsblk-json`, `--nvram` and `--esp-file` accept fixtures so
//! the plan can be reviewed on any host.

use std::path::PathBuf;

use aether_installer::disk::parse_lsblk_json;
use aether_installer::precheck::{can_proceed, run as run_prechecks, CheckStatus, PreCheckInput};
use aether_installer::{
    detect_system, execute_uninstall, human_size, parse_efibootmgr, plan_bootloader,
    plan_install_with_options, plan_uninstall_with_nvram, select_esp, BootOptions, BootTarget,
    EspTarget, ExecuteOptions, ExecutionOutcome, Firmware, InstallMode, LuksEncryption, Manager,
    Nvram, PlanOptions, SystemRunner, UninstallMode,
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(|s| s.as_str()).unwrap_or("detect");
    let mut disk_device: Option<String> = None;
    let mut mode = "alongside".to_string();
    let mut root_gib = 64u64;
    let mut confirm: Option<String> = None;
    let mut json = false;
    let mut backup_confirmed = false;
    let mut fast_startup = false;
    let mut bitlocker = false;
    let mut recovery_key_saved = false;
    let mut on_battery: Option<u8> = None;
    let mut ram_gib = 8u32;
    let mut force = false;
    let mut grow_windows = false;
    let mut plan_file: Option<PathBuf> = None;
    let mut encrypt = false;
    let mut luks_mapper: Option<String> = None;
    let mut lsblk_json: Option<PathBuf> = None;
    let mut firmware_arg: Option<String> = None;
    let mut esp_part: Option<u32> = None;
    let mut esp_mount = "/mnt/aether-esp".to_string();
    let mut nvram_file: Option<PathBuf> = None;
    let mut esp_files: Vec<String> = Vec::new();
    let mut no_windows = false;
    let mut windows_bios = false;
    let mut windows_boot_part: Option<u32> = None;
    let mut bios_grub = false;
    let mut root_part: Option<u32> = None;
    let mut replace_existing = false;
    let mut timeout_secs = 5u32;
    let mut manager_arg: Option<String> = None;
    let mut grub_efi: Option<String> = None;
    let mut apply = false;
    let mut yes = false;
    let mut journal_path: Option<PathBuf> = None;

    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--disk" => {
                index += 1;
                disk_device = args.get(index).cloned();
            }
            "--mode" => {
                index += 1;
                mode = args.get(index).cloned().unwrap_or_else(|| "alongside".into());
            }
            "--root-gib" => {
                index += 1;
                root_gib = args.get(index).and_then(|v| v.parse().ok()).unwrap_or(64);
            }
            "--confirm" => {
                index += 1;
                confirm = args.get(index).cloned();
            }
            "--json" => json = true,
            "--backup-confirmed" => backup_confirmed = true,
            "--fast-startup" => fast_startup = true,
            "--bitlocker" => bitlocker = true,
            "--recovery-key-saved" => recovery_key_saved = true,
            "--on-battery" => {
                index += 1;
                on_battery = args.get(index).and_then(|v| v.parse().ok());
            }
            "--ram-gib" => {
                index += 1;
                ram_gib = args.get(index).and_then(|v| v.parse().ok()).unwrap_or(8);
            }
            "--force" => force = true,
            "--grow-windows" => grow_windows = true,
            "--encrypt" => encrypt = true,
            "--luks-mapper" => {
                index += 1;
                luks_mapper = args.get(index).cloned();
            }
            "--plan" => {
                index += 1;
                plan_file = args.get(index).map(PathBuf::from);
            }
            "--lsblk-json" => {
                index += 1;
                lsblk_json = args.get(index).map(PathBuf::from);
            }
            "--firmware" => {
                index += 1;
                firmware_arg = args.get(index).cloned();
            }
            "--esp-part" => {
                index += 1;
                esp_part = args.get(index).and_then(|v| v.parse().ok());
            }
            "--esp-mount" => {
                index += 1;
                esp_mount = args.get(index).cloned().unwrap_or(esp_mount);
            }
            "--nvram" => {
                index += 1;
                nvram_file = args.get(index).map(PathBuf::from);
            }
            "--esp-file" => {
                index += 1;
                if let Some(path) = args.get(index) {
                    esp_files.push(path.clone());
                }
            }
            "--no-windows" => no_windows = true,
            "--windows-bios" => windows_bios = true,
            "--windows-boot-part" => {
                index += 1;
                windows_boot_part = args.get(index).and_then(|v| v.parse().ok());
            }
            "--bios-grub" => bios_grub = true,
            "--root-part" => {
                index += 1;
                root_part = args.get(index).and_then(|v| v.parse().ok());
            }
            "--replace" => replace_existing = true,
            "--timeout" => {
                index += 1;
                timeout_secs = args.get(index).and_then(|v| v.parse().ok()).unwrap_or(5);
            }
            "--boot-manager" => {
                index += 1;
                manager_arg = args.get(index).cloned();
            }
            "--grub-efi" => {
                index += 1;
                grub_efi = args.get(index).cloned();
            }
            "--apply" => apply = true,
            "--yes" => yes = true,
            "--journal" => {
                index += 1;
                journal_path = args.get(index).map(PathBuf::from);
            }
            "-h" | "--help" => {
                println!(
                    "usage: aether-installer <detect|hardware|plan|uninstall-plan|uninstall|boot-plan|apply> [args]"
                );
                return;
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
        index += 1;
    }

    let mut report = detect_system();
    if let Some(path) = &lsblk_json {
        match std::fs::read_to_string(path)
            .map_err(|error| error.to_string())
            .and_then(|text| parse_lsblk_json(&text).map_err(|error| error.to_string()))
        {
            Ok(disks) => report.disks = disks,
            Err(error) => {
                eprintln!("--lsblk-json {path:?} could not be parsed: {error}");
                std::process::exit(2);
            }
        }
    }

    match command {
        "detect" | "hardware" => {
            if json {
                println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
            } else {
                println!("Firmware: {}", report.firmware);
                println!("CPU:      {}", report.cpu);
                println!("Memory:   {}", human_size(report.memory_bytes));
                println!(
                    "GPU:      {}",
                    if report.gpu.is_empty() {
                        "not reported".into()
                    } else {
                        report.gpu.join(", ")
                    }
                );
                println!("Wi-Fi:    {}", report.wifi.clone().unwrap_or_else(|| "not reported".into()));
                println!("Audio:    {}", report.audio.clone().unwrap_or_else(|| "not reported".into()));
                println!("Windows:  present={} version={:?} bitlocker={} fast_startup={}",
                    report.windows.present, report.windows.version, report.windows.bitlocker,
                    report.windows.fast_startup);
                println!("Disks:");
                for disk in &report.disks {
                    println!("  {} free={} removable={}", disk.label(), human_size(disk.free_bytes), disk.removable);
                    for partition in &disk.partitions {
                        println!(
                            "    p{:<2} {:<18} {:>10} {:<6} {:?}",
                            partition.number,
                            partition.name,
                            human_size(partition.size_bytes),
                            partition.fs.clone().unwrap_or_else(|| "-".into()),
                            partition.os
                        );
                    }
                }
                if report.disks.is_empty() {
                    println!("  (no disks reported; lsblk unavailable on this host)");
                }
            }
        }
        "plan" => {
            let Some(device) = &disk_device else {
                eprintln!("plan needs --disk DEV");
                std::process::exit(2);
            };
            let Some(disk) = report.disks.iter().find(|disk| &disk.device == device) else {
                eprintln!("disk {device} was not detected; run `aether-installer detect`");
                std::process::exit(1);
            };
            let mut windows = report.windows.clone();
            windows.fast_startup |= fast_startup;
            windows.bitlocker |= bitlocker;
            windows.recovery_key_saved |= recovery_key_saved;
            let mode = match mode.as_str() {
                "erase" => InstallMode::Erase,
                _ => InstallMode::Alongside,
            };
            let checks = run_prechecks(&PreCheckInput {
                windows: windows.clone(),
                mode,
                backup_confirmed,
                ac_power: on_battery.is_none(),
                battery_percent: on_battery,
                free_bytes: disk.free_bytes,
                ram_gib,
            });
            for check in &checks {
                println!(
                    "[{:?}] {} — {}",
                    check.status, check.title, check.detail
                );
            }
            if !can_proceed(&checks) && !force {
                eprintln!("PRECHECK_BLOCKED; resolve blocking checks or pass --force for the dry run only");
                std::process::exit(1);
            }
            let mut options = PlanOptions::new(root_gib, ram_gib);
            if encrypt {
                let mut encryption = LuksEncryption::default();
                if let Some(mapper) = &luks_mapper {
                    encryption.mapper_name = mapper.clone();
                }
                options.encryption = Some(encryption);
            } else if luks_mapper.is_some() {
                eprintln!("--luks-mapper only applies together with --encrypt");
                std::process::exit(2);
            }
            match plan_install_with_options(
                disk,
                &windows,
                mode,
                confirm.as_deref(),
                &options,
            ) {
                Ok(plan) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&plan).unwrap_or_default());
                    } else {
                        print!("{}", plan.render_text());
                    }
                    println!("PLAN_OK dry_run={} operations={} encrypted={}",
                        plan.dry_run,
                        plan.operations.len(),
                        plan.encryption.is_some());
                }
                Err(error) => {
                    eprintln!("PLAN_FAILED {error}");
                    std::process::exit(1);
                }
            }
        }
        "uninstall-plan" => {
            let Some(device) = &disk_device else {
                eprintln!("uninstall-plan needs --disk DEV");
                std::process::exit(2);
            };
            let Some(disk) = report.disks.iter().find(|disk| &disk.device == device) else {
                eprintln!("disk {device} was not detected");
                std::process::exit(1);
            };
            let mode = if grow_windows {
                UninstallMode::GrowWindows
            } else {
                UninstallMode::KeepUnallocated
            };
            let nvram = read_nvram(&nvram_file);
            match plan_uninstall_with_nvram(disk, mode, nvram.as_ref()) {
                Ok(plan) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&plan).unwrap_or_default());
                    } else {
                        print!("{}", plan.render_text());
                    }
                    println!(
                        "UNINSTALL_PLAN_OK dry_run={} steps={} nvram_inspected={}",
                        plan.dry_run,
                        plan.steps.len(),
                        plan.nvram_inspected
                    );
                }
                Err(error) => {
                    eprintln!("UNINSTALL_PLAN_FAILED {error}");
                    std::process::exit(1);
                }
            }
        }
        "uninstall" => {
            let Some(device) = &disk_device else {
                eprintln!("uninstall needs --disk DEV");
                std::process::exit(2);
            };
            let Some(disk) = report.disks.iter().find(|disk| &disk.device == device) else {
                eprintln!("disk {device} was not detected");
                std::process::exit(1);
            };
            let mode = if grow_windows {
                UninstallMode::GrowWindows
            } else {
                UninstallMode::KeepUnallocated
            };
            let nvram = read_nvram(&nvram_file);
            let plan = match plan_uninstall_with_nvram(disk, mode, nvram.as_ref()) {
                Ok(plan) => plan,
                Err(error) => {
                    eprintln!("UNINSTALL_REFUSED {error}");
                    std::process::exit(1);
                }
            };
            if !apply {
                // Plan-only mode: on request only. Execution requires both flags.
                if json {
                    println!("{}", serde_json::to_string_pretty(&plan).unwrap_or_default());
                } else {
                    print!("{}", plan.render_text());
                }
                println!(
                    "UNINSTALL_PLAN_OK dry_run={} steps={} apply_required=--apply --yes",
                    plan.dry_run,
                    plan.steps.len()
                );
                return;
            }
            if !yes {
                eprintln!(
                    "UNINSTALL_REFUSED: --apply also needs --yes; nothing was run"
                );
                std::process::exit(2);
            }
            let options = ExecuteOptions {
                apply,
                yes,
                journal_path,
            };
            let mut runner = SystemRunner;
            match execute_uninstall(&plan, &options, &mut runner) {
                Ok(report) => {
                    print!("{}", report.journal.render_text());
                    match report.outcome {
                        ExecutionOutcome::Completed => {
                            println!("UNINSTALL_OK steps={}", plan.steps.len());
                        }
                        ExecutionOutcome::Failed {
                            step,
                            detail,
                            message,
                        } => {
                            eprintln!(
                                "UNINSTALL_FAILED step={} {detail}: {message}",
                                step + 1
                            );
                            std::process::exit(1);
                        }
                    }
                }
                Err(error) => {
                    eprintln!("UNINSTALL_REFUSED {error}");
                    std::process::exit(1);
                }
            }
        }
        "boot-plan" => {
            let Some(device) = &disk_device else {
                eprintln!("boot-plan needs --disk DEV");
                std::process::exit(2);
            };
            let Some(disk) = report.disks.iter().find(|disk| &disk.device == device) else {
                eprintln!("disk {device} was not detected; pass --lsblk-json on a host without lsblk");
                std::process::exit(1);
            };
            let firmware = match &firmware_arg {
                Some(name) => match Firmware::parse(name) {
                    Ok(firmware) => firmware,
                    Err(error) => {
                        eprintln!("BOOT_PLAN_REFUSED {error}");
                        std::process::exit(2);
                    }
                },
                None => Firmware::parse(&report.firmware).unwrap_or(Firmware::Uefi),
            };
            let esp = match firmware {
                Firmware::Uefi => match select_esp(disk, esp_part) {
                    Ok(partition) => Some(EspTarget {
                        partition: partition.number,
                        device: format!("{}{}", disk.device, partition_suffix(&disk.device, partition.number)),
                        mount: esp_mount.clone(),
                        size_bytes: partition.size_bytes,
                    }),
                    Err(error) => {
                        eprintln!("BOOT_PLAN_REFUSED {error}");
                        std::process::exit(1);
                    }
                },
                Firmware::LegacyBios => None,
            };
            let detected_esp_files = if esp_files.is_empty() {
                list_esp_files(std::path::Path::new(&esp_mount))
            } else {
                Some(esp_files.clone())
            };
            let nvram = match &nvram_file {
                Some(path) => match std::fs::read_to_string(path) {
                    Ok(text) => parse_efibootmgr(&text).ok(),
                    Err(error) => {
                        eprintln!("--nvram {path:?} could not be read: {error}");
                        std::process::exit(2);
                    }
                },
                None if firmware == Firmware::Uefi => std::process::Command::new("efibootmgr")
                    .output()
                    .ok()
                    .filter(|output| output.status.success())
                    .and_then(|output| parse_efibootmgr(&String::from_utf8_lossy(&output.stdout)).ok()),
                None => None,
            };
            let next_partition = disk
                .partitions
                .iter()
                .map(|partition| partition.number)
                .max()
                .unwrap_or(0)
                + 1;
            let target = BootTarget {
                firmware,
                disk_device: disk.device.clone(),
                table: disk.table,
                removable: disk.removable,
                esp,
                windows_present: !no_windows && disk.windows_partition().is_some(),
                windows_bios_boot: windows_bios || firmware == Firmware::LegacyBios,
                windows_boot_partition: windows_boot_part,
                bios_boot_partition: bios_grub,
                root_partition: Some(root_part.unwrap_or(next_partition)),
                esp_files: detected_esp_files,
                nvram,
            };
            let manager = match &manager_arg {
                Some(name) => match Manager::parse(name) {
                    Ok(manager) => manager,
                    Err(error) => {
                        eprintln!("BOOT_PLAN_REFUSED {error}");
                        std::process::exit(2);
                    }
                },
                None => Manager::Grub,
            };
            let mut options = BootOptions {
                default_entry: "aetheros".into(),
                timeout_secs,
                replace_existing,
                manager,
                ..Default::default()
            };
            if let Some(path) = grub_efi {
                options.grub_efi_source = path;
            }
            match plan_bootloader(&target, &options) {
                Ok(plan) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&plan).unwrap_or_default());
                    } else {
                        print!("{}", plan.render_text());
                    }
                    println!(
                        "BOOT_PLAN_OK dry_run={} commands={} windows_kept={}",
                        plan.dry_run,
                        plan.commands.len(),
                        plan.keeps_windows_entry
                    );
                }
                Err(error) => {
                    eprintln!("BOOT_PLAN_REFUSED {error}");
                    std::process::exit(1);
                }
            }
        }
        "apply" => {
            let _ = plan_file;
            eprintln!(
                "APPLY_REFUSED: disk writes run only from the AetherOS live image. \
                 Boot the USB and review the dry run there (INS-12)."
            );
            std::process::exit(5);
        }
        other => {
            eprintln!("unknown command: {other}");
            std::process::exit(2);
        }
    }
    let _ = CheckStatus::Pass;
}

/// Read the EFI NVRAM from `--nvram FILE` or the live `efibootmgr`. `None`
/// means it could not be read, which makes execution refuse rather than guess.
fn read_nvram(file: &Option<PathBuf>) -> Option<Nvram> {
    match file {
        Some(path) => std::fs::read_to_string(path)
            .ok()
            .and_then(|text| parse_efibootmgr(&text).ok()),
        None => std::process::Command::new("efibootmgr")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| parse_efibootmgr(&String::from_utf8_lossy(&output.stdout)).ok()),
    }
}

/// `nvme0n1` -> `p`, `sda` -> "". Matches the partition naming lsblk reports.
fn partition_suffix(device: &str, number: u32) -> String {
    let needs_p = device
        .rsplit('/')
        .next()
        .map(|name| name.chars().any(|c| c.is_ascii_digit()))
        .unwrap_or(false);
    if needs_p {
        format!("p{number}")
    } else {
        number.to_string()
    }
}

/// List the files on a mounted ESP so the plan can prove the Windows loader is
/// there instead of assuming it.
fn list_esp_files(mount: &std::path::Path) -> Option<Vec<String>> {
    if !mount.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    fn walk(base: &std::path::Path, dir: &std::path::Path, depth: u8, out: &mut Vec<String>) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, depth + 1, out);
            } else if let Ok(relative) = path.strip_prefix(base) {
                let value = relative
                    .components()
                    .map(|component| component.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("\\");
                out.push(format!("\\{value}"));
            }
        }
    }
    walk(mount, mount, 0, &mut files);
    files.sort();
    Some(files)
}
