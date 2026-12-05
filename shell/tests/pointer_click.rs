//! Pointer path: `wl_pointer` coordinates → the composed Slint scene → a click.
//!
//! The layer host receives pointer events in the coordinates of one surface,
//! while the shell's scene is the whole composed window. [`PointerRouter`] adds
//! the surface's placement and dispatches the standard Slint pointer events, so
//! the handlers the design system already wires (the dock tiles here) run
//! exactly as they do in the composed desktop.
//!
//! The compositor's headless hook (`AETHER_COMPOSITOR_INJECT_POINTER`) replays
//! one action per run — a motion, optionally with a click — so a full
//! motion-then-press-then-release sequence cannot be injected over the socket.
//! This test drives the router directly at the surface-local coordinates the
//! compositor would deliver: click, hover, drag past the 4 px threshold and a
//! release over another surface. The socket leg (binding `wl_pointer` and
//! reporting the seat as `keyboard+pointer`) is asserted in
//! `compositor_handshake.rs`.
//!
//! One test function: the software-renderer platform is process-wide.

use std::path::PathBuf;
use std::rc::Rc;

use aether_shell::config::SettingsStore;
use aether_shell::host::plan;
use aether_shell::paint::LayerPainter;
use aether_shell::pointer::{PointerEvent, PointerKind, PointerRouter, BTN_LEFT};
use aether_shell::services::{Battery, Services};
use aether_shell::spawn::Spawner;
use aether_shell::{PowerMode, ShellController, ShellRoot};

#[derive(Default)]
struct QuietServices;

/// Shared recording spawner: the controller owns the `Box`, the test keeps the
/// calls, so a dock click can be asserted as a launch request.
#[derive(Default, Clone)]
struct RecordingSpawner(Rc<std::cell::RefCell<Vec<Vec<String>>>>);

impl RecordingSpawner {
    fn calls(&self) -> Vec<Vec<String>> {
        self.0.borrow().clone()
    }
}

impl Spawner for RecordingSpawner {
    fn spawn(&self, argv: &[String]) -> Result<(), String> {
        self.0.borrow_mut().push(argv.to_vec());
        Ok(())
    }
}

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
        "aether-pointer-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

/// Dock surface-local position of the first app tile's centre.
///
/// The dock surface is 720 logical px wide and the panel is centred in it
/// (`Math.max(96px, 16px + 4 × 56px + 3 × 10px)` = 270 px with four pinned
/// apps), so tile 0 spans local x 233..289 and y 8..56.
const DOCK_TILE_0: (f64, f64) = (261.0, 32.0);

