//! Runtime window check for Files: a launched app really creates a Wayland toplevel.
//!
//! The harness lives in `apps/window-harness` so every app crate carries its own
//! proof; this test is the Files case (a list view with a thumbnail-ish model).
//! It boots the repo's own compositor headless on a private `XDG_RUNTIME_DIR`,
//! starts `aether-files` with `WAYLAND_DISPLAY` pointed at it and no flags (the
//! shell's `--launch` path), and asserts the compositor observed an xdg-shell
//! toplevel, placed the window inside its output and saw a `wl_shm` commit.
//!
//! Linux only; on macOS the harness prints a `SKIP` line and the test passes.
//!
//! ```text
//! cargo build -p aether-compositor --bin aether-compositor
//! cargo test -p aether-files --test window_wayland -- --nocapture
//! ```

use std::path::Path;

#[test]
fn launched_files_opens_a_toplevel_on_headless_wayland() {
    aether_app_window_harness::verify_app_window(
        "aether-files",
        Path::new(env!("CARGO_BIN_EXE_aether-files")),
    );
}
