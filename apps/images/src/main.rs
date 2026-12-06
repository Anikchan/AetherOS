//! Kuttu-OS Images binary entry point (P4-T12).
//!
//! `--render <dir>` draws the app surface to `<dir>/app-images.png` with the
//! headless software renderer.

use std::path::PathBuf;

use kuttu_images::ImagesController;

fn usage() {
    println!("kuttu-images — Kuttu-OS Images (P4-T12, DA-AC-04)");
    println!("usage: kuttu-images [--render <dir>] [--help]");
    println!("  --render <dir>  render the window to <dir>/app-images.png");
    println!("  --help          print this message");
}

fn main() {
    let startup =
        kuttu_launcher_registry::handle_launch_arg("kuttu-images", std::env::args().skip(1));
    if let Some(code) = startup.exit {
        std::process::exit(code);
    }
    let mut args = startup.rest.into_iter();
    let mut render_dir: Option<PathBuf> = None;
    let mut open_path: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--render" => match args.next() {
                Some(dir) => render_dir = Some(PathBuf::from(dir)),
                None => {
                    eprintln!("kuttu-images: --render needs a directory");
                    std::process::exit(2);
                }
            },
            "--help" | "-h" => {
                usage();
                return;
            }
            // A bare path is the Files app handing an image to the viewer.
            other if !other.starts_with('-') => open_path = Some(PathBuf::from(other)),
            other => {
                eprintln!("kuttu-images: unknown argument {other}");
                usage();
                std::process::exit(2);
            }
        }
    }

    let Some(dir) = render_dir else {
        // Shell launch path: open the real window on the session's Wayland
        // display (winit + software renderer) and run until it is closed.
        run_window(open_path.as_deref());
        return;
    };

    if let Err(error) = kuttu_ui::render::init() {
        eprintln!("kuttu-images: cannot initialise the renderer: {error}");
        std::process::exit(1);
    }
    let controller = match ImagesController::demo() {
        Ok(controller) => controller,
        Err(error) => {
            eprintln!("kuttu-images: cannot build the demo album: {error}");
            std::process::exit(1);
        }
    };
    let path = dir.join("app-images.png");
    match kuttu_ui::render::render_png(controller.ui(), 1200, 800, &path) {
        Ok(frame) => println!(
            "KUTTU_APP_IMAGES_RENDERED {} ({}x{})",
            path.display(),
            frame.width,
            frame.height
        ),
        Err(error) => {
            eprintln!("kuttu-images: render failed: {error}");
            std::process::exit(1);
        }
    }
}

/// Open the real window and run the Slint event loop until it is closed.
///
/// The app binaries opt into Slint's winit backend on Wayland (software
/// renderer → softbuffer → `wl_shm`, no GPU). `--render` never reaches this
/// path: it installs the headless `kuttu-ui` platform first.
fn run_window(path: Option<&std::path::Path>) {
    if let Err(error) = open_window(path) {
        eprintln!("kuttu-images: cannot open the window: {error}");
        std::process::exit(1);
    }
}

fn open_window(path: Option<&std::path::Path>) -> Result<(), Box<dyn std::error::Error>> {
    use slint::ComponentHandle;

    let controller = ImagesController::demo()?;
    if let Some(path) = path {
        if let Some(parent) = path.parent() {
            controller.open_folder(&parent.to_string_lossy());
            let index = {
                let state = controller.state();
                state.files.iter().position(|file| file == path)
            };
            if let Some(index) = index {
                controller.select_thumb(index as i32);
            }
        }
    }
    controller.ui().show()?;
    slint::run_event_loop()?;
    Ok(())
}
