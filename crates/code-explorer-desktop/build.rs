fn main() {
    if std::env::var_os("CARGO_FEATURE_DESKTOP_APP").is_none() {
        // Tauri copies externalBin even for library tests. Never manufacture a
        // fake executable: only the non-runnable library build omits bundling.
        let mut config: serde_json::Value = std::env::var("TAURI_CONFIG")
            .ok()
            .map(|value| serde_json::from_str(&value).expect("valid TAURI_CONFIG"))
            .unwrap_or_else(|| serde_json::json!({}));
        config["bundle"]["externalBin"] = serde_json::json!([]);
        std::env::set_var("TAURI_CONFIG", config.to_string());
    }
    tauri_build::build()
}
