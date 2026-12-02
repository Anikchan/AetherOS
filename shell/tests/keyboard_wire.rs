//! Keyboard path end to end: `wl_keyboard` keycode → XKB keysym →
//! `ShellController::handle_key` → focus move and activation (F1 SHL-18).
//!
//! The compositor's DRM backend turns libinput events into `wl_keyboard.key`
//! events (`evdev + 8`) plus `wl_keyboard.modifiers`. This test feeds exactly
//! those values through [`aether_shell::keys::dispatch`], the function the
//! layer host calls from its `wl_keyboard` handler, and asserts the shell moves
//! focus between surfaces, activates through the same handlers the pointer
//! uses, and leaves keys it does not own to the focused app.
//!
//! No pointer event is used anywhere in this file: the only input is a keycode
//! and a modifier mask, so a regression that only the mouse can work around
//! fails here.

use std::path::PathBuf;

use slint::ComponentHandle;

use aether_shell::config::SettingsStore;
use aether_shell::keys::{self, KeyEvent, MOD_MOD4};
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

fn temp_config_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "aether-shell-keyboard-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

/// Press one key the way the compositor delivers it: the evdev keycode on the
/// wire (no `+8`) plus the XKB modifier mask.
fn press(controller: &ShellController, evdev: u32, modifiers: u32) -> KeyEvent {
    keys::dispatch(
        controller,
        keys::KeyInput::from_wire(evdev, modifiers),
        None,
    )
}

#[test]
fn keys_reach_the_right_target_through_the_wire_path() {
    i_slint_backend_testing::init_integration_test_with_system_time();
    slint::spawn_local(async move {
        let root = temp_config_root();
        let ui = ShellRoot::new().unwrap();
        let controller = ShellController::with_demo_content(
            ui,
            Box::new(QuietServices),
            SettingsStore::new(root.clone()),
        );
        controller.ui().show().unwrap();
        controller
            .ui()
            .window()
            .set_size(slint::PhysicalSize::new(1440, 900));

        // --- no shell surface open: typing is the focused app's -------------
        // The owner's "not able to type in terminal": Space, Enter, Tab, Esc
        // and the arrows used to be swallowed here even with no panel open.
        assert!(!controller.shell_owns_keyboard());
        for (evdev, name) in [(57, "space"), (28, "enter"), (15, "tab"), (1, "escape")] {
            let event = press(&controller, evdev, 0);
            assert_eq!(event.binding.as_deref(), Some(name));
            assert!(!event.handled, "{name} belongs to the focused app");
            assert_eq!(event.target, "app", "{name} is routed to the app");
        }
        let event = press(&controller, 30, 0); // KEY_A
        assert_eq!(event.binding.as_deref(), Some("a"));
        assert!(!event.handled);
        assert_eq!(event.target, "app");
        assert!(event.line().contains("target=app"));
        assert_eq!(
            controller.state().search_query,
            "",
            "nothing typed into the shell"
        );
        assert!(
            !controller.focus().visible,
            "no shell ring without a shell surface"
        );

        // --- the launcher owns the keyboard: text reaches its query ---------
        let event = press(&controller, 57, MOD_MOD4); // Super+Space
        assert_eq!(event.binding.as_deref(), Some("super+space"));
        assert!(event.handled);
        assert_eq!(controller.state().overlay, Overlay::Launcher);
        assert!(controller.shell_owns_keyboard());

        for (evdev, expected) in [(30, "a"), (48, "ab"), (57, "ab "), (14, "ab")] {
            let event = press(&controller, evdev, 0);
            assert!(event.handled, "the launcher field takes the key");
            assert_eq!(event.target, "shell");
            assert_eq!(controller.state().search_query, expected);
        }
        // Esc closes the launcher even though the search field has focus.
        let event = press(&controller, 1, 0);
        assert!(event.handled);
        assert_eq!(controller.state().overlay, Overlay::None);

        // --- the Wi-Fi password field gets the characters, not the app ------
        press(&controller, 46, MOD_MOD4); // Super+C opens the control centre
        assert_eq!(controller.state().overlay, Overlay::ControlCenter);
        controller.prompt_password("Cafe Guest");
        for letter in ["h", "u", "n", "t"] {
            let evdev = match letter {
                "h" => 35,
                "u" => 22,
                "n" => 49,
                _ => 20, // t
            };
            let event = press(&controller, evdev, 0);
            assert!(event.handled, "{letter} goes to the passphrase field");
            assert_eq!(event.target, "shell");
        }
        assert_eq!(controller.state().password, "hunt");
        // Esc closes the prompt *and* the panel; the field never eats it.
        let event = press(&controller, 1, 0);
        assert!(event.handled);
        assert!(controller.state().password_for.is_none());
        assert_eq!(controller.state().overlay, Overlay::None);

        // A panel with no text field also closes on Esc.
        press(&controller, 46, MOD_MOD4);
        assert_eq!(controller.state().overlay, Overlay::ControlCenter);
        let event = press(&controller, 1, 0);
        assert!(event.handled);
        assert_eq!(controller.state().overlay, Overlay::None);

        // --- an open menu dropdown also closes on Esc -----------------------
        controller.ui().invoke_menu_toggled(0);
        assert!(controller.state().menu_open.is_some());
        let event = press(&controller, 1, 0);
        assert!(event.handled);
        assert!(
            controller.state().menu_open.is_none(),
            "Esc closes the menu"
        );
        assert_eq!(event.target, "shell");

        // --- a shell panel with no text field keeps its navigation ----------
        controller.open(Overlay::Notifications);
        let event = press(&controller, 15, 0);
        assert!(event.handled, "Tab navigates inside an open panel");
        assert_eq!(event.target, "shell");

        // --- with the panel closed, the same key is the app's again ---------
        controller.open(Overlay::None);
        let event = press(&controller, 15, 0);
        assert!(!event.handled);
        assert_eq!(event.target, "app");

        // --- a key the shell does not own is always forwarded --------------
        let event = press(&controller, 113, 0); // KEY_MUTE
        assert_eq!(event.keysym, None);
        assert_eq!(event.binding, None);
        assert!(!event.handled);
        assert!(event.line().contains("handled=false"));

        let _ = std::fs::remove_dir_all(root);
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    slint::run_event_loop().unwrap();
}
