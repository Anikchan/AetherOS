//! Control centre: Wi-Fi network list, Bluetooth device list, the brightness
//! slider and the spotlight's empty-query app list (2026-12-01 owner reports).
//!
//! Every click is delivered the way the layer host delivers it — through
//! [`PointerRouter`], in the local coordinates of the surface that received it —
//! so the panel geometry, the row hit tests and the surface placements are the
//! ones the device uses. The kernel-facing seams are faked with the documented
//! environment overrides (`AETHER_SHELL_BACKLIGHT_ROOT`, `AETHER_SHELL_WIFI_*`,
//! `AETHER_SHELL_BT_DEVICES_FILE`), so the test never touches a radio.
//!
//! One test function: the software-renderer platform and the environment
//! variables are process-wide.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{ElementHandle, ElementQuery};

use aether_shell::config::SettingsStore;
use aether_shell::host::plan;
use aether_shell::model::{NetworkPanel, Overlay};
use aether_shell::paint::LayerPainter;
use aether_shell::pointer::{PointerEvent, PointerKind, PointerRouter, BTN_LEFT};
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

const SCAN: &str = "\
BSS 04:a1:51:12:34:56 (on wlan0)
\tfreq: 5180
\tsignal: -52.00 dBm
\tSSID: Home-5G
\tRSN:\t * Version: 1
BSS 04:a1:51:12:34:58 (on wlan0)
\tsignal: -88.00 dBm
\tSSID: Cafe Guest
\tRSN:\t * Version: 1
BSS 04:a1:51:12:34:59 (on wlan0)
\tsignal: -40.00 dBm
\tSSID: Open Lobby
\tcapability: ESS ShortSlotTime (0x0401)
";

const DEVICES: &str = "\
Device 00:11:22:33:44:55 WH-1000XM4
Device AA:BB:CC:DD:EE:FF Aether Mouse
";

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aether-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A fake `/sys/class/backlight` with one device, `current` of `max`.
fn fake_backlight(root: &Path, current: u32) -> PathBuf {
    let device = root.join("intel_backlight");
    std::fs::create_dir_all(&device).unwrap();
    std::fs::write(device.join("max_brightness"), "1000\n").unwrap();
    std::fs::write(device.join("brightness"), format!("{current}\n")).unwrap();
    root.to_path_buf()
}

