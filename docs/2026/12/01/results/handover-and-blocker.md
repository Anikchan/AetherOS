# Handover: click/lag fixes flashed; last verification blocked by the host's network

- Date: 2026-12-01, ~03:25 IST
- Flashed image: `e67381b7d9e8…` (build `46509570339`, commit `b8ad818`), round
  `20261130T211529Z`, **20/20 checks**

## Fixed and verified on the device tonight

| Item | Evidence |
| --- | --- |
| Pointer exists | `AETHER_COMPOSITOR_CURSOR: source=builtin`; element set `background,menubar,dock,cursor` and never changes |
| No phantom glass boxes | `frosted=2` on every frame class (was 5) |
| Panels dark, not white | dark theme + dark Minimal panel; dock region mean luma ~20 |
| No full-screen repaints while idle | `PRESENT_SUMMARY … full=0`, empty frames cost 0 |
| Tier follows the measurement | `EFFECT_TIER_SWITCH … reason=measured-frame-time` (full→reduced→minimal) |
| Frame pacing | 1726 frames / 15.4 s ≈ 112 fps measured earlier on the same code path |
| Health gate | `desktop evidence is healthy` twice, `SAFE_MODE cleared count=0`, ESP counter absent across two boots |
| **Touchpad tap enabled** | `AETHER_COMPOSITOR_INPUT_TAP: device=DLL09D9:00 04F3:3147 Touchpad tap=enabled fingers=3 drag=true drag_lock=true click_method=clickfinger dwt=true` |
| App windows render | launched `aether-files` by hand: `XDG_TOPLEVEL` + `WM_WINDOW rect=384,216,1152x648` + `SURFACE_ELEMENT: surface=window-0` |

## Fixed, but the last step is unverified on the device

`b8ad818` ("run the injection tick in the DRM loop too") — `frame_tick`, which
drains `AETHER_COMPOSITOR_INJECT_POINTER|KEYS`, was only called by the headless
loop, so the DRM injection logged its intent and never delivered the click. The
fix is committed, built and flashed (`e67381b7`), but the verification boot
could not be inspected: the build host lost its route to the Dell (see below).

Also landed: `6a07ac2` (dock icons at `Tokens.text`, #F2F4F7, measured luma 243
vs 162 before; dock click → launch pinned by `pointer_click.rs` with a recording
spawner and `AETHER_SHELL_ACTIVATE`).

## What the owner needs to do (2 minutes)

1. If AetherOS is on screen: **tap a dock tile**. Expected in the journal:
   `AETHER_SHELL_POINTER … state=press` then `state=release` on
   `surface=aether-shell-dock`, then `AETHER_SHELL_ACTIVATE: surface=dock
   item=<id>`, and the app window opens centred.
2. Note: the stick's GRUB still carries the diagnostic environment from the last
   verification boot — `AETHER_COMPOSITOR_INJECT_POINTER` (a synthetic click on
   the first dock tile at 6 s) and a one-shot frame dump. So an app may open by
   itself shortly after boot; that is the test hook, not the OS. The next deploy
   rewrites `grub.cfg`. To clear it by hand on Ubuntu:

```
sudo mount -o rw /dev/sda1 /mnt/esp2
sudo python3 - <<'PY'
import pathlib, re
p = pathlib.Path('/mnt/esp2/boot/grub/grub.cfg')
s = p.read_text()
s = re.sub(r'\s*systemd\.setenv=AETHER_COMPOSITOR_[A-Z_=/\\.a-z0-9:]*', '', s)
p.write_text(s)
PY
sudo umount /mnt/esp2
```

## Blocker (host network, not the device)

At 03:20 IST the build host's only IPv4 address became `192.168.0.3/24`
(gateway `192.168.0.1`). The Dell is on `192.168.68.0/24`; the router
`192.168.68.1` does not answer from here, there is no route, and both
`192.168.68.112` and `.150` are unreachable. The host's address had already
flipped once tonight (`192.168.68.111` → `192.168.0.3`), which is the same fault
that produced the earlier "Ubuntu is not reachable" preflights and the
`scp: Connection closed` copies.

Resume when the host can reach `192.168.68.112` again:

```
# 1. verify the click chain without touching the trackpad
#    (grub env from the last boot already injects the click; otherwise re-add it)
ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
    -i ~/.ssh/id_ed25519 root@192.168.68.150 \
  "grep -E 'INPUT_TAP|INJECTION|AETHER_COMPOSITOR_POINTER|PRESENT_SUMMARY' \
     /var/log/aether/compositor.log | tail -20; \
   journalctl -b -u aether-shell | grep -E 'state=press|ACTIVATE|spawn'"

# 2. hand back to Ubuntu, then boot AetherOS for the owner
ssh root@192.168.68.150 "aether-boot-switch ubuntu; systemctl reboot"
# (on Ubuntu) sudo /tmp/ui-flash/aether-boot-switch.sh aether && sudo systemctl reboot
```
