//! Compiles the Slint UI with the Fluent style (Windows 11 look).

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    if let Err(error) = slint_build::compile_with_config("ui/main-window.slint", config) {
        // A build script reports failure through its exit code; there is no caller to return to.
        eprintln!("Slint UI failed to compile: {error}");
        std::process::exit(1);
    }
}
