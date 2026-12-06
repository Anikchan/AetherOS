//! `kuttu-text` entry point (P4-T10).
//!
//! The window is rendered headlessly for evidence:
//!
//! ```text
//! kuttu-text --render docs/2026/11/23/results/screenshots
//! ```
//!
//! The interactive host arrives with the compositor's layer-shell work; until
//! then the binary is the reproducible way to inspect the app.

use std::path::PathBuf;

use kuttu_text::{config_root, TextApp, TextController};

fn usage() {
    println!(
        "kuttu-text — KuttuPad (P4-T10)\n\
         \n\
         Usage:\n\
         \x20 kuttu-text --render <dir>   render the window to <dir>/app-text.png\n\
         \x20 kuttu-text --help           this message"
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let startup =
        kuttu_launcher_registry::handle_launch_arg("kuttu-text", std::env::args().skip(1));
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
            let ui = TextApp::new()?;
            let controller = TextController::with_demo(ui, config_root());
            let path = dir.join("app-text.png");
            let frame = kuttu_ui::render::render_png(controller.ui(), 1200, 800, &path)?;
            println!(
                "KUTTU_APP_TEXT_RENDERED {}x{} -> {}",
                frame.width,
                frame.height,
                path.display()
            );
        }
        Some("--help") => usage(),
        // A bare path is the Files app handing a text file to its editor.
        Some(path) if !path.starts_with('-') => {
            open_window(Some(std::path::Path::new(path)))?
        }
        Some(other) => {
            eprintln!("unknown argument: {other}");
            usage();
            std::process::exit(2);
        }
        // No flags: the shell's launch path. Open the real window on the
        // session's Wayland display and run until it is closed.
        None => open_window(None)?,
    }
    Ok(())
}

/// Open the real window and run the Slint event loop until it is closed.
///
/// The app binaries opt into Slint's winit backend on Wayland (software
/// renderer → softbuffer → `wl_shm`, no GPU). `--render` never reaches this
/// path: it installs the headless `kuttu-ui` platform first.
fn open_window(path: Option<&std::path::Path>) -> Result<(), Box<dyn std::error::Error>> {
    use slint::ComponentHandle;

    let ui = TextApp::new()?;
    let controller = TextController::with_demo(ui, config_root());
    if let Some(path) = path {
        controller.open(path);
    }
    controller.ui().show()?;
    slint::run_event_loop()?;
    Ok(())
}
