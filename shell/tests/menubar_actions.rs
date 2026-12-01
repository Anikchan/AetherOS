//! Menu bar interactions: logo, menu titles, dropdown rows and tray items
//! (2026-12-01 owner report: "top left & top right clicks does nothing").
//!
//! Every click is delivered the way the layer host delivers it: the menu bar,
//! the dropdown and the panels are separate surfaces, so a click arrives in the
//! coordinates of *one* surface and [`PointerRouter`] adds that surface's
//! placement before Slint hit-tests the composed scene. The click positions come
//! from the rendered scene (accessibility geometry), not from hard-coded pixel
//! guesses, so a font change cannot silently move the target out from under the
//! test.
//!
//! The dropdown is the interesting case: the menu bar surface is only 28 px
//! tall, so the panel lives in its own `aether-shell-menu` surface. This test
//! asserts the panel is drawn *inside* that surface's rectangle — the device bug
//! was exactly a dropdown painted outside the surface that gets committed.
//!
//! One test function: the software-renderer platform is process-wide.

use std::path::PathBuf;
use std::rc::Rc;

use i_slint_backend_testing::{ElementHandle, ElementQuery};

use aether_shell::config::SettingsStore;
use aether_shell::host::plan;
use aether_shell::model::{self, Overlay};
use aether_shell::paint::LayerPainter;
use aether_shell::pointer::{PointerEvent, PointerKind, PointerRouter, BTN_LEFT};
use aether_shell::services::{Battery, Services};
use aether_shell::spawn::Spawner;
use aether_shell::wayland;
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

/// Records the argv of every start request, so a menu row that should launch
/// something can be asserted as an outcome instead of a log line.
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

fn temp_config_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "aether-menubar-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

/// Centre of the largest visible element with this accessible label, in window
/// coordinates.
fn target(ui: &ShellRoot, label: &str) -> (f64, f64) {
    let mut candidates: Vec<ElementHandle> = ElementQuery::from_root(ui)
        .match_accessible_label(label)
        .find_all()
        .into_iter()
        .filter(|handle| handle.size().width > 0.0 && handle.size().height > 0.0)
        .collect();
    candidates.sort_by(|a, b| {
        let area = |h: &ElementHandle| h.size().width * h.size().height;
        area(b).partial_cmp(&area(a)).unwrap()
    });
    let handle = candidates
        .first()
        .unwrap_or_else(|| panic!("no visible element labelled {label:?}"));
    let position = handle.absolute_position();
    let size = handle.size();
    (
        position.x as f64 + size.width as f64 / 2.0,
        position.y as f64 + size.height as f64 / 2.0,
    )
}

/// Click a labelled element through the pointer router, as `wl_pointer` would:
/// the event carries the surface it arrived on and that surface's placement, so
/// the router has to translate it into the composed window.
fn click(
    ui: &ShellRoot,
    router: &mut PointerRouter,
    surface: &'static str,
    placement: (i32, i32),
    label: &str,
) {
    let (x, y) = target(ui, label);
    let local = (x - placement.0 as f64, y - placement.1 as f64);
    for kind in [
        PointerKind::Enter,
        PointerKind::Motion,
        PointerKind::Press(BTN_LEFT),
        PointerKind::Release(BTN_LEFT),
    ] {
        router.route(
            ui,
            PointerEvent {
                surface,
                local,
                placement,
                kind,
            },
        );
    }
}

fn logged(controller: &ShellController, line: &str) -> bool {
    controller.log.borrow().iter().any(|entry| entry == line)
}

