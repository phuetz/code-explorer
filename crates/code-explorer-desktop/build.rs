fn main() {
    if std::env::var_os("CARGO_FEATURE_DESKTOP_APP").is_none() {
        // The library test executable also imports TaskDialogIndirect. Tauri
        // embeds the common-controls v6 manifest only in the application binary.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
            println!("cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'");
        }
        // Tauri copies externalBin even for library tests. Never manufacture a
        // fake executable: only the non-runnable library build omits bundling.
        let mut config: serde_json::Value = std::env::var("TAURI_CONFIG")
            .ok()
            .map(|value| serde_json::from_str(&value).expect("valid TAURI_CONFIG"))
            .unwrap_or_else(|| serde_json::json!({}));
        config["bundle"]["externalBin"] = serde_json::json!([]);
        std::env::set_var("TAURI_CONFIG", config.to_string());
    } else {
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
            // Explain the missing sidecar on desktop-app builds, while letting Tauri
            // keep its normal resource validation and configuration overrides. Never
            // stage a fake executable that could later enter a release bundle.
            println!("cargo:warning=Sidecar CLI absent : {}", sidecar.display());
            println!("cargo:warning=Tests des sources, depuis la racine : cargo test --workspace --exclude code-explorer-desktop --locked --no-fail-fast");
            println!("cargo:warning=Desktop, preparer le vrai sidecar depuis la racine : node crates/code-explorer-desktop/scripts/prepare-sidecar.mjs (SDK graphiques requis)");
        }
    }
    tauri_build::build()
}