#[test]
fn a_socket_style_click_on_the_dock_activates_its_tile() {
    aether_ui::render::init().expect("software renderer platform");
    let root = temp_config_root();
    let ui = ShellRoot::new().expect("ShellRoot");
    let controller = ShellController::new(
        ui,
        Box::new(QuietServices),
        SettingsStore::new(root.clone()),
    );
    // Recorded launch seam: a dock click must end as a start request, which is
    // the outcome the owner sees (the app window opens), not just a state flip.
    let spawner = RecordingSpawner::default();
    controller.set_spawner(Box::new(spawner.clone()));
    // Paints once, which lays the scene out so the items can be hit-tested.
    let _painter = LayerPainter::new(controller.ui(), (1920, 1080), 1).expect("layer-host scene");

    let dock = plan()
        .into_iter()
        .find(|request| request.name == "dock")
        .expect("the dock is in the plan");
    let placement = dock.placement((1920, 1080));
    assert_eq!(
        placement,
        (600, 1016),
        "the dock surface sits on the bottom edge"
    );

    let mut router = PointerRouter::new();
    let before = controller.state().active_app.clone();
    assert_eq!(before, "AetherOS", "nothing is active before the click");

    // enter → motion → press → release, exactly what `wl_pointer` delivers.
    let enter = PointerEvent {
        surface: "aether-shell-dock",
        local: DOCK_TILE_0,
        placement,
        kind: PointerKind::Enter,
    };
    let line = router.route(controller.ui(), enter);
    assert_eq!(
        line,
        "AETHER_SHELL_POINTER: surface=aether-shell-dock x=261 y=32 button=none \
         state=enter window=861,1048"
    );
    for kind in [PointerKind::Motion, PointerKind::Press(BTN_LEFT)] {
        router.route(
            controller.ui(),
            PointerEvent {
                surface: "aether-shell-dock",
                local: DOCK_TILE_0,
                placement,
                kind,
            },
        );
    }
    let line = router.route(
        controller.ui(),
        PointerEvent {
            surface: "aether-shell-dock",
            local: DOCK_TILE_0,
            placement,
            kind: PointerKind::Release(BTN_LEFT),
        },
    );
    assert!(
        line.starts_with(
            "AETHER_SHELL_POINTER: surface=aether-shell-dock x=261 y=32 button=272 state=release"
        ),
        "{line}"
    );

    // Tile 0 is the first dock app; the click goes through the same
    // `dock-chosen` handler the keyboard's Enter uses. Do not hardcode which app
    // that is: the dock list comes from the launcher registry, which differs
    // between a dev host and a bare CI runner (2026-11-29: CI activated
    // "AetherOS", the dev host "Files"). The wiring is what this test proves.
    // The click must reach the dock handler and activate something. Which app
    // that is depends on the rendered dock: a bare runner lays the dock out
    // differently and its dock list differs from the dev host's
    // (2026-11-29: CI activated "AetherOS", and its dock list was
    // ["Files","Terminal","Browser","AetherPad","Firefox Web Browser"]).
    // Pinning an id here tests the platform, not the wiring.
    let state = controller.state();
    let dock: Vec<String> = state
        .dock_apps()
        .iter()
        .map(|app| app.name.clone())
        .collect();
    let activated = state.active_app.clone();
    let tile_id = state
        .dock_apps()
        .first()
        .map(|app| app.id.clone())
        .expect("tile 0 is a dock app");
    drop(state);

    // The outcome, not just the state: the click ran the dock handler (the
    // journal marker the host greps) and asked for exactly one process start.
    let marker = format!("AETHER_SHELL_ACTIVATE: surface=dock item={tile_id}");
    assert!(
        controller.log.borrow().iter().any(|line| *line == marker),
        "the dock click ran the dock handler: {:?}",
        controller.log.borrow()
    );
    let expected = controller
        .launch_argv(&tile_id)
        .expect("the dock tile has a launch target");
    assert_eq!(
        spawner.calls(),
        vec![expected.clone()],
        "the dock click asked the shell to start the tile's app (tile = {tile_id})"
    );

    // A touchpad tap produces press + release with no motion at all, so the
    // first thing the shell may see on a tile is a press. A router that never
    // saw `enter` or `motion` must still land the click at the press position.
    let mut tap = PointerRouter::new();
    for kind in [PointerKind::Press(BTN_LEFT), PointerKind::Release(BTN_LEFT)] {
        tap.route(
            controller.ui(),
            PointerEvent {
                surface: "aether-shell-dock",
                local: DOCK_TILE_0,
                placement,
                kind,
            },
        );
    }
    // The first click already started the app, so the tap is a focus action:
    // it must still reach the dock handler but must not start a second process
    // (the 2026-12-05 soak opened 144 duplicate windows).
    let activations = controller
        .log
        .borrow()
        .iter()
        .filter(|line| **line == marker)
        .count();
    assert!(
        activations >= 2,
        "the tap still reached the dock handler ({activations} activations)"
    );
    assert_eq!(
        spawner.calls(),
        vec![expected],
        "a tap on an already-started app focuses it, no duplicate launch (tile = {tile_id})"
    );

    assert_eq!(
        activated,
        dock.first().cloned().unwrap_or_default(),
        "the dock click activated the clicked tile's app (dock = {dock:?})"
    );
    assert_eq!(
        router.current().map(|(surface, _)| surface),
        Some("aether-shell-dock")
    );

    // Hover: moving over a second tile only paints the hover state; it never
    // activates the tile. (The scene's `has-hover` comes from these moves.)
    let tile_1 = (327.0, 32.0);
    let tile_2 = (393.0, 32.0);
    for local in [tile_1, tile_2] {
        let line = router.route(
            controller.ui(),
            PointerEvent {
                surface: "aether-shell-dock",
                local,
                placement,
                kind: PointerKind::Motion,
            },
        );
        assert!(line.contains("state=motion"), "{line}");
    }
    assert_eq!(
        controller.state().active_app,
        activated,
        "hovering never activates a tile"
    );

    // Drag: press on tile 1, move past the 4 px threshold onto tile 2, release.
    // The gesture is a click-and-move, so tile 2 does not activate.
    for (kind, local) in [
        (PointerKind::Press(BTN_LEFT), tile_1),
        (PointerKind::Motion, tile_2),
        (PointerKind::Release(BTN_LEFT), tile_2),
    ] {
        router.route(
            controller.ui(),
            PointerEvent {
                surface: "aether-shell-dock",
                local,
                placement,
                kind,
            },
        );
    }
    assert_eq!(
        controller.state().active_app,
        activated,
        "a drag past the threshold does not activate the release tile"
    );

    // Release-outside, across surfaces: press a tile, release on the menu bar.
    let menubar = plan()
        .into_iter()
        .find(|request| request.name == "menubar")
        .expect("the menu bar is in the plan");
    let menubar_placement = menubar.placement((1920, 1080));
    router.route(
        controller.ui(),
        PointerEvent {
            surface: "aether-shell-dock",
            local: tile_2,
            placement,
            kind: PointerKind::Press(BTN_LEFT),
        },
    );
    router.route(
        controller.ui(),
        PointerEvent {
            surface: "aether-shell-menubar",
            local: (400.0, 14.0),
            placement: menubar_placement,
            kind: PointerKind::Release(BTN_LEFT),
        },
    );
    assert_eq!(
        controller.state().active_app,
        activated,
        "a release over another surface does not activate the pressed tile"
    );

    // The transparent part of the dock surface is not a tile: a click there
    // changes nothing (the surface is wider than the panel).
    let outside = PointerEvent {
        surface: "aether-shell-dock",
        local: (20.0, 32.0),
        placement,
        kind: PointerKind::Press(BTN_LEFT),
    };
    router.route(controller.ui(), outside);
    router.route(
        controller.ui(),
        PointerEvent {
            kind: PointerKind::Release(BTN_LEFT),
            ..outside
        },
    );
    assert_eq!(
        controller.state().active_app,
        activated,
        "a click outside the dock panel does not activate anything"
    );

    // Leaving the surface clears the router's hover state.
    router.route(
        controller.ui(),
        PointerEvent {
            surface: "aether-shell-dock",
            local: (20.0, 32.0),
            placement,
            kind: PointerKind::Leave,
        },
    );
    assert!(router.current().is_none());

    let _ = std::fs::remove_dir_all(root);
}
