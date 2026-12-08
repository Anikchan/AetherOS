//! `kuttu-settings` entry point.
//!
//! ```text
//! kuttu-settings --render docs/2026/12/08/results/screenshots
//! ```
//!
//! Without flags the app is the shell's launch path: the same window the
//! session shows, reading live system and account data.

use std::path::PathBuf;

use kuttu_settings::{SettingsApp, SettingsController};

fn usage() {
    println!(
        "kuttu-settings — Settings: system, users, network, appearance\n\
         \n\
         Usage:\n\
         \x20 kuttu-settings --render <dir>   render to <dir>/app-settings.png\n\
         \x20 kuttu-settings --help           this message"
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let startup =
        kuttu_launcher_registry::handle_launch_arg("kuttu-settings", std::env::args().skip(1));
    if let Some(code) = startup.exit {
        std::process::exit(code);
    }
    let args: Vec<String> = startup.rest;
    match args.first().map(String::as_str) {
        Some("--render") => {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("screenshots"));
            kuttu_ui::render::init()?;
            let ui = SettingsApp::new()?;
            let controller = SettingsController::with_demo(ui);
            let path = dir.join("app-settings.png");
            let frame = kuttu_ui::render::render_png(controller.ui(), 1200, 800, &path)?;
            println!(
                "KUTTU_APP_SETTINGS_RENDERED {}x{} -> {}",
                frame.width,
                frame.height,
                path.display()
            );
        }
        Some("--help") => usage(),
        Some(other) => {
            eprintln!("unknown argument: {other}");
            usage();
            std::process::exit(2);
        }
        // No flags: the shell's launch path. Open the real window on the
        // session's Wayland display and run until it is closed.
        None => open_window()?,
    }
    Ok(())
}

/// Open the real window and run the Slint event loop until it is closed.
///
/// The app binaries opt into Slint's winit backend on Wayland (software
/// renderer → softbuffer → `wl_shm`, no GPU). `--render` never reaches this
/// path: it installs the headless `kuttu-ui` platform first.
fn open_window() -> Result<(), Box<dyn std::error::Error>> {
    use slint::ComponentHandle;

    let ui = SettingsApp::new()?;
    let controller = SettingsController::new(ui);
    controller.ui().show()?;
    slint::run_event_loop()?;
    Ok(())
}
