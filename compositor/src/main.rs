//! Kuttu-OS compositor entry point (P3-T01).

use kuttu_compositor::run;

fn main() {
    if let Err(err) = run() {
        eprintln!("kuttu-compositor: FATAL: {err}");
        std::process::exit(1);
    }
}
