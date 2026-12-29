fn main() {
    let is_debug = std::env::var("PROFILE").as_deref() == Ok("debug");
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-light".into()).with_debug_info(is_debug);
    slint_build::compile_with_config("ui/app.slint", config).expect("Failed to compile Slint UI");

    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            println!("cargo:rerun-if-changed=assets/icons/paperfall.ico");
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/icons/paperfall.ico");
            res.compile().expect("Failed to embed Windows icon resource");
        }
    }
}
