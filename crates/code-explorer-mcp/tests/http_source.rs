use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use code_explorer_mcp::{backend::local::LocalBackend, transport::http::mcp_http_router_with_auth};
use serde_json::{json, Value};
use std::{fs, sync::Arc};
use tokio::sync::Mutex;
use tower::ServiceExt;

async fn preview(app: &Router, path: &str) -> (StatusCode, Value) {
    let request = Request::get(format!("/api/repos/fixture/source?path={path}"))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 8192).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
async fn unscoped_source_denies_sensitive_names_and_targets() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let registry = root.join("registry.json");
    let entries = json!([{"name":"fixture", "path":root, "storagePath":root.join(".codeexplorer"),
        "indexedAt":"", "lastCommit":""}]);
    fs::write(&registry, entries.to_string()).unwrap();
    let mut backend = LocalBackend::with_registry_path(registry);
    backend.init().unwrap();
    let app = mcp_http_router_with_auth(None).with_state(Arc::new(Mutex::new(backend)));

    let env = root.join(".env");
    fs::write(&env, "example.com/fixture").unwrap();
    let denied_env = preview(&app, ".env").await;
    assert!(
        matches!(
            denied_env.0,
            StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN
        ),
        "private .env returned {}",
        denied_env.0
    );
    assert!(denied_env.1.get("content").is_none());
    // Both cases must produce the same generic denial.
    fs::remove_file(env).unwrap();
    let missing = preview(&app, ".env").await;
    assert_eq!(denied_env, missing);
    assert!(
        !missing.1.to_string().contains(".env"),
        "expected a generic denial"
    );
    fs::create_dir(root.join(".git")).unwrap();
    fs::create_dir(root.join(".codeexplorer")).unwrap();
    let protected = [".env", ".git/config", "id_rsa", ".codeexplorer/meta.json"];
    for path in protected {
        fs::write(root.join(path), []).unwrap();
        let denied = preview(&app, path).await;
        assert_eq!(denied, missing, "{path}");
        assert!(denied.1.get("content").is_none());
    }
    fs::write(root.join("lib.rs"), "pub fn example() {}").unwrap();
    let (status, body) = preview(&app, "lib.rs").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["content"], "pub fn example() {}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        for (alias, target) in [
            ("env.rs", ".env"),
            ("git-alias", ".git"),
            ("index.json", ".codeexplorer/meta.json"),
            ("credentials", "lib.rs"),
        ] {
            symlink(root.join(target), root.join(alias)).unwrap();
        }
        for path in ["env.rs", "git-alias/config", "index.json", "credentials"] {
            assert_eq!(preview(&app, path).await, missing, "{path}");
        }
    }
}
