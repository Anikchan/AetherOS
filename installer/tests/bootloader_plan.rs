//! P8-T04 — integration tests for the bootloader install plan (F5 INS-06/INS-13).
//!
//! The tests drive the same path the live image uses: an `lsblk` report plus an
//! `efibootmgr` dump in, an ordered command list out. Nothing is written.
//!
//! Two duties are checked on purpose, because both already went wrong in this
//! project once:
//!
//! 1. **Refuse ambiguity.** A missing ESP, a small ESP, an unreadable NVRAM, two
//!    ESPs, a Windows install whose loader is absent, a stale AetherOS entry and
//!    a legacy install over UEFI Windows are all refusals with a message.
//! 2. **Never reorder the boot order and never delete the Windows entry.** The
//!    plan guard rejects such a command list even if a future edit adds one.

use aether_installer::disk::{parse_lsblk_json, Disk};
use aether_installer::{
    parse_efibootmgr, plan_bootloader, select_esp, BootError, BootOptions, BootTarget, CommandStep,
    EspTarget, Firmware, Manager, PartitionTable, AETHER_UKI_PATH, SYSTEMD_BOOT_LOADER,
    WINDOWS_EFI_PATH,
};

fn systemd_boot() -> BootOptions {
    BootOptions {
        manager: Manager::SystemdBoot,
        ..Default::default()
    }
}

const LSBLK_UEFI: &str = include_str!("../testdata/lsblk-win11-uefi.json");
const LSBLK_MBR: &str = include_str!("../testdata/lsblk-win10-mbr.json");
const EFIBOOTMGR: &str = include_str!("../testdata/efibootmgr-win11.txt");

fn uefi_disk() -> Disk {
    parse_lsblk_json(LSBLK_UEFI).unwrap().remove(0)
}

fn mbr_disk() -> Disk {
    parse_lsblk_json(LSBLK_MBR).unwrap().remove(0)
}

fn uefi_target() -> BootTarget {
    let disk = uefi_disk();
    let esp = select_esp(&disk, None).unwrap();
    BootTarget {
        firmware: Firmware::Uefi,
        disk_device: disk.device.clone(),
        table: disk.table,
        removable: disk.removable,
        esp: Some(EspTarget {
            partition: esp.number,
            device: disk.device.clone(),
            mount: "/mnt/aether-esp".into(),
            size_bytes: esp.size_bytes,
        }),
        windows_present: true,
        windows_bios_boot: false,
        windows_boot_partition: None,
        bios_boot_partition: false,
        root_partition: Some(4),
        esp_files: Some(vec![
            WINDOWS_EFI_PATH.into(),
            SYSTEMD_BOOT_LOADER.into(),
            AETHER_UKI_PATH.into(),
        ]),
        nvram: Some(parse_efibootmgr(EFIBOOTMGR).unwrap()),
    }
}

fn legacy_target() -> BootTarget {
    let disk = mbr_disk();
    BootTarget {
        firmware: Firmware::LegacyBios,
        disk_device: disk.device.clone(),
        table: disk.table,
        removable: disk.removable,
        esp: None,
        windows_present: true,
        windows_bios_boot: true,
        windows_boot_partition: Some(1),
        bios_boot_partition: false,
        root_partition: Some(3),
        esp_files: None,
        nvram: None,
    }
}

