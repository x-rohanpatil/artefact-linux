fn main() {
    let is_debug = std::env::var("PROFILE").as_deref() == Ok("debug");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-light".into())
        .with_debug_info(is_debug);
    slint_build::compile_with_config("ui/app.slint", config)
        .expect("Failed to compile Slint UI");
}
