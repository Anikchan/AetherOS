//! Kuttu-OS Archive binary entry point (P4-T17).
//!
//! `--render <dir>` draws the app surface to `<dir>/app-archive.png` with the
//! headless software renderer.

use std::path::PathBuf;

use kuttu_archive::ArchiveController;

fn usage() {
    println!("kuttu-archive — Kuttu-OS Archive (P4-T17, DA-AC-08)");
    println!("usage: kuttu-archive [--render <dir>] [--help]");
    println!("  --render <dir>  render the window to <dir>/app-archive.png");
    println!("  --help          print this message");
}

fn main() {
    let startup =
        kuttu_launcher_registry::handle_launch_arg("kuttu-archive", std::env::args().skip(1));
    if let Some(code) = startup.exit {
        std::process::exit(code);
    }
    let mut args = startup.rest.into_iter();
    let mut render_dir: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--render" => match args.next() {
                Some(dir) => render_dir = Some(PathBuf::from(dir)),
                None => {
                    eprintln!("kuttu-archive: --render needs a directory");
                    std::process::exit(2);
                }
            },
            "--help" | "-h" => {
                usage();
                return;
            }
            other => {
                eprintln!("kuttu-archive: unknown argument {other}");
                usage();
                std::process::exit(2);
            }
        }
    }

    let Some(dir) = render_dir else {
        // Shell launch path: open the real window on the session's Wayland
        // display (winit + software renderer) and run until it is closed.
        run_window();
        return;
    };

    if let Err(error) = kuttu_ui::render::init() {
        eprintln!("kuttu-archive: cannot initialise the renderer: {error}");
        std::process::exit(1);
    }
    let controller = match ArchiveController::demo() {
        Ok(controller) => controller,
        Err(error) => {
            eprintln!("kuttu-archive: cannot build the demo archive: {error}");
            std::process::exit(1);
        }
    };
    let path = dir.join("app-archive.png");
    match kuttu_ui::render::render_png(controller.ui(), 1200, 800, &path) {
        Ok(frame) => println!(
            "KUTTU_APP_ARCHIVE_RENDERED {} ({}x{})",
            path.display(),
            frame.width,
            frame.height
        ),
        Err(error) => {
            eprintln!("kuttu-archive: render failed: {error}");
            std::process::exit(1);
        }
    }
}

/// Open the real window and run the Slint event loop until it is closed.
///
/// The app binaries opt into Slint's winit backend on Wayland (software
/// renderer → softbuffer → `wl_shm`, no GPU). `--render` never reaches this
/// path: it installs the headless `kuttu-ui` platform first.
fn run_window() {
    if let Err(error) = open_window() {
        eprintln!("kuttu-archive: cannot open the window: {error}");
        std::process::exit(1);
    }
}

fn open_window() -> Result<(), Box<dyn std::error::Error>> {
    use slint::ComponentHandle;

    let controller = ArchiveController::demo()?;
    controller.ui().show()?;
    slint::run_event_loop()?;
    Ok(())
}