#[test]
fn uefi_plan_is_ordered_and_registers_a_verified_entry() {
    let plan = plan_bootloader(&uefi_target(), &systemd_boot()).unwrap();
    assert!(plan.dry_run);
    assert_eq!(plan.firmware, Firmware::Uefi);
    assert!(plan.keeps_windows_entry);
    assert_eq!(plan.windows_chainload.as_deref(), Some(WINDOWS_EFI_PATH));

    // The ESP is written before the NVRAM entry points at it, and the entry is
    // read back afterwards.
    let programs: Vec<&str> = plan
        .commands
        .iter()
        .map(|command| command.program.as_str())
        .collect();
    let first_efibootmgr = programs.iter().position(|p| *p == "efibootmgr").unwrap();
    let cp_index = programs.iter().position(|p| *p == "cp").unwrap();
    assert!(cp_index < first_efibootmgr);
    assert_eq!(programs.last(), Some(&"efibootmgr"));
    assert!(!plan.commands.last().unwrap().modifies_boot);

    let create = plan
        .commands
        .iter()
        .find(|command| command.args.iter().any(|arg| arg == "--create"))
        .unwrap();
    assert!(create.args.windows(2).any(|pair| pair == ["--part", "1"]));
    assert!(create.args.iter().any(|arg| arg == "/dev/nvme0n1"));

    // Both systems appear in the menu, and the Windows entry keeps its own path.
    let names: Vec<&str> = plan.files.iter().map(|(name, _)| name.as_str()).collect();
    assert!(names.contains(&"loader/loader.conf"));
    assert!(names.contains(&"loader/entries/aetheros.conf"));
    assert!(names.contains(&"loader/entries/windows.conf"));
    let windows = &plan
        .files
        .iter()
        .find(|(name, _)| name == "loader/entries/windows.conf")
        .unwrap()
        .1;
    assert!(windows.contains("\\EFI\\Microsoft\\Boot\\bootmgfw.efi"));
    assert!(windows.contains("Windows Boot Manager"));
}

#[test]
fn the_default_uefi_plan_installs_grub_because_that_is_what_the_image_boots() {
    let plan = plan_bootloader(&uefi_target(), &BootOptions::default()).unwrap();
    assert_eq!(plan.manager, Some(Manager::Grub));
    let cfg = &plan
        .files
        .iter()
        .find(|(name, _)| name == "boot/grub/grub.cfg")
        .expect("grub.cfg on the ESP")
        .1;
    assert!(cfg.contains("menuentry 'AetherOS'"));
    assert!(cfg.contains("chainloader \\EFI\\Microsoft\\Boot\\bootmgfw.efi"));
    assert!(plan
        .files
        .iter()
        .all(|(name, _)| !name.starts_with("loader/")));
    // The NVRAM entry points at the binary that was just copied.
    let create = plan
        .commands
        .iter()
        .find(|command| command.args.iter().any(|arg| arg == "--create"))
        .unwrap();
    assert!(create.args.contains(&"\\EFI\\aether\\grubx64.efi".to_string()));
    assert!(plan.guard().is_ok());
}

#[test]
fn uefi_plan_never_touches_the_boot_order_or_the_windows_entry() {
    let plan = plan_bootloader(&uefi_target(), &systemd_boot()).unwrap();
    for command in &plan.commands {
        assert!(!command.mentions_boot_order(), "{}", command.render());
        assert!(!command
            .args
            .iter()
            .any(|arg| arg.to_ascii_lowercase().contains("windows")));
    }
    assert!(plan.deleted_entries.is_empty());
    assert!(plan.guard().is_ok());
}

#[test]
fn two_esps_are_refused_until_one_is_named() {
    let mut disk = uefi_disk();
    let mut second = disk.partitions[0].clone();
    second.number = 4;
    second.name = "nvme0n1p4".into();
    disk.partitions.push(second);
    assert_eq!(select_esp(&disk, None).unwrap_err(), BootError::AmbiguousEsp(2));
    assert_eq!(select_esp(&disk, Some(1)).unwrap().number, 1);
}

#[test]
fn doors_that_would_make_a_dead_entry_are_closed() {
    // Missing ESP.
    let mut target = uefi_target();
    target.esp = None;
    assert_eq!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::NoEsp
    );

    // ESP too small for the boot manager and menu.
    let mut target = uefi_target();
    target.esp.as_mut().unwrap().size_bytes = 16 * 1024 * 1024;
    assert!(matches!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::EspTooSmall { .. }
    ));

    // NVRAM not readable: creating an entry blind could duplicate one.
    let mut target = uefi_target();
    target.nvram = None;
    assert_eq!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::NvramUnreadable
    );

    // Windows partition present but its loader gone: the menu entry would not boot.
    let mut target = uefi_target();
    target.esp_files = Some(vec![SYSTEMD_BOOT_LOADER.into()]);
    assert!(matches!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::WindowsEfiMissing { .. }
    ));
}

#[test]
fn an_uninspected_esp_is_a_warning_not_a_silent_assumption() {
    let mut target = uefi_target();
    target.esp_files = None;
    let plan = plan_bootloader(&target, &BootOptions::default()).unwrap();
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("was assumed present")));
}

