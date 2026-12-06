# Kuttu-OS — User Guide (draft, 2026-11-23)

This guide matches the code that exists today. Steps that need the Kuttu-OS
live image or hardware are marked **pending**.

## 1. What Kuttu-OS is

A light Linux desktop with an Kuttu-OS shell, a process manager that suspends
and hibernates inactive apps, battery-aware power management, and an app
platform with permissions and a sandbox.

## 2. Trying and installing

1. **Live USB** — **pending** (P8-T01). Until then the desktop can be built and
   run from source on Linux.
2. **Hardware report** — `kuttu-installer detect` lists CPU, memory, GPU,
   Wi-Fi, audio, firmware (UEFI/BIOS), disks, and Windows/BitLocker state.
3. **Pre-checks** — the installer blocks on: no backup, BitLocker without a
   saved recovery key, Windows Fast Startup on, an unclean NTFS volume, less
   than 32 GB free, or a low battery without AC.
4. **Choose a mode** — beside Windows or erase the disk. The dry-run plan shows
   every partition and operation before anything is written.
5. **Review and confirm** — disk writes run only from the live image
   (`kuttu-installer apply` refuses elsewhere).
6. **Uninstall** — `kuttu-installer uninstall-plan --disk ...` removes only
   Kuttu-OS partitions and its boot entry; the Windows Boot Manager stays.

## 3. Installing apps

```bash
# Inspect a bundle without changing anything
kuttu-pkg inspect ./MyApp

# Install (asks about permissions)
kuttu-pkg install ./MyApp

# List / remove
kuttu-pkg list
kuttu-pkg uninstall org.example.MyApp --yes
```

Every app gets its own data folder (`~/.local/share/kuttu/apps/<id>/data`)
and a `.desktop` entry. AppImages work directly; Windows installers need the
Windows engine pack.

### Permissions

Apps ask for network, files (only files you pick), camera, microphone,
location, notifications, or background running. A denied permission stays
denied. `kuttu-sandbox list APP-ID` shows grants; `kuttu-sandbox grant` and
`revoke` change them.

## 4. Activity Manager

The core is available as `kuttu-taskmanager`:

```bash
kuttu-taskmanager --once          # process + system snapshot
kuttu-taskmanager --tui           # live table (Ctrl+C to exit)
kuttu-taskmanager --end-task 1234 # dry run; --yes to act
kuttu-taskmanager --efficiency 1234 on --yes
kuttu-taskmanager --export report.csv --format csv
kuttu-taskmanager --spike-s7      # sensors/GPU availability
```

Columns: name, PID, state, CPU %, memory, disk, GPU (when reported), energy
impact, wakeups, threads, open files. Efficiency mode lowers the app's CPU
priority; End task refuses PID 1 and the manager itself.

## 5. Battery and power

```bash
kuttu-powerd --once          # one sample + status JSON
kuttu-power-report           # battery health, cycles, sessions, energy by app
powerd/bench/battery-sampler.sh W1   # 1-hour idle benchmark
```

Profiles switch to **Saver** on battery and **Balanced** on AC unless you chose
a profile for that power source. At 20% you get a warning; at 10% Saver is
forced; at 5% the configured action runs (suspend or hibernate); at 3% it
hibernates when a swap file exists, otherwise suspends. Lid close suspends when
not charging.

## 6. Settings and `kuttuctl`

Settings are files. Layering: `/usr/share/kuttu/defaults` → `/etc/kuttu` →
`~/.config/kuttu`.

```bash
kuttuctl config get dock.position
kuttuctl config set dock.position left
kuttuctl config reset dock.position
kuttuctl config reset --file shell/dock.toml
kuttuctl config check
kuttuctl reload
kuttuctl theme show
kuttuctl keybindings check
kuttuctl hooks list
kuttuctl features list
kuttuctl apps list
```

Invalid values are rejected; the last valid configuration stays active.

## 7. Optional packs

`kuttuctl features list` shows Android, Windows, AI, advanced monitoring,
Screen Time limits, battery reports, and the storage analyzer with disk and
idle cost. `kuttuctl features install D` refuses if the idle budget would be
exceeded.

## 8. Troubleshooting

| Symptom | Check |
|---|---|
| App will not launch | `kuttu-sandbox doctor` — sandbox enforcement is mandatory |
| "Estimating..." battery time | normal for the first 2 minutes after a power change |
| No temperature/GPU readings | `kuttu-taskmanager --spike-s7` shows what the hardware reports |
| Settings change ignored | `kuttuctl config check`; an invalid file is reported and skipped |
| Windows does not appear in the boot menu | reinstall the bootloader from the live image (repair pending) |

## 9. Status of this guide

- CLI behaviour is tested (`docs/2026/11/23/results/`).
- Live USB, disk writes, real battery gates, Secure Boot, and the 30-day
  daily-driver trial are still **pending** (P8/P9/P10).
