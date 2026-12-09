//! Puts the app icon and the Windows version info into penssh.exe, so Explorer, the taskbar and
//! shortcuts show penssh's icon and Properties → Details shows who made it. The icons come from
//! `design/penssh-icon-pack/` (copied to `assets/`).

/// Builds the Windows resource.
///
/// @return Ok when it was built, or the error that stopped the build.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return Ok(());
    }

    println!("cargo:rerun-if-changed=assets/penssh.ico");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/penssh.ico")
        .set("ProductName", "penssh")
        .set("FileDescription", "penssh")
        .set("InternalName", "penssh")
        .set("OriginalFilename", "penssh.exe")
        .set("LegalCopyright", "Copyright (c) 2026 trananhmanh89");
    resource.compile()?;
    Ok(())
}