#[test]
fn the_menu_bar_opens_the_start_menu_dropdowns_and_panels() {
    aether_ui::render::init().expect("software renderer platform");
    let root = temp_config_root();
    let ui = ShellRoot::new().expect("ShellRoot");
    let controller = ShellController::new(
        ui,
        Box::new(QuietServices),
        SettingsStore::new(root.clone()),
    );
    let spawner = RecordingSpawner::default();
    controller.set_spawner(Box::new(spawner.clone()));
    let mut painter =
        LayerPainter::new(controller.ui(), (1920, 1080), 1).expect("layer-host scene");

    let output = (1920, 1080);
    let surface = |name: &str| {
        plan()
            .into_iter()
            .find(|request| request.name == name)
            .unwrap_or_else(|| panic!("{name} is in the host plan"))
    };
    let menubar = surface("menubar");
    let menubar_placement = menubar.placement(output);
    let menu = surface("menu");
    let menu_placement = menu.placement(output);
    let menu_rect = {
        let (x, y) = menu.placement(output);
        let (w, h) = menu.negotiate(output);
        (x, y, w, h)
    };
    let mut router = PointerRouter::new();

    // --- the logo is the start menu, and its search field filters ----------
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "AetherOS menu");
    assert_eq!(
        controller.state().overlay,
        Overlay::Launcher,
        "the logo opens the launcher"
    );
    assert!(logged(&controller, "AETHER_SHELL_START_MENU: action=open"));
    assert!(logged(&controller, "AETHER_SHELL_ACTIVATE: surface=menubar item=start-menu"));
    assert_eq!(controller.ui().get_overlay(), Overlay::Launcher.code());
    // The launcher surface is mapped for as long as the panel is open.
    assert!(wayland::surface_open(
        "launcher",
        controller.state().overlay,
        controller.state().menu_open.is_some()
    ));

    // Typing goes into the start menu's search field and filters the registry.
    for letter in ["c", "a", "l", "c"] {
        assert!(
            controller.handle_key(letter),
            "{letter} is text for the start menu"
        );
    }
    let _ = painter.paint(controller.ui());
    assert_eq!(controller.state().search_query, "calc");
    let results = controller.result_titles();
    assert!(
        results.iter().any(|title| title == "Calculator"),
        "typing filters the registry as you go: {results:?}"
    );
    // Backspace edits the query like a text field.
    assert!(controller.handle_key("backspace"));
    assert_eq!(controller.state().search_query, "cal");
    assert!(controller.handle_key("backspace"));
    assert!(controller.handle_key("backspace"));
    assert!(controller.handle_key("backspace"));
    assert_eq!(controller.state().search_query, "");

    // Enter launches the first result, which is the start menu's whole job.
    for letter in ["c", "a", "l", "c"] {
        controller.handle_key(letter);
    }
    let first = controller.state().search_results[0].clone();
    assert!(controller.handle_key("enter"));
    assert_eq!(controller.state().overlay, Overlay::None, "launching closes it");
    assert_eq!(controller.state().active_app, first.title);
    assert!(!spawner.calls().is_empty(), "the first result was started");
    let spawns_after_launch = spawner.calls().len();

    // --- a menu title opens a dropdown under the bar ----------------------
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "File");
    assert_eq!(
        controller.state().menu_title().as_deref(),
        Some("File"),
        "the File title opens its menu"
    );
    assert!(logged(&controller, "AETHER_SHELL_MENU: menu=File action=open"));
    assert_eq!(controller.ui().get_menu_open(), 1);
    // The dropdown has its own surface, and that surface is mapped only while
    // a menu is open.
    assert!(wayland::menu_open_surface(
        "menu",
        controller.state().menu_open.is_some()
    ));
    assert!(!wayland::panel_open("menu", Overlay::None));

    // The panel is drawn inside the surface that gets committed. This is the
    // bug the owner saw: the rows were painted below a 28 px surface.
    let _ = painter.paint(controller.ui());
    let (row_x, row_y) = target(controller.ui(), "New Window");
    assert!(
        row_x >= menu_rect.0 as f64
            && row_x <= (menu_rect.0 + menu_rect.2) as f64
            && row_y >= menu_rect.1 as f64
            && row_y <= (menu_rect.1 + menu_rect.3) as f64,
        "the New Window row at {row_x},{row_y} must be inside the menu surface \
         {menu_rect:?}"
    );
    // And under the clicked title, not glued to the left edge.
    assert!(
        row_x > 44.0,
        "the panel follows the title that opened it ({row_x})"
    );

    // Pixels: the panel is drawn inside the surface and the rest of the
    // surface strip stays transparent, so nothing is painted outside the
    // buffer that gets committed.
    {
        let (width, _) = painter.size();
        let pixels = painter.pixels();
        let at = |x: i32, y: i32| pixels[y as usize * width as usize + x as usize];
        let inside = at(row_x as i32, row_y as i32);
        assert!(
            inside.alpha > 200,
            "the dropdown row is opaque (alpha {})",
            inside.alpha
        );
        let beside = at(8, row_y as i32);
        assert_eq!(
            beside.alpha, 0,
            "the strip beside the panel is transparent, not a dead band"
        );
    }

    // --- keyboard inside the dropdown -------------------------------------
    let first_row = controller.state().menu_selected;
    assert!(controller.handle_key("down"));
    assert_ne!(controller.state().menu_selected, first_row, "Down moves the highlight");
    assert_eq!(controller.ui().get_menu_selected(), controller.state().menu_selected as i32);
    assert!(controller.handle_key("up"));
    assert_eq!(controller.state().menu_selected, first_row);
    // Escape closes it and says so.
    assert!(controller.handle_key("escape"));
    assert!(controller.state().menu_open.is_none());
    assert!(logged(&controller, "AETHER_SHELL_MENU: menu=File action=close"));

    // --- a row performs its action and always logs ------------------------
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "File");
    assert_eq!(controller.state().menu_title().as_deref(), Some("File"));
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menu",
        menu_placement,
        "New Window",
    );
    assert!(logged(
        &controller,
        "AETHER_SHELL_MENU: menu=File item=New Window action=new-window"
    ));
    assert!(controller.state().menu_open.is_none(), "a row closes the menu");
    assert!(
        spawner.calls().len() > spawns_after_launch,
        "New Window asks the active app to start again"
    );

    // Edit → Copy is app-side, but it must close the menu and log.
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "Edit");
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menu",
        menu_placement,
        "Copy",
    );
    assert!(logged(
        &controller,
        "AETHER_SHELL_MENU: menu=Edit item=Copy action=copy"
    ));
    assert!(controller.state().menu_open.is_none());

    // View → Toggle Fullscreen emits the request the compositor will own.
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "View");
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menu",
        menu_placement,
        "Toggle Fullscreen",
    );
    assert!(logged(
        &controller,
        "AETHER_SHELL_MENU: menu=View item=Toggle Fullscreen action=fullscreen"
    ));

    // Window → Close closes the active app through the same handler the dock
    // and the window controls use.
    let active = controller.state().active_app.clone();
    let active_id = controller
        .state()
        .apps
        .iter()
        .find(|app| app.name == active)
        .map(|app| app.id.clone())
        .expect("the launched app is in the registry");
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "Window");
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menu",
        menu_placement,
        "Close",
    );
    assert!(logged(
        &controller,
        "AETHER_SHELL_MENU: menu=Window item=Close action=close-window"
    ));
    assert!(
        !controller
            .state()
            .apps
            .iter()
            .any(|app| app.id == active_id && app.running),
        "Close Window stops the app"
    );

    // --- a click outside the panel dismisses it ---------------------------
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "Edit");
    assert!(controller.state().menu_open.is_some());
    // Inside the menu surface, far from the panel.
    let dismiss = PointerEvent {
        surface: "aether-shell-menu",
        local: ((menu_rect.2 - 8) as f64, 8.0),
        placement: menu_placement,
        kind: PointerKind::Press(BTN_LEFT),
    };
    router.route(controller.ui(), dismiss);
    router.route(
        controller.ui(),
        PointerEvent {
            kind: PointerKind::Release(BTN_LEFT),
            ..dismiss
        },
    );
    assert!(
        controller.state().menu_open.is_none(),
        "a click beside the panel closes the menu"
    );
    assert!(logged(&controller, "AETHER_SHELL_MENU: menu=Edit action=close"));

    // --- tray items open their panel and log it --------------------------
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "Sound");
    assert_eq!(controller.state().overlay, Overlay::ControlCenter);
    assert!(logged(&controller, "AETHER_SHELL_TRAY: item=sound action=open"));
    // The same item closes the panel it opened (the layer host draws no scrim
    // over the chrome, so the tray stays clickable).
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "Sound");
    assert_eq!(controller.state().overlay, Overlay::None);
    assert!(logged(&controller, "AETHER_SHELL_TRAY: item=sound action=close"));

    // The volume, battery and Wi-Fi items are the same control centre trigger.
    for (label, item) in [
        ("Wi-Fi on", "wifi"),
        ("Battery 84%", "battery"),
        ("Bluetooth on", "bluetooth"),
    ] {
        let _ = painter.paint(controller.ui());
        click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, label);
        assert_eq!(
            controller.state().overlay,
            Overlay::ControlCenter,
            "{label} opens the control centre"
        );
        assert!(logged(
            &controller,
            &format!("AETHER_SHELL_TRAY: item={item} action=open")
        ), "{label} logs the open: {:?}", controller.log.borrow());
        controller.open(Overlay::ControlCenter); // close it again
        assert_eq!(controller.state().overlay, Overlay::None);
    }

    // The clock opens the notification centre, like the bell.
    let clock_label = format!("Clock {}", controller.ui().get_clock());
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        &clock_label,
    );
    assert_eq!(controller.state().overlay, Overlay::Notifications);
    assert!(logged(&controller, "AETHER_SHELL_TRAY: item=clock action=open"));
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        &clock_label,
    );
    assert_eq!(controller.state().overlay, Overlay::None);
    assert!(logged(&controller, "AETHER_SHELL_TRAY: item=clock action=close"));

    // --- no dead chrome: every row is either live or visibly disabled -----
    let menus = model::menus();
    let aether = menus
        .iter()
        .find(|menu| menu.title == "AetherOS")
        .expect("the AetherOS menu");
    // The session power rows run `systemctl` (2026-12-01), so they are live
    // rows, not the disabled placeholders they used to be.
    for label in ["Sleep", "Restart…", "Shut Down…"] {
        let item = aether
            .items
            .iter()
            .find(|item| item.label == label)
            .unwrap_or_else(|| panic!("{label} is in the AetherOS menu"));
        assert!(item.enabled, "{label} runs through systemctl");
        assert!(matches!(
            model::MenuAction::resolve(&item.label),
            model::MenuAction::Sleep
                | model::MenuAction::Restart
                | model::MenuAction::PowerOff
        ));
    }
    // Every enabled row resolves to an action the shell performs or logs.
    for menu in &menus {
        for item in &menu.items {
            if item.enabled && !item.label.is_empty() {
                assert_ne!(
                    model::MenuAction::resolve(&item.label).verb(),
                    "",
                    "{} / {} has an action",
                    menu.title,
                    item.label
                );
            }
        }
    }

    // --- the focus ring still works --------------------------------------
    controller.open(Overlay::None);
    assert!(controller.handle_key("tab"));
    assert!(
        controller.focus().visible,
        "Tab still draws the keyboard ring after the menu work"
    );

    // --- the app name opens the same menu as the logo ---------------------
    // (2026-12-01 owner report: "Clicking on Aetheros name in menu bar does
    // not provide the options like macos.") One code path: `logo-clicked`.
    controller.open(Overlay::None);
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        "AetherOS app name",
    );
    assert_eq!(
        controller.state().overlay,
        Overlay::Launcher,
        "the app name opens the start menu, like the logo"
    );
    assert!(logged(&controller, "AETHER_SHELL_START_MENU: action=open"));
    assert!(logged(
        &controller,
        "AETHER_SHELL_ACTIVATE: surface=menubar item=start-menu"
    ));
    // And the spotlight's first rows are the registry, before any typing.
    assert!(
        controller.result_titles().len() >= 6,
        "the start menu lists apps: {:?}",
        controller.result_titles()
    );

    // --- a click on the wallpaper closes an overlay ----------------------
    // The `aether-shell-background` surface covers the output; a pointer there
    // is a desktop click and must close the panel, exactly like Escape.
    let on_desktop = PointerEvent {
        surface: "aether-shell-background",
        local: (200.0, 400.0),
        placement: (0, 0),
        kind: PointerKind::Press(BTN_LEFT),
    };
    router.route(controller.ui(), on_desktop);
    router.route(
        controller.ui(),
        PointerEvent {
            kind: PointerKind::Release(BTN_LEFT),
            ..on_desktop
        },
    );
    assert_eq!(
        controller.state().overlay,
        Overlay::None,
        "a wallpaper click closes the start menu"
    );
    assert!(logged(
        &controller,
        "AETHER_SHELL_DISMISS: source=desktop closed=overlay=launcher"
    ));

    // The same click closes an open dropdown.
    let _ = painter.paint(controller.ui());
    click(controller.ui(), &mut router, "aether-shell-menubar", menubar_placement, "View");
    assert!(controller.state().menu_open.is_some());
    router.route(controller.ui(), on_desktop);
    router.route(
        controller.ui(),
        PointerEvent {
            kind: PointerKind::Release(BTN_LEFT),
            ..on_desktop
        },
    );
    assert!(
        controller.state().menu_open.is_none(),
        "a wallpaper click closes a dropdown"
    );
    assert!(logged(
        &controller,
        "AETHER_SHELL_DISMISS: source=desktop closed=menu=View"
    ));

    let _ = std::fs::remove_dir_all(root);
}
