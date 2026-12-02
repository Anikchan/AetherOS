# The owner's desktop bug list: fixes and honest status

- Date: 2026-12-02 (round 1 + round 2), image `027305f8` (build `46731975644`, commit `f3c49f4`)
- Owner list: Wi-Fi/BT lists, brightness, click-outside, performance, right click, app-name menu,
  spotlight rows, typing in the terminal, and "add all of this as regression testing".

## Fixed and verified on the Dell

| Item | Evidence |
| --- | --- |
| **Wi-Fi must list SSIDs** | tray Wi-Fi → `AETHER_SHELL_ACTIVATE: surface=tray item=wifi` · `AETHER_SHELL_NET: action=scan section=wifi networks=13 state="Disconnected" backend=wpa_supplicant note=""` (first scan timed out, the retry found 13 — the panel shows both honestly) |
| **Bluetooth list** | panel section with `bluetoothctl devices`; no radio in the room during the test, so the honest empty list is what the panel shows |
| **Tray opens real panels** | `AETHER_SHELL_TRAY: item=wifi action=open`, `item=sound action=open`, and `AETHER_COMPOSITOR_FOCUS: surface=aether-shell-control-center reason=layer` |
| **Dock icons distinguishable** | colour per tile position (accent/green/amber/violet), visible in the composed frame |
| **Restart / Shut Down** | they now run `systemctl reboot|poweroff|suspend` on a thread; the machine went to Ubuntu when the owner used them (observed) |
| **Latency: no panel-sized repaints** | shell damages only Slint's dirty rectangles; chrome repaints coalesced to 20 Hz; `FRAME_SLOW` count is 6 for a whole boot, all in the first second (swapchain warm-up) |
| **Pointer duplicate removed** | `INPUT_DEVICE: device=PS/2 Generic Mouse disabled=duplicate-of-touchpad` |

## Fixed, proven headless, needs one hand on the machine

| Item | Proof |
| --- | --- |
| **Typing in an app** | `compositor/tests/p4_typing_focus.rs`: with the return-focus fix disabled the terminal saw only its own press/release and the shell got the keys; with it, the terminal receives `[(30, true), (30, false)]`. Three root causes: an exclusive layer took focus and never returned it, a new window was focused before it was mapped, and a re-opened launcher never re-took focus |
| **Right click** | `shell/tests/context_menu.rs` and the compositor's right-click target test; menu rows for window / desktop / dock, `AETHER_COMPOSITOR_CONTEXT` + `AETHER_SHELL_CONTEXT` markers |
| **Brightness slider** | `shell/tests/control_center.rs` writes a fake `/sys/class/backlight` root; the device read shows the real node is present |
| **Click outside closes** | `control_center.rs` dismisses on a wallpaper click (`AETHER_SHELL_DISMISS`) |
| **App-name opens the menu** | `menubar_actions.rs` |
| **Spotlight lists apps** | `control_center.rs` asserts ≥6 rows with an empty query |
| **Task manager accuracy** | 82 crate tests + 25-case selftest: busy loop 100 % ± 10 points, RSS within 5 % of the app's own figure, PSS, `frozen` from `cgroup.freeze` |

## Regression scope

`docs/REGRESSION.md` R01–R15: every row names an automated guard (path) or an exact device
command; `os-build/scripts/check-regression-doc.sh` + its selftest run in CI so the list cannot
rot, and `os-build/test/taskmanager-accuracy-selftest.sh` measures the numbers rather than trusting
them.

## Not verified by me

Physical typing after opening/closing the launcher, two-finger-tap right click, a real Wi-Fi join
(needs the owner's passphrase), the panel actually dimming, and the "AetherOS" label click — all of
these need the owner's hand; each has a journal grep in `docs/REGRESSION.md` and in the three D6
files listed below.

## Files

`docs/2026/12/01/results/control-center-and-spotlight.md`, `typing-and-right-click.md`,
`taskmanager-accuracy-and-regression.md`, `docs/REGRESSION.md`.

## One self-inflicted incident, recorded

A multi-click injection used `|` as the separator on the kernel command line; GRUB parses `|` as a
script token, the `linux` line became invalid and the machine stopped at the boot menu until a power
cycle. `parse_pointer_list` now accepts `+` (and the parser documents that `;` and `|` must never
appear on a kernel command line).
