//! `kuttu-browser` (P4-T18 core, T18b data, T18a media).
//!
//! Usage:
//!   kuttu-browser --render <dir>        write app-browser.png (headless evidence)
//!   kuttu-browser --media-status        codec/hardware/DRM capability report
//!   kuttu-browser --media-check <url>   classify a media URL and print its plan
//!   kuttu-browser --security-status     security baseline and update channel
//!   kuttu-browser --security-check      the same, and the engine must be installed
//!   kuttu-browser --help

use kuttu_browser::security::{SecurityPolicy, WebEngine};
use kuttu_browser::{media, BrowserApp, BrowserController};
use kuttu_media::MediaCapabilities;

fn usage() {
    println!(
        "kuttu-browser — Kuttu-OS default browser (P4-T18)\n\
         \n\
         \x20 --render <dir>       render the browser window to <dir>/app-browser.png\n\
         \x20 --media-status       print media capabilities (acceleration, codecs, DRM)\n\
         \x20 --media-check <url>  classify a media URL and print its playback plan\n\
         \x20 --security-status    print the security baseline and update channel\n\
         \x20 --security-check     as --security-status, and require the WebKitGTK engine\n\
         \x20 --help               this message"
    );
}

fn media_status() {
    let capabilities = MediaCapabilities::detect();
    println!("KUTTU_BROWSER_MEDIA_OK");
    for line in capabilities.status_lines() {
        println!("{line}");
    }
    println!("streaming=hls,dash");
}

fn media_check(url: &str) -> i32 {
    let capabilities = MediaCapabilities::detect();
    let source = media::classify(url);
    let plan = media::plan_for(url, &capabilities);
    println!(
        "KUTTU_BROWSER_MEDIA_CHECK kind={} playable={} reduced={}",
        source.label(),
        !plan.is_blocked(),
        plan.reduced
    );
    println!("message={}", plan.message);
    if plan.is_blocked() {
        3
    } else {
        0
    }
}

