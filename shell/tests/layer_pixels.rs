//! Painting the Slint scene for the layer host (P3-T02 → P4).
//!
//! The shell draws one composed scene and crops it into the layer-surface
//! buffers. This test drives that renderer directly (no compositor): it proves
//! a frame is painted, that an unchanged shell is *not* repainted, that a
//! settings change repaints and changes pixels, and it measures the cost of a
//! frame at the two reference sizes the D6 reports.
//!
//! One test function: the software-renderer platform is installed process-wide,
//! and a component's window must not be re-targeted while it is being painted
//! (`render::render_argb_into` draws the most recently created window, so the
//! two sizes are measured one component at a time).

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use kuttu_shell::config::SettingsStore;
use kuttu_shell::host::plan;
use kuttu_shell::paint::LayerPainter;
use kuttu_shell::services::{Battery, Services};
use kuttu_shell::{PowerMode, ShellController, ShellRoot};

#[derive(Default)]
struct QuietServices;

impl Services for QuietServices {
    fn set_wifi(&mut self, _on: bool) -> Result<(), String> {
        Ok(())
    }
    fn set_bluetooth(&mut self, _on: bool) -> Result<(), String> {
        Ok(())
    }
    fn set_volume(&mut self, _volume: f32) -> Result<(), String> {
        Ok(())
    }
    fn set_brightness(&mut self, _brightness: f32) -> Result<(), String> {
        Ok(())
    }
    fn set_power_mode(&mut self, _mode: PowerMode) -> Result<(), String> {
        Ok(())
    }
    fn battery(&mut self) -> Option<Battery> {
        Some(Battery {
            percent: 84,
            charging: false,
        })
    }
    fn lock_session(&mut self) -> Result<(), String> {
        Ok(())
    }
}

fn temp_config_root(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "kuttu-layer-pixels-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn shell(tag: &str) -> (Rc<ShellController>, PathBuf) {
    let root = temp_config_root(tag);
    let ui = ShellRoot::new().expect("ShellRoot");
    let controller = ShellController::new(
        ui,
        Box::new(QuietServices),
        SettingsStore::new(root.clone()),
    );
    (controller, root)
}

/// Force the scene to change so the next paint is a real repaint.
fn dirty(controller: &ShellController, tick: u32) {
    controller
        .ui()
        .set_clock(format!("{:02}:{:02}", 9 + tick % 12, tick % 60).into());
}

