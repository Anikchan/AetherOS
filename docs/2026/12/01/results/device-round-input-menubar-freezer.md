# Device round: input fixes, menu bar, freezer (image `c9b07a07`, build `46602730130`)

- Date: 2026-12-01, 08:45–09:15 UTC (14:15–14:45 IST)
- Image: `c9b07a077374…` (commit `a633e01`), round `20261201T083047Z` **20/20**
- One injected pointer action per boot (GRUB truncates `;`, see below)

## 1. Menu bar is interactive

| Click | Device evidence |
| --- | --- |
| logo (18,14) | `AETHER_SHELL_ACTIVATE: surface=menubar item=start-menu` · `AETHER_SHELL_START_MENU: action=open` · `aether-shell-launcher` painted 640×420 |
| title (175,14) | `AETHER_SHELL_MENU: menu=AetherOS action=open` · new layer surface `namespace=aether-shell-menu size=600x240` |
| tray (1772,14) | `AETHER_SHELL_ACTIVATE: surface=tray item=sound` · `AETHER_SHELL_TRAY: item=sound action=open` |

The dropdown frame (`desk-57.ppm` from that boot) shows the panel with rows
`About AetherOS · Settings… · Lock Screen · Sleep · Restart… · Shut Down…`
(disabled rows are visibly dimmed). The start menu frame shows the launcher
panel mapped.

## 2. Input policy and the suspend/resume fix

```
AETHER_COMPOSITOR_INPUT_TAP: … Touchpad tap=enabled fingers=3 drag=true drag_lock=true click_method=clickfinger dwt=false accel=Some(Adaptive)
AETHER_COMPOSITOR_INPUT_POLICY: tap=enabled dwt=off speed=1.3
```

VT switch test (what a lid-close/sleep does):

```
AETHER_COMPOSITOR_DRM_SESSION_EVENT: state=paused
AETHER_COMPOSITOR_INPUT_EVENT: state=suspended
AETHER_COMPOSITOR_DRM_SESSION_EVENT: state=active
AETHER_COMPOSITOR_INPUT_EVENT: state=resumed
```

Before this image the same switch left libinput suspended for the rest of the
boot — the desktop rendered and received no input at all (confirmed on the
previous image: 0 pointer/key events after the switch).

## 3. Freezer works on the device

```
systemctl is-active aether-freezer                -> active
aether-freezer adopt aether-files 942             -> AETHER_FREEZER: app=aether-files pid=942 state=adopted reason=spawn
aether-freezer freeze aether-files                -> state=frozen reason=manual
cat /sys/fs/cgroup/aether-apps/aether-files/cgroup.freeze -> 1
aether-freezer thaw aether-files                  -> state=thawed reason=manual
cat …/cgroup.freeze                               -> 0
```

Honest limit observed: the **idle** rule (120 s without focus and without CPU
growth) did not fire in a 2-minute window because the test app kept
accumulating a little CPU (Slint repaints), and because `aether-freezer active
<id>` had marked it focused. The mechanism (cgroup write, read-back, freeze and
thaw, markers) is proven; the idle heuristic needs a genuinely idle app to be
observed over a longer window.

## 4. GRUB eats `;`

The kernel command line showed only the first injected action:
`systemd.setenv=AETHER_COMPOSITOR_INJECT_POINTER=x=18,y=14,button=1` and nothing
after it. GRUB treats `;` as its own command separator, so the list and every
later `systemd.setenv` were dropped. `parse_pointer_list` now accepts `|` as the
separator (`ead2090`); a single action is unaffected.

## 5. Left on the machine

```
BootCurrent : 0006 (AetherOS, clean cmdline: no injection, no dump)
BootNext    : 0005 (Ubuntu, one-shot)
BootOrder   : 0005,0002,0000,0003,0004,0001,0006
gate        : desktop evidence is healthy / SAFE_MODE cleared count=0
idle frames : presents=3/6 s, all empty, full=0  (no wasted repaint)
```
