# Morning runbook — flash, first graphical boot, and the two-OS loop

- Date: 2026-11-28 (written ~01:10 IST, during the overnight run)
- Image: the newest green `buildroot-build` run (check the run list; the
  candidate is the one containing `1dc8598` + `d60bd7d`)
- Device: Dell Inspiron 5402, USB `SanDisk Cruzer Blade` = `/dev/sda`

## 1. Flash from Ubuntu

```sh
# on Ubuntu (the Dell booted to the internal disk)
cd ~/Downloads                     # wherever the artifact zip was unpacked
sudo os-build/scripts/flash-usb.sh kuttuos-efi.img --dry-run   # check the plan
sudo os-build/scripts/flash-usb.sh kuttuos-efi.img --switch    # write + verify + BootNext
```

`flash-usb.sh` refuses an internal disk (it requires a *removable USB* block
device), refuses a mounted target (a stale automount under `/run/media` is what
produced the squashfs read errors on 2026-11-27), refuses a target smaller than
the image, and verifies by reading the first `<image size>` bytes back and
comparing SHA-256 — a mismatch is a failure, not a note. `--switch` then sets
`BootNext` to the Kuttu-OS entry, so the next reboot lands in Kuttu-OS without
F12; Kuttu-OS hands the boot back to the internal disk by itself.

Manual equivalent:

```sh
sudo dd if=kuttuos-efi.img of=/dev/sda bs=4M conv=fsync status=progress
sync
sudo head -c 107974656 /dev/sda | sha256sum    # compare with the artifact's sha
```

## 2. Switch the next boot to the USB (no F12)

```sh
sudo kuttu-boot-switch kuttu      # from a checkout: os-build/scripts/kuttu-boot-switch.sh
# expect: KUTTU_BOOT_SWITCH: next=<idx> label=Kuttu-OS current=<idx> result=switched|created
sudo reboot
```

Kuttu-OS then sets the next boot back to Ubuntu automatically (one-shot
`BootNext`), so the loop is: **Ubuntu → flash → `kuttu-boot-switch kuttu` →
reboot → Kuttu-OS → reboot → Ubuntu**.

To keep Kuttu-OS for a longer session:

```sh
kuttu-boot-switch stay             # on Kuttu-OS; buys exactly one extra boot
# or add kuttu.boot=stay to the kernel command line
```

Escape hatches: if the stick is removed, the firmware ignores the missing entry
and boots Ubuntu; if Kuttu-OS cannot write `BootNext`, it logs the failure and
leaves the table alone.

## 3. First graphical boot — what should happen

| Expectation | Where to look |
| --- | --- |
| Desktop on tty1: wallpaper, menu bar (top), dock (bottom) | the panel |
| Console login still available | Ctrl+Alt+F2 → `root` |
| SSH reachable | `ssh root@192.168.68.150` (host key changes each boot) |
| Session manifest | `/etc/kuttu/ui-build.txt` → `result: ok`, `compositor_features: drm` |
| Units | `systemctl status kuttu-session kuttu-shell` |
| Compositor journal | `/var/log/kuttu/compositor.log` → `BACKEND: drm`, `SOCKET_READY`, `CLIENT_MAPPED`, `FRAME: n=…` |

Then run the acceptance script with the Wi-Fi credentials up front (it asks
before it creates the log, so nothing typed is captured):

```sh
sh /root/test.sh "SSID" "passphrase"
# or: mount /dev/sda1 /mnt && sh /mnt/test.sh "SSID" "passphrase"
```

The `### UI / GRAPHICAL SESSION (P3/P4)` section reports the unit states, the
manifest, the three binaries, DRM connectors, compositor marker counts and both
journals.

## 4. If the screen is black or the session fails

```sh
# tty2 (Ctrl+Alt+F2) or SSH
systemctl status kuttu-session kuttu-shell --no-pager
journalctl -b -u kuttu-session -u kuttu-shell -n 80 --no-pager
cat /var/log/kuttu/compositor.log | tail -40
cat /etc/kuttu/ui-build.txt
ls -l /dev/dri
```

- `ConditionPathExists=/dev/dri` not met → the GPU driver did not bind
  (`lsmod | grep i915`, `dmesg | grep i915`).
- `kuttu-session` failed 3 times → `systemctl reset-failed kuttu-session`
  after fixing, or use `systemctl start kuttu-session` to retry once.
- Black screen but the session is active → check the compositor log for
  `EGL`/`GBM` errors; software rendering (softpipe) is expected on this build.
- Console recovery always works: tty2 login or SSH on `192.168.68.150`.

## 5. Known gaps in this image (not failures)

1. **Hardware GLES is software** (`kms_swrast`). Real iris/radeonsi needs
   `BR2_PACKAGE_MESA3D_LLVM` and a size-budget decision.
2. **HiDPI** renders at logical resolution and is upscaled by the software
   renderer; layout is correct, text is soft at 2×.
3. **Settings/Overview/Lock** have no layer surface yet, so those overlays are
   not painted by the host (the launcher, control centre, notifications and
   now the wallpaper are).
4. **Keymap is built-in `us`**; layout-independent keys (Tab/Enter/Esc/arrows/
   Space/Super+key) are correct, letter shortcuts are not on other layouts.
5. **Activity Manager** still launches as a CLI (its window path is a
   follow-up).

## 6. Evidence to keep

Copy back and attach to `docs/2026/11/28/results/`:

- `/var/log/kuttu-test.log`
- `/etc/kuttu/ui-build.txt`
- `cat /var/log/kuttu/compositor.log | head -80`
- a photo/screenshot of the desktop (the acceptance harness cannot capture the
  panel)
