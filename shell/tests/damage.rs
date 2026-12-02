//! Damage accounting for the layer host (2026-12-02 owner report: UI, mouse
//! and typing lag).
//!
//! The scene is rendered into a persistent ARGB canvas and each layer surface
//! copies its rectangle out of it. This test drives the same [`LayerPainter`]
//! the host uses and asserts what a one-character edit and a one-tile hover
//! actually damage:
//!
//! * a launcher search edit repaints the launcher, never the menu bar, dock or
//!   the always-mapped panels;
//! * a control-centre quick-tile hover repaints one 150x64 tile (9,600 px), not
//!   the 340x~1000 panel it sits in.
//!
//! Before the fix Slint ran in `NewBuffer` mode (every frame = 1920x1080) and
//! `sync` replaced every model on every key, so the same edit cost the whole
//! 2,073,600-px canvas.
//!
//! One test function: the software-renderer platform is installed process-wide.

use std::path::PathBuf;

use i_slint_backend_testing::{ElementHandle, ElementQuery};

use aether_shell::config::SettingsStore;
use aether_shell::host::plan;
use aether_shell::model::Overlay;
use aether_shell::paint::LayerPainter;
use aether_shell::pointer::{PointerEvent, PointerKind, PointerRouter};
use aether_shell::services::{Battery, Services};
use aether_shell::{PowerMode, ShellController, ShellRoot};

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

fn temp_config_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "aether-damage-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

/// Centre of the largest visible element with this accessible label.
fn target(ui: &ShellRoot, label: &str) -> (f64, f64) {
    let mut handles: Vec<ElementHandle> = ElementQuery::from_root(ui)
        .match_accessible_label(label)
        .find_all()
        .into_iter()
        .filter(|handle| handle.size().width > 0.0 && handle.size().height > 0.0)
        .collect();
    handles.sort_by(|a, b| {
        let area = |handle: &ElementHandle| handle.size().width * handle.size().height;
        area(b).partial_cmp(&area(a)).unwrap()
    });
    let handle = handles
        .first()
        .unwrap_or_else(|| panic!("no visible element labelled {label:?}"));
    let position = handle.absolute_position();
    let size = handle.size();
    (
        position.x as f64 + size.width as f64 / 2.0,
        position.y as f64 + size.height as f64 / 2.0,
    )
}

fn damaged_area(painter: &LayerPainter) -> i64 {
    painter
        .dirty_rects()
        .iter()
        .map(|rect| rect.width as i64 * rect.height as i64)
        .sum()
}

#[test]
fn a_key_edit_and_a_tile_hover_damage_only_their_own_surface() {
    aether_ui::render::init().expect("software renderer platform");
    let root = temp_config_root();
    let ui = ShellRoot::new().expect("ShellRoot");
    let controller = ShellController::new(
        ui,
        Box::new(QuietServices),
        SettingsStore::new(root.clone()),
    );
    let output = (1920, 1080);
    let mut painter = LayerPainter::new(controller.ui(), output, 1).expect("layer-host scene");
    let surface = |name: &str| {
        plan()
            .into_iter()
            .find(|request| request.name == name)
            .unwrap_or_else(|| panic!("{name} is in the host plan"))
    };

    // --- typing in the launcher: launcher only --------------------------
    controller.open(Overlay::Launcher);
    let _ = painter.paint(controller.ui());
    assert!(
        controller.handle_key("q"),
        "the launcher field takes the character"
    );
    assert!(painter
        .paint(controller.ui())
        .expect("repaint after typing"));
    let launcher = surface("launcher");
    assert!(
        painter.touched(&launcher),
        "the search field and rows are in the launcher"
    );
    for name in ["menubar", "dock", "control-center", "notifications"] {
        assert!(
            !painter.touched(&surface(name)),
            "typing in the launcher must not repaint {name}"
        );
    }
    let area = damaged_area(&painter);
    println!("AETHER_SHELL_TEST_DAMAGE: launcher-typing px={area}");
    assert!(
        area < 400_000,
        "a launcher edit is panel-sized, not the 2,073,600-px canvas (got {area})"
    );

    // A redundant sync (the controller runs one after every handler) must not
    // repaint anything: replacing an unchanged model repainted the dock — the
    // owner's "flash at the bottom" — before the model cache.
    controller.sync();
    assert!(
        !painter.paint(controller.ui()).expect("paint"),
        "an unchanged sync repaints nothing"
    );

    // --- hovering a control-centre quick tile: one tile -----------------
    controller.open(Overlay::ControlCenter);
    let _ = painter.paint(controller.ui());
    let panel = surface("control-center");
    let placement = panel.placement(output);
    let (x, y) = target(controller.ui(), "Wi-Fi");
    let local = (x - placement.0 as f64, y - placement.1 as f64);
    let mut router = PointerRouter::new();
    router.route(
        controller.ui(),
        PointerEvent {
            surface: "aether-shell-control-center",
            local,
            placement,
            kind: PointerKind::Enter,
        },
    );
    router.route(
        controller.ui(),
        PointerEvent {
            surface: "aether-shell-control-center",
            local: (local.0 + 4.0, local.1 + 2.0),
            placement,
            kind: PointerKind::Motion,
        },
    );
    assert!(painter.paint(controller.ui()).expect("repaint after hover"));
    assert!(
        painter.touched(&panel),
        "the hovered tile is inside the control centre"
    );
    let area = damaged_area(&painter);
    println!("AETHER_SHELL_TEST_DAMAGE: control-center-hover px={area}");
    assert_eq!(
        painter.dirty_rects().len(),
        1,
        "one tile is one dirty rectangle: {:?}",
        painter.dirty_rects()
    );
    assert!(
        area <= 150 * 64,
        "a quick-tile hover repaints the 9,600-px tile, not the 357,000-px panel \
         (got {area})"
    );
    for name in ["menubar", "dock", "launcher"] {
        assert!(
            !painter.touched(&surface(name)),
            "a tile hover must not repaint {name}"
        );
    }

    let _ = std::fs::remove_dir_all(root);
}
