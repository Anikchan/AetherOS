fn main() {
    // Debug info keeps element ids in the generated item tree, which is what
    // the headless element-query tests in `kuttu-ui` and every app use.
    let config = slint_build::CompilerConfiguration::new().with_debug_info(true);
    slint_build::compile_with_config("design.slint", config)
        .expect("compile the kuttu-ui design system");
}