#[test]
fn frames_repaint_on_change_and_respect_the_motion_settings() {
    kuttu_ui::render::init().expect("software renderer platform");

    // --- 1920x1080: the first frame, then a settings change ---------------
    let (controller, root) = shell("main");
    let output = (1920, 1080);
    let mut painter = LayerPainter::new(controller.ui(), output, 1).expect("painter");
    assert_eq!(painter.frames(), 1, "the host paints a first frame");
    assert_eq!(painter.size(), (1920, 1080));

    // Dock icon contrast (2026-11-30 owner report: "icons are quite pale"). At
    // boot most dock tiles have not launched, and the tile used to draw its icon
    // with `Tokens.text-muted` (#9AA4B2) instead of `Tokens.text` (#F2F4F7), so
    // the dock read as disabled. Sample the first *not running* tile: the dock
    // sits at (600,1016) in the composed window, tile i's 24 px icon box is
    // centred at window (861 + 66·i, 1048) (56 px tile + 10 px gap).
    let (icon_index, icon_name) = {
        let state = controller.state();
        state
            .dock_apps()
            .iter()
            .enumerate()
            .find(|(_, app)| !app.running)
            .map(|(index, app)| (index, app.name.clone()))
            .expect("a dock tile that has not launched yet")
    };
    // The dock panel is centred and its width depends on how many tiles it
    // has (the pinned set plus any discovered app pinned on this host), so the
    // tile centre is derived, not hardcoded: a bare CI runner can have a
    // different app set from the dev host (2026-12-09).
    let tiles = controller.state().dock_apps().len();
    let panel = if tiles == 0 {
        96
    } else {
        (16 + tiles * 56 + (tiles.saturating_sub(1)) * 10).max(96)
    };
    let icon_x = (1920 - panel) / 2 + 8 + 66 * icon_index as usize + 28;
    let mut brightest = 0u32;
    for y in 1036..1060usize {
        for x in (icon_x - 12)..(icon_x + 12) {
            let pixel = painter.pixels()[y * 1920 + x];
            let luma = (299 * pixel.red as u32 + 587 * pixel.green as u32 + 114 * pixel.blue as u32)
                / 1000;
            brightest = brightest.max(luma);
        }
    }
    println!("dock tile {icon_index} ({icon_name}, not running): brightest icon luma {brightest}");
    // Since 2026-12-01 every tile draws its glyph in its own colour (accent
    // #4C8DFF, success #3DD68C, warning #F5A524, purple #8B6CFF) so the tiles are
    // tellable apart; the dimmest of those (accent/purple) is luma ~134. What
    // must stay true is that the icon is not the "no launch target" treatment
    // (#6B7684 at 50 % opacity over the panel, ~65) and is far above the panel
    // body (#1A1F27, ~26).
    assert!(
        brightest >= 120,
        "a launchable dock icon paints at its own colour, not dimmed (tile {icon_index} \
         {icon_name}: brightest luma {brightest})"
    );

    // Nothing changed: no repaint, no commits (the "no busy loop" contract).
    assert!(
        !painter.paint(controller.ui()).expect("paint"),
        "an idle shell must not repaint"
    );

    let before: Vec<u8> = painter
        .pixels()
        .iter()
        .flat_map(|pixel| [pixel.red, pixel.green, pixel.blue, pixel.alpha])
        .collect();
    // A settings change (Appearance → Text scale, 100 % → 125 %) must repaint
    // and must change the pixels.
    controller.cycle_setting("theme.text-scale");
    assert_eq!(
        controller.a11y().text_scale_percent(),
        125,
        "the settings change reached the accessibility tokens"
    );
    assert!(
        painter.paint(controller.ui()).expect("paint"),
        "a settings change repaints"
    );
    let after: Vec<u8> = painter
        .pixels()
        .iter()
        .flat_map(|pixel| [pixel.red, pixel.green, pixel.blue, pixel.alpha])
        .collect();
    assert_ne!(before, after, "two renders around a settings change differ");
    assert_eq!(painter.frames(), 2);

    // A glass-tier change (Appearance → Effects tier, full → reduced) reaches
    // the components. The tier selects the compositor's material (P4-T04) and
    // the panels' own tint does not change with it, so the assertion is on the
    // property the renderer reads, not on pixels.
    controller.cycle_setting("theme.effects-tier");
    assert_ne!(
        controller.effect_tier().as_str(),
        "full",
        "the tier changed"
    );
    assert_eq!(
        controller.ui().get_tier(),
        kuttu_shell::GlassTier::Reduced,
        "the tier reaches the rendered components"
    );
    let _ = painter.paint(controller.ui()).expect("paint");
    // In `layer-host` mode the only mapped chrome (menu bar, dock) does not
    // read the glass tier, so this change may legitimately have nothing to
    // repaint; the rendered property above is the proof. (Before the partial
    // renderer every frame repainted the whole canvas and hid this.)

    // The dirty region is reported, and it is what the host uses to decide
    // which surfaces to commit.
    let menubar = plan()
        .into_iter()
        .find(|request| request.name == "menubar")
        .unwrap();
    assert!(
        painter.touched(&menubar),
        "the text-scale change repaints the menu bar"
    );

    // The wallpaper surface: the design gradient at output size, opaque
    // everywhere (the compositor must never see a hole in it).
    let mut wallpaper = Vec::new();
    let started = Instant::now();
    let (bg_width, bg_height) = painter.write_wallpaper(1, &mut wallpaper);
    let background_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!((bg_width, bg_height), (1920, 1080));
    assert_eq!(wallpaper.len(), 1920 * 1080 * 4);
    assert!(
        wallpaper.chunks_exact(4).all(|pixel| pixel[3] == 0xff),
        "the wallpaper is opaque everywhere (alpha 255)"
    );
    assert!(
        wallpaper
            .chunks_exact(4)
            .all(|pixel| pixel[..3] != [0, 0, 0]),
        "the wallpaper has no transparent/palette holes"
    );

    // Per-surface copy cost (crop + ARGB packing) for every chrome surface.
    let mut scratch = Vec::new();
    let mut surface_ms = vec![("background", background_ms)];
    for request in plan() {
        if request.layer == 0 {
            continue; // the wallpaper is painted, not cropped
        }
        let started = Instant::now();
        painter
            .write_surface(&request, 1, &mut scratch)
            .expect("surface pixels");
        surface_ms.push((request.name, started.elapsed().as_secs_f64() * 1000.0));
    }

    // Frame cost: paint 20 changed frames and report the median of the last 17.
    let mut frames = Vec::new();
    for tick in 0..20 {
        dirty(&controller, tick);
        let started = Instant::now();
        assert!(painter.paint(controller.ui()).expect("paint"));
        frames.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    frames.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = frames[frames.len() / 2];
    println!(
        "KUTTU_SHELL_PAINT_TIMING: size=1920x1080 canvas_ms={median:.3} max_ms={:.3} frames={}",
        frames[frames.len() - 1],
        painter.frames()
    );
    for (name, ms) in &surface_ms {
        println!("KUTTU_SHELL_PAINT_SURFACE: size=1920x1080 surface={name} ms={ms:.3}");
    }

    // Reduce motion: the host ticks slower (animations are collapsed), which is
    // the only cadence change the settings ask for.
    controller.toggle_setting("theme.reduce-motion", true);
    assert!(controller.a11y().reduce_motion);
    let motion = kuttu_shell::wayland::frame_interval(&controller);
    assert_eq!(
        motion.as_millis(),
        100,
        "reduce-motion slows the frame clock"
    );
    controller.toggle_setting("theme.reduce-motion", false);
    assert_eq!(
        kuttu_shell::wayland::frame_interval(&controller).as_millis(),
        16
    );
    let _ = std::fs::remove_dir_all(root);

    // --- 1280x800: a second component, measured before anything else paints it
    let (small, root) = shell("small");
    let mut painter = LayerPainter::new(small.ui(), (1280, 800), 1).expect("painter");
    let mut frames = Vec::new();
    for tick in 0..20 {
        dirty(&small, tick);
        let started = Instant::now();
        assert!(painter.paint(small.ui()).expect("paint"));
        frames.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    frames.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = frames[frames.len() / 2];
    println!(
        "KUTTU_SHELL_PAINT_TIMING: size=1280x800 canvas_ms={median:.3} max_ms={:.3} frames={}",
        frames[frames.len() - 1],
        painter.frames()
    );
    let mut scratch = Vec::new();
    let started = Instant::now();
    let _ = painter.write_wallpaper(1, &mut scratch);
    println!(
        "KUTTU_SHELL_PAINT_SURFACE: size=1280x800 surface=background ms={:.3}",
        started.elapsed().as_secs_f64() * 1000.0
    );
    for request in plan() {
        if request.layer == 0 {
            continue;
        }
        let started = Instant::now();
        painter
            .write_surface(&request, 1, &mut scratch)
            .expect("surface pixels");
        println!(
            "KUTTU_SHELL_PAINT_SURFACE: size=1280x800 surface={} ms={:.3}",
            request.name,
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    // A 2x output doubles the buffer but not the canvas: the copy upscales.
    let request = plan()
        .into_iter()
        .find(|request| request.name == "menubar")
        .unwrap();
    let (width, height) = painter
        .write_surface(&request, 2, &mut scratch)
        .expect("scaled surface pixels");
    assert_eq!((width, height), (2560, 56), "scale 2 doubles the buffer");

    let _ = std::fs::remove_dir_all(root);
}
