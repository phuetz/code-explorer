#![cfg(windows)]

use code_explorer_mcp::llm_config::{load_llm_config_raw, save_llm_config_at, LlmConfig};
use serde_json::json;
use std::fs;

#[test]
fn windows_chat_key_is_protected_on_save_and_on_legacy_load() {
    let home = tempfile::tempdir().unwrap();
    for var in ["HOME", "USERPROFILE"] {
        std::env::set_var(var, home.path());
    }
    std::env::remove_var("HOMEDRIVE");
    std::env::remove_var("HOMEPATH");
    let path = home.path().join(".codeexplorer/chat-config.json");
    // A public fixture label stands in for the key.
    let marker = "example.com/fixture";
    let legacy = json!({"provider":"local", "base_url":"https://example.com/v1",
        "model":"fixture", "api_key":marker, "extraOption":true});
    let config: LlmConfig = serde_json::from_value(legacy.clone()).unwrap();
    let saved = save_llm_config_at(&path, &config);
    if std::env::var("CODE_EXPLORER_TEST_EXPECT_DPAPI_ACCESS_DENIED").as_deref() == Ok("1") {
        let error = saved.unwrap_err();
        let os_error = error
            .get_ref()
            .and_then(|e| e.source())
            .and_then(|cause| cause.downcast_ref::<std::io::Error>());
        assert_eq!(os_error.and_then(std::io::Error::raw_os_error), Some(5));
        assert!(error.to_string().contains("DPAPI"));
        assert!(!path.exists());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = legacy.to_string();
        fs::write(&path, &original).unwrap();
        assert!(load_llm_config_raw().is_none());
        assert!(save_llm_config_at(&path, &config).is_err());
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
        let mut keyless = config;
        keyless.api_key.clear();
        save_llm_config_at(&path, &keyless).unwrap();
        assert!(load_llm_config_raw().unwrap().api_key.is_empty());
        return;
    }
    saved.unwrap();
    let verify = || {
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes
            .windows(marker.len())
            .any(|part| part == marker.as_bytes()));
        assert_eq!(load_llm_config_raw().unwrap().api_key, marker);
    };
    verify();
    fs::write(&path, format!("\u{feff}{legacy}")).unwrap();
    assert_eq!(load_llm_config_raw().unwrap().api_key, marker);
    verify();
    let disk: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(disk["extraOption"], true);
}
