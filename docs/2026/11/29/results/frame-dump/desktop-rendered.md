# The desktop, in pixels — black screen closed

- Date: 2026-11-29
- Image: build `46289611175` (`56e8f0d`), DRM backend, `softpipe`
- Capture: `AETHER_COMPOSITOR_DUMP_FRAME=/tmp/unit.ppm` (via `systemd.setenv` on the
  kernel command line), frame 4, `glReadPixels` of the scanout, PPM→PNG

`desktop-rendered.png` is the composed frame from the panel:

- wallpaper gradient with its glows (no black field),
- **menu bar**: AetherOS logo + `AetherOS · File · Edit · View · Window`, and on the
  right Wi-Fi, Bluetooth, volume, battery `100 %`, clock `17:56`,
- **dock**: four app tiles (Files, Images, Browser, Text) with running indicators.

Measured on the same frame: menubar rows 5/14 max = 216/242 (text), brightest
pixel in the band = `(255,255,255)`, dock row 1048 max = 242 (icons). Before the
fix the same rows were pixel-identical to the wallpaper (`min/max/mean 11/13/12`).

## What closed it

1. **`on_commit_buffer_handler` was never called** (`5c00729`): Smithay never
   created a `RendererSurfaceState`, so `from_surface` returned `None` for every
   client buffer and no surface could ever be an element.
2. **Element order was inverted** (`5e44727`): `render_frame` takes elements
   **front-to-back** and hides later ones behind earlier *opaque* regions; building
   them back-to-front made the full-screen wallpaper frontmost, so every menu-bar
   and dock element was `Skipped` on every frame and painted last (on top).

Both defects were invisible to every marker the project had; the frame dump is
what made them measurable, and `SURFACE_ELEMENT` is now a graded checklist item.
