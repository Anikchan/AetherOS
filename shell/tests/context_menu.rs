//! Owner bug (2026-12-01): "Right click does not work."
//!
//! Boots the real compositor and the real layer-shell host, then injects a
//! right click on the dock and on the desktop. The compositor forwards every
//! button and publishes what the right click hit (`AETHER_COMPOSITOR_CONTEXT`);
//! the shell follows that journal line, maps its own `aether-shell-context`
//! layer surface at the pointer and paints the menu. A following left click on
//! a row must pick it and log `AETHER_SHELL_CONTEXT: target=<...> item=<row>`.
//!
//! The four injected actions are 4 s apart so the shell can create, configure
//! and paint the menu surface between the right click and the row click even
//! when one software-rendered shell iteration takes over a second
//! (`AETHER_COMPOSITOR_INJECT_POINTER_INTERVAL_MS`).
//! Needs no DRM/GPU: the same headless compositor the other handshake tests use.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn compositor_binary() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("AETHER_COMPOSITOR_BIN") {
        let path = PathBuf::from(path);
        return path.exists().then_some(path);
    }
    let shell = PathBuf::from(env!("CARGO_BIN_EXE_aether-shell"));
    let candidate = shell.parent()?.join("aether-compositor");
    candidate.exists().then_some(candidate)
}

fn temp_dir(tag: &str) -> PathBuf {
    // Short on purpose: a unix socket path must stay under SUN_LEN.
    std::env::temp_dir().join(format!("aether-ctx-{tag}-{}", std::process::id()))
}

struct CompositorProcess {
    runtime_dir: PathBuf,
    child: Child,
}

impl CompositorProcess {
    fn start(binary: &PathBuf, pointer: &str) -> CompositorProcess {
        let runtime_dir = temp_dir("run");
        let _ = fs::remove_dir_all(&runtime_dir);
        fs::create_dir_all(&runtime_dir).expect("create runtime dir");
        fs::set_permissions(&runtime_dir, fs::Permissions::from_mode(0o700))
            .expect("chmod runtime dir");
        let log = fs::File::create(runtime_dir.join("compositor.log")).expect("create log");
        let err = fs::File::create(runtime_dir.join("compositor.err")).expect("create stderr");
        let mut child = Command::new(binary)
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env("AETHER_COMPOSITOR_BACKEND", "headless")
            .env("AETHER_COMPOSITOR_GRACE_MS", "60000")
            .env("AETHER_COMPOSITOR_INJECT_POINTER", pointer)
            .env("AETHER_COMPOSITOR_INJECT_POINTER_AFTER", "2")
            .env("AETHER_COMPOSITOR_INJECT_POINTER_INTERVAL_MS", "4000")
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(err))
            .spawn()
            .expect("spawn aether-compositor");
        let socket = runtime_dir.join("wayland-0");
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if socket.exists() {
                return CompositorProcess { runtime_dir, child };
            }
            if let Ok(Some(status)) = child.try_wait() {
                let stderr = fs::read_to_string(runtime_dir.join("compositor.err"))
                    .unwrap_or_default();
                panic!("compositor exited before creating its socket: {status}\n{stderr}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("compositor did not create its socket in time");
    }
}

impl Drop for CompositorProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.runtime_dir);
    }
}

/// The right click lands at the dock tile's centre (861,1048); the two-row
/// panel is 64 px tall, so it is clamped to (861,1016) and row 0 spans
/// y 1020..1048 — (900,1030) picks "Open". The desktop click at (50,600) puts
/// the menu at (50,600); row 1 ("Settings") spans y 632..660, so (60,646)
/// picks it. The 4 s spacing keeps a whole shell repaint between each pair, so
/// the row click is never drained in the same loop iteration as the open.
const CLICKS: &str =
    "x=861,y=1048,button=273|x=900,y=1030,button=1|x=50,y=600,button=273|x=60,y=646,button=1";

#[test]
fn right_click_opens_the_context_menu_and_a_row_click_reports_it() {
    let Some(binary) = compositor_binary() else {
        println!("AETHER_SHELL_CONTEXT_SKIPPED: no aether-compositor binary");
        return;
    };
    let compositor = CompositorProcess::start(&binary, CLICKS);
    let journal_path = compositor.runtime_dir.join("compositor.log");
    let shots = temp_dir("shots");
    let _ = fs::remove_dir_all(&shots);

    let output = Command::new(env!("CARGO_BIN_EXE_aether-shell"))
        .args([
            "--connect",
            "--hold-ms",
            "34000",
            "--frames-out",
            shots.to_str().unwrap(),
            "--journal",
            journal_path.to_str().unwrap(),
        ])
        .env("XDG_RUNTIME_DIR", &compositor.runtime_dir)
        .env("WAYLAND_DISPLAY", "wayland-0")
        .output()
        .expect("run aether-shell --connect");

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let journal = fs::read_to_string(&journal_path).unwrap_or_default();
    if std::env::var_os("AETHER_SHELL_TEST_LOG").is_some() {
        println!("--- aether-shell --connect ---\n{stdout}\n{stderr}");
        println!("--- compositor journal ---\n{journal}");
        println!(
            "--- compositor stderr ---\n{}",
            fs::read_to_string(compositor.runtime_dir.join("compositor.err")).unwrap_or_default()
        );
    }
    assert!(output.status.success(), "the shell host failed:\n{stderr}");

    // The compositor forwarded the right clicks and named what they hit.
    for marker in [
        "AETHER_COMPOSITOR_CONTEXT: target=dock x=861 y=1048",
        "AETHER_COMPOSITOR_CONTEXT: target=desktop x=50 y=600",
    ] {
        assert!(
            journal.contains(marker),
            "the compositor published {marker}:\n{journal}"
        );
    }

    // The shell opened the menu at the pointer and painted it in its own
    // committed layer surface (never the 28 px menu bar).
    assert!(
        stdout.contains("AETHER_SHELL_CONTEXT: target=dock action=open x=861 y=1016 rows=2"),
        "the dock menu opened at the clamped pointer position:\n{stdout}"
    );
    assert!(
        stdout.contains("AETHER_SHELL_CONTEXT: target=desktop action=open x=50 y=600 rows=2"),
        "the desktop menu opened at the pointer:\n{stdout}"
    );
    assert!(
        stdout.contains("AETHER_SHELL_LAYER_FIRST_PAINT: name=context mapped=true buffer=240x240"),
        "the context menu is painted in its own layer surface:\n{stdout}"
    );
    assert!(
        journal.contains("AETHER_COMPOSITOR_LAYER_SURFACE: namespace=aether-shell-context"),
        "the compositor bound the context layer surface:\n{journal}"
    );

    // A left click on a row picks it, with the exact owner-visible marker.
    assert!(
        stdout.contains("AETHER_SHELL_CONTEXT: target=dock item=Open"),
        "the dock menu's Open row was chosen:\n{stdout}"
    );
    assert!(
        stdout.contains("AETHER_SHELL_CONTEXT: target=desktop item=Settings"),
        "the desktop menu's Settings row was chosen:\n{stdout}"
    );
    // The menu closed after the row click.
    assert!(
        stdout.contains("AETHER_SHELL_CONTEXT: target=dock action=dismiss"),
        "the menu dismissed after choosing:\n{stdout}"
    );

    let _ = fs::remove_dir_all(&shots);
}