#[test]
fn a_stale_aetheros_entry_must_be_replaced_explicitly() {
    let stale = format!(
        "{EFIBOOTMGR}Boot0002* AetherOS\tHD(1,GPT,8f1c0d61-1a4e-4a53-9f0c-2a7f2f5c9f01,0x800,0x80000)/File(\\EFI\\aether\\aetheros-linuxx64.efi)\n"
    );
    let mut target = uefi_target();
    target.nvram = Some(parse_efibootmgr(&stale).unwrap());
    assert_eq!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::AlreadyRegistered {
            number: "0002".into()
        }
    );

    let options = BootOptions {
        replace_existing: true,
        ..Default::default()
    };
    let plan = plan_bootloader(&target, &options).unwrap();
    assert_eq!(plan.deleted_entries, vec!["Boot0002 AetherOS"]);
    let deleted_bootnums: Vec<&str> = plan
        .commands
        .iter()
        .filter(|command| command.deletes_entry())
        .flat_map(|command| command.args.iter().map(String::as_str))
        .collect();
    assert!(deleted_bootnums.contains(&"0002"));
    assert!(!deleted_bootnums.contains(&"0000"));
    assert!(plan.guard().is_ok());
}

#[test]
fn legacy_plan_chainloads_windows_and_never_hides_it_behind_os_prober() {
    let plan = plan_bootloader(&legacy_target(), &BootOptions::default()).unwrap();
    assert_eq!(plan.firmware, Firmware::LegacyBios);
    assert_eq!(plan.windows_chainload.as_deref(), Some("(msdos1) chainloader +1"));

    let grub_install = plan
        .commands
        .iter()
        .find(|command| command.program == "grub-install")
        .unwrap();
    assert!(grub_install.args.contains(&"--target=i386-pc".into()));
    assert!(grub_install.args.contains(&"/dev/sda".into()));
    assert!(grub_install.render().contains("--boot-directory=/mnt/aether-root/boot"));

    let cfg = &plan
        .files
        .iter()
        .find(|(name, _)| name == "grub/grub.cfg")
        .unwrap()
        .1;
    assert!(cfg.contains("set default=0"));
    assert!(cfg.contains("chainloader +1"));
    assert!(cfg.contains("root=PARTUUID=<ROOT-PARTUUID>"));
}

#[test]
fn legacy_refuses_a_uefi_windows_and_gpt_without_bios_grub() {
    let mut target = legacy_target();
    target.table = PartitionTable::Gpt;
    assert_eq!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::LegacyOnGptWithoutBiosBoot
    );

    let mut target = legacy_target();
    target.windows_bios_boot = false;
    assert_eq!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::LegacyWithUefiWindows
    );

    let mut target = legacy_target();
    target.windows_boot_partition = None;
    assert_eq!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::WindowsBootPartitionUnknown
    );
}

#[test]
fn legacy_refuses_a_removable_disk() {
    let mut target = legacy_target();
    target.removable = true;
    assert!(matches!(
        plan_bootloader(&target, &BootOptions::default()).unwrap_err(),
        BootError::Removable(_)
    ));
}

#[test]
fn both_firmware_plans_are_dry_runs_and_serialize() {
    for target in [uefi_target(), legacy_target()] {
        let plan = plan_bootloader(&target, &BootOptions::default()).unwrap();
        assert!(plan.dry_run);
        let json = serde_json::to_string(&plan).unwrap();
        assert!(json.contains("\"dry_run\":true"));
        assert!(plan.render_text().contains("Bootloader plan (dry run)"));
    }
}

#[test]
fn the_guard_rejects_a_boot_order_write_added_later() {
    let mut plan = plan_bootloader(&uefi_target(), &systemd_boot()).unwrap();
    plan.commands.push(CommandStep::new(
        "efibootmgr",
        vec!["-o".to_string(), "0002,0000".to_string()],
        "injected reorder",
        true,
    ));
    assert!(matches!(plan.guard(), Err(BootError::BootOrderWrite(_))));
}

#[test]
fn the_guard_rejects_deleting_the_windows_entry() {
    let mut plan = plan_bootloader(&uefi_target(), &systemd_boot()).unwrap();
    plan.deleted_entries
        .push("Boot0000 Windows Boot Manager".into());
    assert!(matches!(
        plan.guard(),
        Err(BootError::WindowsEntryWouldBeDeleted(_))
    ));
}
