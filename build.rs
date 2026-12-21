fn main() {
    #[cfg(windows)]
    {
        // Embed Common Controls v6 + PerMonitorV2 DPI awareness manifest on MSVC/GNU Windows targets.
        let manifest = std::path::Path::new("tunevia.manifest");
        if manifest.exists() {
            println!("cargo:rerun-if-changed=tunevia.manifest");
            if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
                println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
                println!(
                    "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
                    manifest.canonicalize().unwrap().display()
                );
            }
        }
    }
}
