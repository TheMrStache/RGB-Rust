fn main() {
    println!("cargo:rerun-if-changed=assets/alienrgb.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    if cfg!(target_os = "windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/alienrgb.ico");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Failed to compile Windows icon resource: {err}");
        }

        // Embed requireAdministrator UAC manifest only in release builds so AWCC WMI
        // fan control works automatically on launch, while `cargo test` stays non-elevated.
        if std::env::var("PROFILE").as_deref() == Ok("release") {
            println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
            println!(
                "cargo:rustc-link-arg-bins=/MANIFESTUAC:level='requireAdministrator' uiAccess='false'"
            );
        }
    }
}
