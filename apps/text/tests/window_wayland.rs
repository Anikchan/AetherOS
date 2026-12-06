//! Runtime window check for KuttuPad: a launched app really creates a Wayland
//! toplevel.
//!
//! The harness lives in `apps/window-harness`; this test is the Text case, so
//! the window backend is proven for the feature set (Files + Text +
//! Calculator), not for one crate. It boots the repo's own compositor headless
//! on a private `XDG_RUNTIME_DIR`, starts `kuttu-text` with `WAYLAND_DISPLAY`
//! pointed at it and no flags (the shell's `--launch` path), and asserts the
//! compositor observed an xdg-shell toplevel, placed the window inside its
//! output and saw a `wl_shm` commit from the editor surface.
//!
//! Linux only; on macOS the harness prints a `SKIP` line and the test passes.
//!
//! ```text
//! cargo build -p kuttu-compositor --bin kuttu-compositor
//! cargo test -p kuttu-text --test window_wayland -- --nocapture
//! ```

use std::path::Path;

#[test]
fn launched_text_opens_a_toplevel_on_headless_wayland() {
    kuttu_app_window_harness::verify_app_window(
        "kuttu-text",
        Path::new(env!("CARGO_BIN_EXE_kuttu-text")),
    );
}
