fn main() {
    let target = std::env::var("TARGET").expect("Cargo must set TARGET for the desktop build");
    let extension = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    let sidecar = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo must set CARGO_MANIFEST_DIR"),
    )
    .join("binaries")
    .join(format!("code-explorer-{target}{extension}"));
    println!("cargo:rerun-if-changed={}", sidecar.display());
    if !sidecar.is_file() {
        // Explain the source-only workspace failure, but let Tauri keep its
        // normal resource validation and configuration overrides. Never stage
        // a fake executable that could later enter a release bundle.
        println!("cargo:warning=Sidecar CLI absent : {}", sidecar.display());
        println!("cargo:warning=Tests des sources, depuis la racine : cargo test --workspace --exclude code-explorer-desktop --locked --no-fail-fast");
        println!("cargo:warning=Desktop, preparer le vrai sidecar depuis la racine : node crates/code-explorer-desktop/scripts/prepare-sidecar.mjs (SDK graphiques requis)");
    }
    tauri_build::build()
}
