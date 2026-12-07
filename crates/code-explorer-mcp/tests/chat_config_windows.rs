#![cfg(windows)]

use code_explorer_core::secret_store::chat_config;
use code_explorer_mcp::llm_config::{save_llm_config_at, LlmConfig};
use serde_json::{json, Value};
use std::{fs, path::Path};

const MARKER: &str = "example.com/fixture";

fn settings() -> Value {
    json!({"provider":"local", "base_url":"https://example.com/v1",
        "model":"fixture", "api_key":MARKER, "extraOption":true})
}

fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chat-config.json");
    (dir, path)
}

fn load(path: &Path) -> LlmConfig {
    chat_config::read(path).unwrap()
}

fn verify_protection(path: &Path) {
    let bytes = fs::read(path).unwrap();
    assert!(!bytes
        .windows(MARKER.len())
        .any(|part| part == MARKER.as_bytes()));
    // The pre-DPAPI reader used this exact JSON deserializer.
    let old: LlmConfig = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(old.model, "fixture");
    assert!(old.api_key.is_empty());
    assert_eq!(load(path).api_key, MARKER);
}

#[test]
fn windows_chat_key_roundtrip_and_legacy_migration() {
    // Only the test file is redirected. The OS keeps its actual CurrentUser profile.
    let (_dir, path) = fixture();
    let legacy = settings();
    let config: LlmConfig = serde_json::from_value(legacy.clone()).unwrap();
    save_llm_config_at(&path, &config).unwrap();
    verify_protection(&path);
    for name in ["api_key", "apiKey"] {
        let mut original = legacy.clone();
        original.as_object_mut().unwrap().remove("api_key");
        original[name] = json!(MARKER);
        fs::write(&path, format!("\u{feff}{original}")).unwrap();
        assert_eq!(load(&path).api_key, MARKER);
        verify_protection(&path);
        let disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk["extraOption"], true);
    }
}

#[test]
fn windows_protected_key_survives_public_edit_on_same_endpoint() {
    let (_dir, path) = fixture();
    let config: LlmConfig = serde_json::from_value(settings()).unwrap();
    save_llm_config_at(&path, &config).unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(saved["api_key_dpapi"].is_array());
    // A public edit sends no key: the decryptable ciphertext must follow it.
    let mut edit = serde_json::to_value(load(&path)).unwrap();
    edit["model"] = json!("edited");
    edit["api_key"] = json!("");
    chat_config::write_preserving_key(&path, &serde_json::to_vec(&edit).unwrap()).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(!bytes
        .windows(MARKER.len())
        .any(|part| part == MARKER.as_bytes()));
    let edited = load(&path);
    assert_eq!(edited.model, "edited");
    assert_eq!(edited.api_key, MARKER);
    // Another endpoint never inherits the key.
    edit["base_url"] = json!("https://example.com/other");
    chat_config::write_preserving_key(&path, &serde_json::to_vec(&edit).unwrap()).unwrap();
    assert!(load(&path).api_key.is_empty());
    let disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(disk.get("api_key_dpapi").is_none());
}

#[test]
fn windows_unreadable_key_keeps_public_settings() {
    let (_dir, path) = fixture();
    let mut previous = settings();
    previous["api_key"] = json!({"dpapi":[1,2,3]});
    let original = previous.to_string();
    fs::write(&path, &original).unwrap();
    let config = load(&path);
    assert_eq!(config.model, "fixture");
    assert_eq!(config.base_url, "https://example.com/v1");
    assert!(config.api_key.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let mut edit = serde_json::to_value(&config).unwrap();
    edit["model"] = json!("edited");
    chat_config::write_preserving_key(&path, &serde_json::to_vec(&edit).unwrap()).unwrap();
    let bytes = fs::read(&path).unwrap();
    let old_reader: LlmConfig = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(old_reader.model, "edited");
    assert!(old_reader.api_key.is_empty());
    let disk: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(disk["api_key_dpapi"], json!([1, 2, 3]));
    assert_eq!(load(&path).model, "edited");
    edit["base_url"] = json!("https://example.com/other");
    chat_config::write_preserving_key(&path, &serde_json::to_vec(&edit).unwrap()).unwrap();
    let disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(disk.get("api_key_dpapi").is_none());
    fs::write(&path, &original).unwrap();
    save_llm_config_at(&path, &config).unwrap();
    assert!(load(&path).api_key.is_empty());
    let disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(disk.get("api_key_dpapi").is_none());
}

#[test]
#[ignore = "requires a Windows profile where CryptProtectData returns access denied"]
fn windows_denied_dpapi_allows_legacy_read_and_keyless_repair() {
    let (_dir, path) = fixture();
    let legacy = settings();
    let config: LlmConfig = serde_json::from_value(legacy.clone()).unwrap();
    let error = save_llm_config_at(&path, &config).unwrap_err();
    let os_error = error
        .get_ref()
        .and_then(|e| e.source())
        .and_then(|e| e.downcast_ref::<std::io::Error>());
    assert_eq!(os_error.and_then(std::io::Error::raw_os_error), Some(5));
    assert!(!path.exists());
    let original = legacy.to_string();
    fs::write(&path, &original).unwrap();
    let mut recovered = load(&path);
    assert_eq!(recovered.api_key, MARKER);
    assert_eq!(recovered.model, "fixture");
    assert!(save_llm_config_at(&path, &recovered).is_err());
    let update = serde_json::to_vec(&recovered).unwrap();
    let explanation = chat_config::write_preserving_key(&path, &update).unwrap_err();
    assert_eq!(explanation.kind(), std::io::ErrorKind::InvalidInput);
    assert!(explanation
        .to_string()
        .contains("Effacer la clé enregistrée"));
    assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
    recovered.api_key.clear();
    recovered.model = "repaired".into();
    save_llm_config_at(&path, &recovered).unwrap();
    let updated = load(&path);
    assert_eq!(updated.model, "repaired");
    assert!(updated.api_key.is_empty());
}
