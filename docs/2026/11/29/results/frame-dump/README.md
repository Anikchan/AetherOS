# Frame dump from the Dell — the black screen, in pixels

- Date: 2026-11-29
- Device: Dell, image `46267948798` (`b8e0d18`), DRM backend, `softpipe`
- How: `AETHER_COMPOSITOR_DUMP_FRAME=/tmp/unit.ppm` via a runtime systemd drop-in
  (`/run/systemd/system/aether-session.service.d/dump.conf`), `restart aether-session`,
  frame 4 dumped, `scp` to here.

**`unit-frame-upright.png` is the composed scanout.** The raw PPM rows are
bottom-up, so the file here is the upright view.

What it shows:

| Region | Expected | Dumped |
| --- | --- | --- |
| Wallpaper | `#0B1220 → #101725` gradient with glows | **pure black** |
| Menubar 1920×28 at y=0 | panel with logo, menus, tray, clock | **flat grey rounded bar, no content** |
| Dock 720×64 at (600,1016) | panel with five app tiles | **flat grey rounded bar, no content** |
| Launcher / notifications / control centre | unmapped (lazy) | absent (correct) |

Colour statistics: 95.7 % pure black, 4.3 % (46,46,46) / (54,54,54) in the two bars.

Compositor evidence from the same boot:

```
LAYER_SURFACE: background / menubar / dock / launcher / notifications / control-centre  (all 6)
LAYER_CONFIGURE: menubar 1920x28, dock 720x64, launcher 640x420, …
LAYER_DAMAGE: background 0,0,1920x1080 · menubar 0,0,1920x28 · dock 600,1016,720x64
FRAME: n=2 damage_px=2073600 frost_px=0 backdrop_px=0 backdrop_union_px=0
FRAME: n=3 damage_px=2       frost_px=0 backdrop_px=0
FRAME: n=4 damage_px=2       frost_px=0 backdrop_px=0
GLASS_SHADER: programs=3 (kawase-down, kawase-up, glass-composite)
```

So: every layer surface is mapped and damaged, the glass shaders compiled, and yet
the frame contains **no wallpaper and no surface content**, only two grey panel
shapes. `frost_px=0` and `backdrop_px=0` in every frame says the glass pass is
inactive while a panel-shaped fill is still drawn.

Conclusion: **the sun is the compositor's layer compositing, not the shell** — the
shell's own buffers (rendered headlessly from the same commit) contain the
wallpaper gradient and the menu text, so the pixels exist on the client side and
never reach the scanout.
