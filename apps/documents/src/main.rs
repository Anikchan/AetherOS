//! `kuttu-documents` entry point (P4-T13, DA-AC-05).
//!
//! ```text
//! kuttu-documents --render <dir>    render app-documents.png into <dir>
//! kuttu-documents --info <file>     print block/page/search summary
//! kuttu-documents --help
//! ```

use std::path::PathBuf;

use kuttu_documents::document::{Document, RecentFiles};
use kuttu_documents::{DocumentsApp, DocumentsController};

fn usage() {
    println!(
        "kuttu-documents — Kuttu-OS Documents / PDF viewer (P4-T13)\n\
         \n\
         Usage:\n\
         \x20 kuttu-documents --render <dir>  render app-documents.png into <dir>\n\
         \x20 kuttu-documents --info <file>   parse a file and print its structure\n\
         \x20 kuttu-documents --help          this message"
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let startup =
        kuttu_launcher_registry::handle_launch_arg("kuttu-documents", std::env::args().skip(1));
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
            let ui = DocumentsApp::new()?;
            let recent = RecentFiles::new(
                std::env::temp_dir()
                    .join("kuttu-documents-render")
                    .join("recent.txt"),
            );
            let controller = DocumentsController::with_demo_content(ui, recent);
            let path = dir.join("app-documents.png");
            let frame = kuttu_ui::render::render_png(controller.ui(), 1200, 800, &path)?;
            println!(
                "KUTTU_APP_DOCUMENTS_RENDERED {} -> {} ({}x{})",
                dir.display(),
                path.display(),
                frame.width,
                frame.height
            );

            // Second page shows the code block, quote and divider styling.
            controller.goto_page(1);
            let page_two = dir.join("app-documents-page2.png");
            let frame = kuttu_ui::render::render_png(controller.ui(), 1200, 800, &page_two)?;
            println!(
                "KUTTU_APP_DOCUMENTS_PAGE2_RENDERED {} -> {} ({}x{})",
                dir.display(),
                page_two.display(),
                frame.width,
                frame.height
            );
        }
        Some("--info") => {
            let path = args.get(1).ok_or("--info needs a file path")?;
            let document = Document::open(path)?;
            println!("title: {}", document.title());
            println!("blocks: {}", document.blocks().len());
            println!("pages: {}", document.page_count());
            println!("page-lines: {}", document.lines_per_page());
            println!("zoom: {}%", document.zoom_percent());
            for (index, page) in document.pages().iter().enumerate() {
                println!("page {}: blocks {}..{}", index + 1, page.start, page.end);
            }
            let hits = document.find("the");
            println!("matches for \"the\": {}", hits.len());
        }
        Some("--help") => usage(),
        // A bare path is the Files app handing a document to its viewer.
        Some(path) if !path.starts_with('-') => {
            open_window(Some(std::path::Path::new(path)))?
        }
        // No flags: the shell's launch path. Open the real window on the
        // session's Wayland display and run until it is closed.
        None => open_window(None)?,
        Some(other) => {
            eprintln!("unknown argument: {other}");
            usage();
            std::process::exit(2);
        }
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

    let ui = DocumentsApp::new()?;
    let controller = DocumentsController::with_demo_content(ui, RecentFiles::at_config_dir());
    if let Some(path) = path {
        controller.open_path(path);
    }
    controller.ui().show()?;
    slint::run_event_loop()?;
    Ok(())
}
