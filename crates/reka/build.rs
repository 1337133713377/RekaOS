//! Gives the programs their icon, their version information and their manifest.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/reka.ico")
        .set_manifest_file("assets/reka.manifest")
        .set("ProductName", "Reka")
        .set("FileDescription", "Reka, gestionnaire de fenêtres");
    // They work without, so a missing resource compiler is not worth failing for.
    if let Err(e) = resource.compile() {
        println!("cargo:warning=no icon in the programs: {e}");
    }
}
