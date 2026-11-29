//! Layout-dependent keyboard behaviour: the shell translates keys through the
//! configured XKB layout (libxkbcommon), not a built-in `us` table, so Super
//! shortcuts follow the keysym the user actually types.
//!
//! One test per file: the Slint test backend initialises once per process
//! (`keyboard_wire.rs` owns the `us` wire path; this file owns the layouts).

use std::path::PathBuf;

use slint::ComponentHandle;

use aether_shell::config::SettingsStore;
use aether_shell::keys::{self, KeyInput};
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
        "aether-shell-keymap-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn super_shortcuts_follow_the_configured_layout() {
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

        // `us` (the built-in table, independent of the host's own layout): the Q
        // position is `q`, which is not a shell shortcut.
        let us = keys::Keymap::builtin_us();
        let event = keys::dispatch_with(
            &us,
            &controller,
            KeyInput {
                evdev: 16,
                shift: false,
                super_key: true,
            },
            None,
        );
        assert_eq!(event.keysym, Some(0x0071), "us: KEY_Q is 'q'");
        assert_eq!(event.binding.as_deref(), Some("super+q"));
        assert!(!event.handled, "Super+q is not a shell shortcut");
        assert_eq!(controller.state().overlay, Overlay::None);

        // A host without `xkeyboard-config` cannot compile `fr`: say so and pass.
        let Some(fr) = keys::Keymap::from_names("fr", "", keys::KeymapSource::Flag) else {
            println!("skipped: no xkeyboard-config data for 'fr' on this host");
            let _ = std::fs::remove_dir_all(root);
            slint::quit_event_loop().unwrap();
            return;
        };

        // AZERTY: the Q-position key types 'a', so Super + that key opens the
        // overview — the layout-dependent behaviour the built-in table got wrong.
        let event = keys::dispatch_with(
            &fr,
            &controller,
            KeyInput {
                evdev: 16,
                shift: false,
                super_key: true,
            },
            None,
        );
        assert_eq!(event.keysym, Some(0x0061), "fr: KEY_Q is 'a'");
        assert_eq!(event.binding.as_deref(), Some("super+a"));
        assert!(event.handled, "fr: Super+a reaches handle_shortcut");
        assert_eq!(controller.state().overlay, Overlay::Overview);
        assert!(
            event.line().contains("keysym=0x0061 binding=super+a"),
            "the marker reports the layout's keysym: {}",
            event.line()
        );

        // Typing A on the French home row (evdev 30) never reaches the shell.
        let event = keys::dispatch_with(
            &fr,
            &controller,
            KeyInput {
                evdev: 30,
                shift: false,
                super_key: false,
            },
            None,
        );
        assert_eq!(event.keysym, Some(0x0071), "fr: KEY_A is 'q'");
        assert!(!event.handled, "plain typing belongs to the focused app");

        let _ = std::fs::remove_dir_all(root);
        slint::quit_event_loop().unwrap();
    })
    .unwrap();
    slint::run_event_loop().unwrap();
}
