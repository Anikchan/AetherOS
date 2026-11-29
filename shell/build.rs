use std::path::Path;

fn main() {
    link_xkbcommon();
    let config = slint_build::CompilerConfiguration::new().with_debug_info(true);
    slint_build::compile_with_config("ui/surfaces.slint", config)
        .expect("AetherOS shell surfaces compile");
}

/// libxkbcommon is a system library (the Rust bindings carry
/// `#[link(name = "xkbcommon")]`). Linux finds it in `/usr/lib` with no help and
/// the image ships it; the Homebrew prefix on the macOS dev host is *not* in the
/// linker's default search path, so pass it explicitly. `cargo check` never
/// links, so only build/test runs need the library present.
fn link_xkbcommon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    for prefix in ["/opt/homebrew/lib", "/usr/local/lib"] {
        if Path::new(prefix).join("libxkbcommon.dylib").exists() {
            println!("cargo:rustc-link-search=native={prefix}");
            return;
        }
    }
    println!(
        "cargo:warning=libxkbcommon not found in /opt/homebrew/lib or /usr/local/lib; \
         install it (`brew install libxkbcommon`) before linking the shell"
    );
}
