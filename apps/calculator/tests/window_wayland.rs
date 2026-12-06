//! Runtime window check for Calculator: a launched app really creates a Wayland
//! toplevel.
//!
//! The harness lives in `apps/window-harness`; this test is the Calculator case
//! — a compact fixed-size window with a keypad, the most different surface
//! shape among the default apps. It boots the repo's own compositor headless on
//! a private `XDG_RUNTIME_DIR`, starts `kuttu-calculator` with
//! `WAYLAND_DISPLAY` pointed at it and no flags (the shell's `--launch` path),
//! and asserts the compositor observed an xdg-shell toplevel, placed the window
//! inside its output and saw a `wl_shm` commit.
//!
//! Linux only; on macOS the harness prints a `SKIP` line and the test passes.
//!
//! ```text
//! cargo build -p kuttu-compositor --bin kuttu-compositor
//! cargo test -p kuttu-calculator --test window_wayland -- --nocapture
//! ```

use std::path::Path;

#[test]
fn launched_calculator_opens_a_toplevel_on_headless_wayland() {
    kuttu_app_window_harness::verify_app_window(
        "kuttu-calculator",
        Path::new(env!("CARGO_BIN_EXE_kuttu-calculator")),
    );
}
