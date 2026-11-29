//! Overlay focus return (F1 SHL-18): opening Settings, overview or lock takes
//! the keyboard (`exclusive` layer surface); closing it gives the ring back to
//! the surface it came from and logs `AETHER_SHELL_FOCUS_RETURN: to=<surface>`.
//!
//! The compositor owns the seat. This test covers the shell's half — the
//! `kbdnav` focus bookkeeping and the marker — through the real controller, so
//! the same path the host runs is the one asserted here.
//!
//! One test function: the software-renderer platform is process-wide.

use std::path::PathBuf;

use aether_shell::auth::{AuthOutcome, Authenticator};
use aether_shell::config::SettingsStore;
use aether_shell::kbdnav::Surface;
use aether_shell::model::Overlay;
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

/// The prototype credential is not part of this test: the lock screen path is
/// about focus bookkeeping, so every attempt succeeds.
struct AllowAll;

impl Authenticator for AllowAll {
    fn name(&self) -> &'static str {
        "test-allow-all"
    }

    fn authenticate(&self, _user: &str, _password: &str) -> AuthOutcome {
        AuthOutcome::Allowed
    }
}

fn temp_config_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "aether-focus-return-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn focus_return_lines(controller: &ShellController) -> Vec<String> {
    controller
        .log
        .borrow()
        .iter()
        .filter(|line| line.starts_with("AETHER_SHELL_FOCUS_RETURN: "))
        .cloned()
        .collect()
}

#[test]
fn closing_an_exclusive_overlay_returns_the_keyboard_focus() {
    aether_ui::render::init().expect("software renderer platform");
    let root = temp_config_root();
    let ui = ShellRoot::new().expect("ShellRoot");
    let controller = ShellController::new(
        ui,
        Box::new(QuietServices),
        SettingsStore::new(root.clone()),
    );
    controller.set_authenticator(Box::new(AllowAll));

    // Park the ring on the dock by keyboard (Tab) so the return has somewhere
    // meaningful to go.
    assert!(controller.handle_key("tab"));
    assert_eq!(controller.focus().surface, Surface::Dock);
    let dock_index = controller.focus().index;

    // --- Settings (exclusive) → close returns to the dock -------------------
    controller.open(Overlay::Settings);
    assert_eq!(controller.state().overlay, Overlay::Settings);
    assert_eq!(
        controller.focus().surface,
        Surface::Menubar,
        "Settings is not a navigable surface, so the ring parks on the menu bar"
    );
    assert!(
        focus_return_lines(&controller).is_empty(),
        "taking the keyboard logs no return yet"
    );

    controller.open(Overlay::None);
    assert_eq!(controller.state().overlay, Overlay::None);
    let focus = controller.focus();
    assert_eq!(focus.surface, Surface::Dock, "the ring goes back to the dock");
    assert_eq!(focus.index, dock_index, "and to the same dock item");
    assert_eq!(
        focus_return_lines(&controller),
        vec!["AETHER_SHELL_FOCUS_RETURN: to=dock".to_string()]
    );
    // The scene received the restored ring, not just the Rust model.
    assert_eq!(
        controller.ui().get_focus_surface(),
        Surface::Dock.code()
    );

    // --- an overlay opened from a panel returns to that panel ---------------
    controller.open(Overlay::Notifications);
    assert_eq!(controller.focus().surface, Surface::Notifications);
    controller.open(Overlay::Settings);
    assert_eq!(controller.focus().surface, Surface::Menubar);
    controller.open(Overlay::None);
    assert_eq!(
        controller.focus().surface,
        Surface::Notifications,
        "closing Settings returns to the surface it was opened from"
    );
    assert_eq!(
        focus_return_lines(&controller).last().unwrap(),
        "AETHER_SHELL_FOCUS_RETURN: to=notifications"
    );

    // --- overview is exclusive too ------------------------------------------
    controller.handle_key("tab"); // Notifications -> Menubar
    controller.handle_key("tab"); // Menubar -> Dock
    assert_eq!(controller.focus().surface, Surface::Dock);
    controller.open(Overlay::Overview);
    assert_eq!(controller.state().overlay, Overlay::Overview);
    controller.open(Overlay::None);
    assert_eq!(controller.focus().surface, Surface::Dock);
    assert_eq!(
        focus_return_lines(&controller).last().unwrap(),
        "AETHER_SHELL_FOCUS_RETURN: to=dock"
    );

    // --- the lock screen returns focus only after a successful unlock -------
    controller.handle_key("tab"); // Dock -> Launcher (empty, skipped) or next
    let before_lock = controller.focus().surface;
    controller.open(Overlay::Lock);
    assert_eq!(controller.state().overlay, Overlay::Lock);
    controller.submit_password("anything");
    assert_eq!(controller.state().overlay, Overlay::None);
    assert_eq!(
        controller.focus().surface,
        before_lock,
        "unlocking puts the ring back where the lock took it"
    );
    assert_eq!(
        focus_return_lines(&controller).last().unwrap(),
        &format!("AETHER_SHELL_FOCUS_RETURN: to={}", before_lock.as_str())
    );

    // --- no remembered surface: the marker says none ------------------------
    controller.settings_category(aether_shell::config::Category::Display);
    assert_eq!(controller.state().overlay, Overlay::Settings);
    controller.open(Overlay::None);
    assert_eq!(
        focus_return_lines(&controller).last().unwrap(),
        "AETHER_SHELL_FOCUS_RETURN: to=none",
        "an overlay opened without focus to return to falls back to the menu bar"
    );
    assert_eq!(controller.focus().surface, Surface::Menubar);

    let _ = std::fs::remove_dir_all(root);
}
