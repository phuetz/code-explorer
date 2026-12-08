use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use code_explorer_mcp::{backend::local::LocalBackend, transport::http::mcp_http_router_with_auth};
use serde_json::{json, Value};
use std::fs;
use std::sync::Arc;
use tokio::sync::Mutex;
use tower::ServiceExt;

static HOME_LOCK: Mutex<()> = Mutex::const_new(());

fn isolated_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    for var in ["HOME", "USERPROFILE"] {
        std::env::set_var(var, home.path());
    }
    std::env::remove_var("HOMEDRIVE");
    std::env::remove_var("HOMEPATH");
    home
}

fn router() -> Router {
    mcp_http_router_with_auth(None).with_state(Arc::new(Mutex::new(LocalBackend::new())))
}

async fn save(app: &Router, url: &str) -> (StatusCode, Value) {
    let body = json!({"provider":"local","baseUrl":url,"model":"fixture","apiKey":""});
    let request = Request::post("/api/llm-config")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 8192).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn llm_config_validates_endpoint_authority_before_saving() {
    let _guard = HOME_LOCK.lock().await;
    let _home = isolated_home();
    let app = router();
    let mut mismatches = Vec::new();
    for (url, expected) in [
        (
            "http://localhost:80@evil.example.com/v1",
            StatusCode::BAD_REQUEST,
        ),
        ("http://[::1]@evil.example.com/v1", StatusCode::BAD_REQUEST),
        ("https://user@localhost/v1", StatusCode::BAD_REQUEST),
        (
            r"http://localhost\@evil.example.com/v1",
            StatusCode::BAD_REQUEST,
        ),
        ("http://user:pass@localhost/v1", StatusCode::BAD_REQUEST),
        ("https://@example.com/v1", StatusCode::BAD_REQUEST),
        ("http://localhost:11434/v1", StatusCode::OK),
        ("http://127.0.0.1:1234/v1", StatusCode::OK),
        ("https://example.com/v1/@model", StatusCode::OK),
    ] {
        let actual = save(&app, url).await.0;
        if actual != expected {
            mismatches.push((url, actual, expected));
        }
    }
    assert!(mismatches.is_empty(), "URL, reçu, attendu : {mismatches:?}");
}

#[tokio::test]
async fn llm_config_repairs_invalid_json_after_validating_the_replacement() {
    let _guard = HOME_LOCK.lock().await;
    let home = isolated_home();
    let app = router();
    let dir = home.path().join(".codeexplorer");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("chat-config.json");
    for damaged in ["{ pas du json", "{"] {
        fs::write(&path, damaged).unwrap();
        assert_eq!(save(&app, "").await.0, StatusCode::BAD_REQUEST);
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
        let (status, body) = save(&app, "https://example.com/v1").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["configured"], true);
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["model"], "fixture");
        assert_eq!(saved["api_key"], "");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn linked_config_directory_explains_how_to_repair_the_request() {
    let _guard = HOME_LOCK.lock().await;
    let home = isolated_home();
    let app = router();
    let target = home.path().join("dotfiles");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, home.path().join(".codeexplorer")).unwrap();
    let (status, body) = save(&app, "https://example.com/v1").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let message = body["error"].as_str().unwrap();
    assert!(message.contains("lien symbolique") && message.contains("dossier réel"));
    assert!(!target.join("chat-config.json").exists());
    fs::remove_dir(target).unwrap();
    assert_eq!(save(&app, "https://example.com/v1").await, (status, body));
}
