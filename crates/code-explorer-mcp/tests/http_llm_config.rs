use axum::{body::Body, http::Request, http::StatusCode};
use code_explorer_mcp::{backend::local::LocalBackend, transport::http::mcp_http_router_with_auth};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;
use tower::ServiceExt;

#[tokio::test]
async fn llm_config_validates_endpoint_authority_before_saving() {
    // This integration test has its own process. All saves go to its temporary home.
    let home = tempfile::tempdir().unwrap();
    for var in ["HOME", "USERPROFILE"] {
        std::env::set_var(var, home.path());
    }
    std::env::remove_var("HOMEDRIVE");
    std::env::remove_var("HOMEPATH");
    let app = mcp_http_router_with_auth(None).with_state(Arc::new(Mutex::new(LocalBackend::new())));
    for (url, expected) in [
        ("https://user@localhost/v1", StatusCode::BAD_REQUEST),
        (
            "http://localhost:80@evil.example.com/v1",
            StatusCode::BAD_REQUEST,
        ),
        ("http://[::1]@evil.example.com/v1", StatusCode::BAD_REQUEST),
        ("http://user:pass@localhost/v1", StatusCode::BAD_REQUEST),
        ("https://@example.com/v1", StatusCode::BAD_REQUEST),
        ("http://localhost:11434/v1", StatusCode::OK),
        ("http://127.0.0.1:1234/v1", StatusCode::OK),
        ("https://example.com/v1/@model", StatusCode::OK),
    ] {
        let body = json!({"provider": "local", "baseUrl": url, "model": "fixture", "apiKey": ""});
        let request = Request::post("/api/llm-config")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        assert_eq!(
            app.clone().oneshot(request).await.unwrap().status(),
            expected,
            "{url}"
        );
    }
}