fn brightness_raw(root: &Path) -> u32 {
    std::fs::read_to_string(root.join("intel_backlight").join("brightness"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

/// Centre of the largest visible element with this accessible label.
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

fn click_window(
    ui: &ShellRoot,
    router: &mut PointerRouter,
    surface: &'static str,
    placement: (i32, i32),
    (x, y): (f64, f64),
) {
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

fn click(
    ui: &ShellRoot,
    router: &mut PointerRouter,
    surface: &'static str,
    placement: (i32, i32),
    label: &str,
) {
    click_window(ui, router, surface, placement, target(ui, label));
}

fn logged(controller: &ShellController, prefix: &str) -> bool {
    controller
        .log
        .borrow()
        .iter()
        .any(|entry| entry.starts_with(prefix))
}

fn noted(controller: &ShellController, needle: &str) -> bool {
    controller
        .log
        .borrow()
        .iter()
        .any(|entry| entry.contains(needle))
}

fn last_marker(controller: &ShellController, prefix: &str) -> String {
    controller
        .log
        .borrow()
        .iter()
        .rev()
        .find(|entry| entry.starts_with(prefix))
        .cloned()
        .unwrap_or_default()
}

/// Network scans and pair attempts now run on a worker; pump the controller's
/// polling exactly like the host's one-second tick until they land.
fn pump(controller: &ShellController) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !controller.network_idle() && Instant::now() < deadline {
        controller.poll_network();
        std::thread::sleep(Duration::from_millis(10));
    }
    controller.poll_network();
    assert!(
        controller.network_idle(),
        "background network work did not finish within 5 s"
    );
}

#[test]
fn the_control_centre_lists_networks_and_moves_the_panel_backlight() {
    aether_ui::render::init().expect("software renderer platform");

    let root = temp_dir("control-center-config");
    let backlight_root = fake_backlight(&temp_dir("control-center-sysfs"), 500);
    std::fs::write(root.join("scan.txt"), SCAN).unwrap();
    std::fs::write(root.join("devices.txt"), DEVICES).unwrap();
    std::fs::write(root.join("link.txt"), "Not connected.\n").unwrap();

    // Kernel seams: the sysfs backlight, a static `iw scan`, a disconnected
    // `iw link`, a static `bluetoothctl devices`.
    std::env::set_var("AETHER_SHELL_BACKLIGHT_ROOT", &backlight_root);
    std::env::set_var("AETHER_SHELL_WIFI_IFACE", "wlan0");
    std::env::set_var("AETHER_SHELL_WIFI_SCAN_FILE", root.join("scan.txt"));
    std::env::set_var("AETHER_SHELL_WIFI_LINK_FILE", root.join("link.txt"));
    std::env::set_var("AETHER_SHELL_BT_DEVICES_FILE", root.join("devices.txt"));
    // No supplicant first: the panel must list networks and say it cannot join.
    std::env::set_var("AETHER_SHELL_WIFI_BACKEND", "none");

    let ui = ShellRoot::new().expect("ShellRoot");
    let controller = ShellController::new(
        ui,
        Box::new(QuietServices),
        SettingsStore::new(root.clone()),
    );
    let mut painter =
        LayerPainter::new(controller.ui(), (1920, 1080), 1).expect("layer-host scene");
    let output = (1920, 1080);
    let surface = |name: &str| {
        plan()
            .into_iter()
            .find(|request| request.name == name)
            .unwrap_or_else(|| panic!("{name} is in the host plan"))
    };
    let menubar_placement = surface("menubar").placement(output);
    let panel = surface("control-center");
    let panel_placement = panel.placement(output);
    let mut router = PointerRouter::new();

    // --- brightness starts at the panel's real level -----------------------
    // The slider reflects /sys/class/backlight at open, not the last persisted
    // value (the owner's "slider does not work").
    assert!(controller.state().brightness_available);
    assert!(
        (controller.state().brightness - 0.5).abs() < 0.01,
        "the slider starts at the sysfs value: {}",
        controller.state().brightness
    );
    assert!(logged(&controller, "AETHER_SHELL_BRIGHTNESS: value=50 raw=500/1000"));

    // Open the control centre from the tray, then drag the slider to 25 %.
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        "Battery 84%",
    );
    assert_eq!(controller.state().overlay, Overlay::ControlCenter);
    let _ = painter.paint(controller.ui());
    {
        // The slider's own rectangle, so the click lands at a known fraction.
        let handle = ElementQuery::from_root(controller.ui())
            .match_accessible_label("Brightness")
            .find_all()
            .into_iter()
            .find(|handle| handle.size().width > 100.0)
            .expect("the brightness slider");
        let position = handle.absolute_position();
        let size = handle.size();
        let x = position.x as f64 + size.width as f64 * 0.25;
        let y = position.y as f64 + size.height as f64 / 2.0;
        click_window(
            controller.ui(),
            &mut router,
            "aether-shell-control-center",
            panel_placement,
            (x, y),
        );
    }
    let raw = brightness_raw(&backlight_root);
    assert!(
        (raw as i64 - 250).abs() <= 40,
        "the slider wrote the sysfs value ({raw}/1000)"
    );
    assert!(
        (controller.state().brightness - raw as f32 / 1000.0).abs() < 0.01,
        "the slider now shows what the panel got: {}",
        controller.state().brightness
    );
    assert!(logged(&controller, "AETHER_SHELL_BRIGHTNESS: value=25 raw=250/1000"));

    // A missing node is reported, and the slider is disabled, not fake-live.
    std::env::set_var("AETHER_SHELL_BACKLIGHT_ROOT", temp_dir("control-center-nosysfs"));
    controller.open(Overlay::None);
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        "Battery 84%",
    );
    assert_eq!(controller.state().overlay, Overlay::ControlCenter);
    assert!(
        !controller.state().brightness_available,
        "no backlight node: the slider is disabled"
    );
    assert!(noted(&controller, "result=no-backlight"));
    std::env::set_var("AETHER_SHELL_BACKLIGHT_ROOT", &backlight_root);

    // --- the Wi-Fi tray item opens the panel with a network list ----------
    controller.open(Overlay::None);
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        "Wi-Fi on",
    );
    assert_eq!(controller.state().overlay, Overlay::ControlCenter);
    assert_eq!(controller.state().network_panel, NetworkPanel::Wifi);
    pump(&controller);
    assert_eq!(
        controller.state().wifi_networks.len(),
        3,
        "every SSID from the scan is listed: {:?}",
        controller.state().wifi_networks
    );
    assert!(logged(&controller, "AETHER_SHELL_NET: action=scan section=wifi networks=3"));
    assert_eq!(controller.state().wifi_state, "Disconnected");
    let _ = painter.paint(controller.ui());
    // The rows are drawn inside the panel surface that gets committed.
    let (row_x, row_y) = target(controller.ui(), "Home-5G");
    let (panel_x, panel_y) = panel_placement;
    let (panel_w, panel_h) = panel.negotiate(output);
    assert!(
        row_x >= panel_x as f64
            && row_x <= (panel_x + panel_w) as f64
            && row_y >= panel_y as f64
            && row_y <= (panel_y + panel_h) as f64,
        "the SSID row at {row_x},{row_y} is inside the control centre surface"
    );
    let inner = {
        let (width, _) = painter.size();
        painter.pixels()[(row_y as usize) * width as usize + row_x as usize]
    };
    assert!(inner.alpha > 0, "the panel is painted where the rows are");

    // No supplicant: clicking an open SSID logs the connect attempt and says
    // honestly that the image cannot join.
    click(
        controller.ui(),
        &mut router,
        "aether-shell-control-center",
        panel_placement,
        "Open Lobby",
    );
    assert!(logged(
        &controller,
        "AETHER_SHELL_NET: ssid=Open Lobby action=connect backend=none password=0 result=unavailable"
    ));

    // With a supplicant, a secured SSID asks for the passphrase instead of
    // silently failing.
    std::env::set_var("AETHER_SHELL_WIFI_BACKEND", "wpa_supplicant");
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-control-center",
        panel_placement,
        "Cafe Guest",
    );
    assert!(logged(&controller, "AETHER_SHELL_NET: ssid=Cafe Guest action=password"));
    assert_eq!(
        controller.state().password_for.as_deref(),
        Some("Cafe Guest")
    );
    let _ = painter.paint(controller.ui());
    assert!(
        target(controller.ui(), "Password for Cafe Guest").0 > 0.0,
        "the passphrase field is on screen"
    );
    for letter in ["h", "u", "n", "t"] {
        assert!(controller.handle_key(letter), "{letter} goes to the field");
    }
    assert_eq!(controller.state().password, "hunt");
    // Backspace edits it like a text field.
    assert!(controller.handle_key("backspace"));
    assert_eq!(controller.state().password, "hun");
    assert!(controller.handle_key("enter"));
    assert!(logged(
        &controller,
        "AETHER_SHELL_NET: ssid=Cafe Guest action=connect backend=wpa_supplicant password=1"
    ));
    assert!(controller.state().password_for.is_none(), "the prompt closes");
    pump(&controller);
    // The passphrase is never in a marker.
    assert!(
        !controller
            .log
            .borrow()
            .iter()
            .any(|entry| entry.contains("hun")),
        "the passphrase never reaches the log: {:?}",
        controller.log.borrow()
    );

    // Refresh re-reads the scan on demand.
    let _ = painter.paint(controller.ui());
    let scans = controller
        .log
        .borrow()
        .iter()
        .filter(|entry| entry.starts_with("AETHER_SHELL_NET: action=scan"))
        .count();
    click(
        controller.ui(),
        &mut router,
        "aether-shell-control-center",
        panel_placement,
        "Scan for networks",
    );
    assert_eq!(
        controller
            .log
            .borrow()
            .iter()
            .filter(|entry| entry.starts_with("AETHER_SHELL_NET: action=scan"))
            .count(),
        scans + 1,
        "the refresh action rescans"
    );
    pump(&controller);

    // --- Bluetooth: same shape, discovered devices listed ----------------
    controller.open(Overlay::None);
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        "Bluetooth on",
    );
    assert_eq!(controller.state().overlay, Overlay::ControlCenter);
    assert_eq!(controller.state().network_panel, NetworkPanel::Bluetooth);
    pump(&controller);
    assert_eq!(controller.state().bt_devices.len(), 2);
    assert!(logged(&controller, "AETHER_SHELL_BT: action=list devices=2"));
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-control-center",
        panel_placement,
        "WH-1000XM4",
    );
    pump(&controller);
    // No BlueZ on the test host: the pair attempt is reported, not pretended.
    assert!(
        last_marker(&controller, "AETHER_SHELL_BT: device=00:11:22:33:44:55 action=pair")
            .contains("result=failed"),
        "the pair attempt reports the missing backend: {:?}",
        controller.log.borrow()
    );
    // A machine with no backend at all says so in the panel.
    std::env::remove_var("AETHER_SHELL_BT_DEVICES_FILE");
    controller.open(Overlay::None);
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        "Bluetooth on",
    );
    pump(&controller);
    assert!(
        controller.state().network_note.contains("No Bluetooth backend"),
        "no backend is stated honestly: {:?}",
        controller.state().network_note
    );
    std::env::set_var("AETHER_SHELL_BT_DEVICES_FILE", root.join("devices.txt"));

    // --- spotlight lists the registry with an empty query ----------------
    controller.open(Overlay::None);
    let _ = painter.paint(controller.ui());
    click(
        controller.ui(),
        &mut router,
        "aether-shell-menubar",
        menubar_placement,
        "AetherOS menu",
    );
    assert_eq!(controller.state().overlay, Overlay::Launcher);
    let titles = controller.result_titles();
    assert!(
        titles.len() >= 6,
        "the launcher shows at least six apps before typing: {titles:?}"
    );
    assert_eq!(controller.state().search_query, "");
    // They are real rows in the launcher surface, not an empty panel.
    let _ = painter.paint(controller.ui());
    let launcher_placement = surface("launcher").placement(output);
    let (first_x, first_y) = target(controller.ui(), &titles[0]);
    let (lw, lh) = {
        let (x, y) = launcher_placement;
        (x + surface("launcher").negotiate(output).0, y + surface("launcher").negotiate(output).1)
    };
    assert!(
        first_x >= launcher_placement.0 as f64
            && first_x <= lw as f64
            && first_y >= launcher_placement.1 as f64
            && first_y <= lh as f64,
        "the first app row is inside the launcher surface"
    );
    // Filtering still works, and clearing the query restores the list.
    for letter in ["c", "a", "l"] {
        controller.handle_key(letter);
    }
    assert!(
        controller
            .result_titles()
            .iter()
            .any(|title| title == "Calculator"),
        "typing filters: {:?}",
        controller.result_titles()
    );
    for _ in 0..3 {
        controller.handle_key("backspace");
    }
    assert!(controller.result_titles().len() >= 6, "clearing restores the apps");

    // --- a click on the desktop closes it --------------------------------
    // The `aether-shell-background` surface covers the output; a click at a
    // wallpaper point (far from every panel) is what the device delivers.
    let desktop = (200.0, 400.0);
    click_window(
        controller.ui(),
        &mut router,
        "aether-shell-background",
        (0, 0),
        desktop,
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

    std::env::remove_var("AETHER_SHELL_BACKLIGHT_ROOT");
    std::env::remove_var("AETHER_SHELL_WIFI_IFACE");
    std::env::remove_var("AETHER_SHELL_WIFI_SCAN_FILE");
    std::env::remove_var("AETHER_SHELL_WIFI_LINK_FILE");
    std::env::remove_var("AETHER_SHELL_BT_DEVICES_FILE");
    std::env::remove_var("AETHER_SHELL_WIFI_BACKEND");
    let _ = std::fs::remove_dir_all(root);
}
