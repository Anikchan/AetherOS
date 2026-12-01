# Click chain verified on the device (image `e67381b7`, build `46509570339`)

- Date: 2026-12-01, 06:28 IST
- Boot: clean image, one synthetic pointer action
  (`AETHER_COMPOSITOR_INJECT_POINTER=x=860,y=1050,button=1`, 6 s after start)

## The whole chain, in one boot

```
AETHER_COMPOSITOR_INPUT_TAP: device=DLL09D9:00 04F3:3147 Touchpad tap=enabled fingers=3
    drag=true drag_lock=true click_method=clickfinger dwt=true accel=Some(Adaptive)
AETHER_COMPOSITOR_POINTER_INJECTION: backend=drm x=860 y=1050 button=1
AETHER_COMPOSITOR_POINTER: surface=aether-shell-dock x=260 y=34 event=enter
AETHER_COMPOSITOR_POINTER: surface=aether-shell-dock x=260 y=34 event=button
AETHER_COMPOSITOR_POINTER: surface=aether-shell-dock x=260 y=34 event=button

AETHER_SHELL_POINTER: surface=aether-shell-dock x=260 y=34 button=1 state=press   window=860,1050
AETHER_SHELL_POINTER: surface=aether-shell-dock x=260 y=34 button=1 state=release window=860,1050
AETHER_SHELL_ACTIVATE: surface=dock item=aether-files
spawned aether-files source=registry argv=aether-files --launch aether-files

AETHER_COMPOSITOR_XDG_TOPLEVEL: output=eDP-1 client=0
AETHER_COMPOSITOR_WM_WINDOW: id=0 workspace=0 output=eDP-1 mode=floating rect=384,216,1152x648
AETHER_COMPOSITOR_SURFACE_ELEMENT: surface=window-0 buffer=1200x800 scale=1 placed=1152x648
```

`desktop-with-window.png` is the composed frame from that boot (frame 58): the
Files window with its real content (Documents list), the menu bar and the dock
with the running indicator. The frame is a vertical mirror of the panel — the
dump's `copy_texture` readback follows the buffer modifier — so the title text
reads mirrored here while the panel is upright.

## Lag, measured on the same image

```
AETHER_COMPOSITOR_PRESENT_SUMMARY: window_ms=6020 presents=3 fps=0.5 empty=3 full=0
    avg_render_ms=0.0 max_render_ms=0.0 motions=0 buttons=0
```

An idle desktop now presents only the 2-second keepalive frames, all empty, at
**zero** rendering cost, and `full=0`: no whole-screen repaint is triggered by
an idle or callback-only frame. Earlier on the same code path the frame counter
reached 1726 frames in 15.4 s (~112 fps) with `render_ms` 235 ms → 1.5 ms after
the measured-tier switch.

## Dock contrast

Dock band (`rows 1016-1080`) max luma **255** on this frame (was 162 with the
muted tint); the icons are `Tokens.text` (#F2F4F7) whether or not the app runs,
and the running dot is the only status indicator.

## Final boot state left on the machine

```
BootCurrent : 0006 (AetherOS running, clean cmdline — no injection, no dump)
BootNext    : 0005 (Ubuntu, one-shot)
BootOrder   : 0005,0002,0000,0003,0004,0001,0006
gate        : desktop evidence is healthy / SAFE_MODE cleared count=0
```

Any reboot, power cut or unhealthy boot lands on Ubuntu; `aether-boot-switch
aether` comes back.
