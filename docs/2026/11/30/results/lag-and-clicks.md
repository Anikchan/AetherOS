# Pointer lag and dead clicks — causes, fixes, and how they are measured

- Date: 2026-11-30 (evening IST)
- Image under test: build `46310075408` (`beb051e`), round
  `20261130T162711Z` (21/21), desktop verified healthy by the gate
- Owner report on that image: **"screen does not work. mouse pointer is slow
  and laggy. Icons are quite pale, click does not work, only some UI is there
  but nothing work."**

## 1. Clicks: libinput never emitted a single button event (fixed)

```
grep -c 'AETHER_COMPOSITOR_INPUT_BUTTON' /var/log/aether/compositor.log   -> 0
grep -c 'AETHER_COMPOSITOR_POINTER'      /var/log/aether/compositor.log   -> 494
journalctl -b -u aether-shell | grep -c 'state=press'                     -> 0
```

The touchpad produced motion for 58 minutes and **no button events at all**.
`libinput` ships with **tap-to-click disabled**, and the Dell's pad is a
clickpad, so a tap (what a user does on a laptop) generated nothing: no
`wl_pointer.button`, no dock press, no launch. Every "clickable" element on the
desktop was therefore dead by construction, which is exactly "click does not
work, only some UI is there but nothing work".

Fix: `configure_pointer_device()` in `compositor/src/backend/drm.rs`, called
from `InputEvent::DeviceAdded`:

- tap-to-click **enabled** (1/2/3 fingers = left/right/middle),
- tap-and-drag and drag-lock enabled,
- `Clickfinger` click method where supported (a clickpad is not a button pad),
- disable-while-typing enabled where available.

Marker (one per device, at hotplug):

```
AETHER_COMPOSITOR_INPUT_TAP: device=… tap=enabled fingers=5 drag=true drag_lock=true click_method=clickfinger dwt=true
```

A device without tap support logs `AETHER_COMPOSITOR_INPUT_DEVICE: … tap=unsupported`
instead of silently doing nothing.

## 2. Lag: every idle frame became a full-screen repaint (fixed)

The counters looked healthy (`frames=37624`, `idle_pct=6.6`, `render_ms=3.7`)
and the pointer still stalled. The reason is in the empty-frame path:

```
present_if_due → begin_frame() = None (no damage)
                → callbacks pending → present_empty()
                → drm.present() → render_frame() = "nothing to draw" → Ok(false)
                → state.damage_whole_output()            ← the mistake
                → next frame = full 1920×1080 repaint (131 ms at Minimal,
                  ~1 s at Full)
```

So each idle keepalive (every 2 s), each clock tick and each callback-only
frame forced a *whole-output* repaint, and while that 131 ms–1 s frame was
rendering, pointer updates waited in the damage bag. The pointer therefore moved
in bursts and felt laggy even though the compositor was "busy 93 % of the time".

Fix: an empty frame is completed immediately (`complete_frame`) so the client
callbacks are answered without inventing damage. Nothing is lost: element damage
is tracked by Smithay's tracker from commit counters, not from that bag.

## 3. Measurement that cannot lie again

`AETHER_COMPOSITOR_PRESENT_SUMMARY` every 5 s:

```
presents=… fps=… empty=… full=… avg_render_ms=… max_render_ms=… motions=… buttons=…
```

`presents`/`fps` are actual presented frames, `empty` counts frames with nothing
to draw, `full` counts whole-output repaints, `render_ms` is measured by the
backend, and `motions`/`buttons` count forwarded input. Before this marker the
only number available was a frame *counter* that also advanced for frames that
never reached the panel, which is how a 1 fps desktop was reported as 95 fps.

## 4. Acceptance (next image)

| Check | Expected |
| --- | --- |
| `AETHER_COMPOSITOR_INPUT_TAP` | `tap=enabled … click_method=clickfinger` |
| `AETHER_COMPOSITOR_PRESENT_SUMMARY` | `full=` near zero while idle, `max_render_ms` in the low tens, `fps` steady |
| tap on a dock tile | `AETHER_COMPOSITOR_INPUT_BUTTON` + `AETHER_SHELL_POINTER … state=press` in the logs, then the app's launch line |
| pointer | travels with the touchpad without multi-hundred-ms stalls |

## 5. Device-side click injection (test plumbing)

The device has no synthetic input tool, so a dock click through
`wl_pointer` → shell router → launch had only ever been exercised on the dev
host. `AETHER_COMPOSITOR_INJECT_POINTER` (the headless hook) is now queued by the
DRM backend too:

```
systemd.setenv=AETHER_COMPOSITOR_INJECT_POINTER=x=960,y=1040,button=1
```

logs `AETHER_COMPOSITOR_POINTER_INJECTION: backend=drm …`, then at the first
mapped frame moves the pointer to the dock and presses/releases `BTN_LEFT`
through the same `pointer_move_to`/`pointer_button_at` path libinput uses. A
successful run shows `AETHER_COMPOSITOR_POINTER … event=enter`, the shell's
`AETHER_SHELL_POINTER … state=press|release`, and the launch marker. It proves
everything except libinput's own tap translation, which needs one physical tap
(or `libinput debug-events` on tty2).