fn security_status(strict: bool) -> i32 {
    let root = SecurityPolicy::default_root();
    let policy = match SecurityPolicy::load(&root) {
        Ok(policy) => policy,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let engine = WebEngine::detect();
    let problems = if strict {
        policy.strict_problems(&engine)
    } else {
        policy.problems(&engine)
    };
    if problems.is_empty() {
        println!("KUTTU_BROWSER_SECURITY_OK");
    } else {
        println!("KUTTU_BROWSER_SECURITY_FAILED");
    }
    for line in policy.status_lines(&engine) {
        println!("{line}");
    }
    if engine.version.is_none() && !strict {
        println!(
            "KUTTU_BROWSER_SECURITY_NOTE: WebKitGTK is not installed on this host (engine adapter only); --security-check runs on the image"
        );
    }
    for problem in &problems {
        println!("KUTTU_BROWSER_SECURITY_PROBLEM: {problem}");
    }
    if problems.is_empty() {
        0
    } else if engine.verdict() == "outdated" {
        4
    } else {
        5
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let startup =
        kuttu_launcher_registry::handle_launch_arg("kuttu-browser", std::env::args().skip(1));
    if let Some(code) = startup.exit {
        std::process::exit(code);
    }
    let args: Vec<String> = startup.rest;
    match args.first().map(String::as_str) {
        Some("--render") => {
            let dir = args
                .get(1)
                .cloned()
                .unwrap_or_else(|| "screenshots".into());
            kuttu_ui::render::init()?;
            let ui = BrowserApp::new()?;
            let controller = BrowserController::with_demo(ui);
            let path = std::path::Path::new(&dir).join("app-browser.png");
            let frame = kuttu_ui::render::render_png(controller.ui(), 1200, 800, &path)?;
            println!(
                "KUTTU_APP_BROWSER_RENDERED {}x{} -> {}",
                frame.width,
                frame.height,
                path.display()
            );
        }
        Some("--media-status") => media_status(),
        Some("--media-check") => match args.get(1) {
            Some(url) => std::process::exit(media_check(url)),
            None => {
                eprintln!("--media-check needs a URL");
                std::process::exit(2);
            }
        },
        Some("--security-status") => std::process::exit(security_status(false)),
        Some("--security-check") => std::process::exit(security_status(true)),
        Some("--help") => usage(),
        // No flags: the shell's launch path. Open the real window on the
        // session's Wayland display and run until it is closed.
        None => open_window()?,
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
/// The page the engine opens first.
///
/// A remote home (the unit ships DuckDuckGo Lite) can keep NetSurf in its
/// loading state before it maps a window; a local page appears immediately so
/// the browser always opens, and the user can type a URL in the address bar.
fn browser_home() -> String {
    let configured = std::env::var("KUTTU_BROWSER_HOME").unwrap_or_default();
    let configured = configured.trim();
    if !configured.is_empty()
        && configured != "https://lite.duckduckgo.com/lite/"
        && configured != "https://duckduckgo.com/"
    {
        return configured.to_string();
    }
    let path = std::env::temp_dir().join("kuttu-browser-welcome.html");
    let html = r#"<!doctype html><html><head><meta charset="utf-8">
<title>Kuttu Browser</title>
<style>
body{font-family:sans-serif;background:#0e1420;color:#f2f4f7;margin:0;padding:48px}
h1{color:#2ec4b6;margin:0 0 12px}
a{color:#f2c14e}
code{color:#9aa4b2}
</style></head><body>
<h1>Kuttu Browser</h1>
<p>The browser is ready. Type a URL in the address bar, or try
<a href="https://lite.duckduckgo.com/lite/">DuckDuckGo Lite</a>.</p>
<p>Local home page: <code>file:///tmp/kuttu-browser-welcome.html</code></p>
</body></html>
"#;
    if std::fs::write(&path, html).is_ok() {
        format!("file://{}", path.display())
    } else {
        "about:blank".to_string()
    }
}

fn open_window() -> Result<(), Box<dyn std::error::Error>> {
    use slint::ComponentHandle;

    // A real engine (NetSurf GTK3, or Cog/WPE) is a standalone Wayland
    // client: when the image provides one, launch it with the home page and
    // let it own the window. The Slint chrome stays the fallback on a host
    // without an engine, and on any spawn error, so a missing package never
    // looks like a dead tile.
    let home = browser_home();
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(configured) = std::env::var("KUTTU_BROWSER_ENGINE") {
        for name in configured.split([',', ' ', ':']) {
            let name = name.trim();
            if !name.is_empty() {
                candidates.push(name.to_string());
            }
        }
    }
    for name in ["netsurf-gtk3", "netsurf-gtk", "netsurf", "cog"] {
        if !candidates.iter().any(|known| known == name) {
            candidates.push(name.to_string());
        }
    }
    for engine in candidates {
        let mut command = std::process::Command::new(&engine);
        // The GTK3 Wayland backend spins on gdk_seat_get_keyboard without a
        // simple input-method module; the simple IM avoids the startup stall
        // that kept NetSurf from mapping its window (2026-12-07).
        command.env("GTK_IM_MODULE", "gtk-im-context-simple");
        // Force the Wayland GDK backend: without it GTK can spend its startup
        // probing an absent X11 display before mapping (2026-12-07).
        command.env("GDK_BACKEND", "wayland");
        // NetSurf's GTK frontend stalls on a missing locale before it maps its
        // window ("Locale not supported by C library"); the image has no locale
        // archive, so run it in the C locale (2026-12-07).
        command.env("LC_ALL", "C");
        command.env("LANG", "C");
        // The shell's stdout/stderr is the journal socket. A GTK warning
        // written there before the first toplevel can block the engine on a
        // busy journal, which is why the browser mapped from an SSH launch but
        // not from the shell (2026-12-07). Detach the engine's stdio.
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if engine == "cog" {
            // WPE's launcher may offer several backends; pick Wayland.
            command.arg("--platform=fdo");
        }
        command.arg(&home);
        match command.spawn() {
            Ok(mut child) => {
                println!("KUTTU_BROWSER_ENGINE: program={engine} state=spawned url={home}");
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            Err(error) => {
                println!(
                    "KUTTU_BROWSER_ENGINE: program={engine} state=error error={error}"
                );
            }
        }
    }
    println!("KUTTU_BROWSER_ENGINE: state=none fallback=chrome");

    let ui = BrowserApp::new()?;
    let controller = BrowserController::with_demo(ui);
    controller.ui().show()?;
    slint::run_event_loop()?;
    Ok(())
}
