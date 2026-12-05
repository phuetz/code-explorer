use std::fs;
use std::path::Path;
use std::process::Output;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::Router;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::task::JoinHandle;

const MODEL: &str = "/onnx/model_quantized.onnx";
const TOKENIZER: &str = "/tokenizer.json";
const BASE_URL_ENV: &str = "CODE_EXPLORER_MODEL_BASE_URL";

#[derive(Clone)]
struct Assets {
    model: Bytes,
    tokenizer: Bytes,
    requests: Arc<Mutex<Vec<String>>>,
}

struct TestServer {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    task: JoinHandle<()>,
}

impl TestServer {
    async fn start(model: impl Into<Bytes>, tokenizer: impl Into<Bytes>) -> Self {
        let requests = Arc::default();
        let app = Router::new()
            .fallback(|State(assets): State<Assets>, uri: Uri| async move {
                let path = uri.path();
                assets.requests.lock().unwrap().push(path.to_owned());
                match path {
                    MODEL => (StatusCode::OK, assets.model),
                    TOKENIZER => (StatusCode::OK, assets.tokenizer),
                    _ => (StatusCode::NOT_FOUND, Bytes::new()),
                }
            })
            .with_state(Assets {
                model: model.into(),
                tokenizer: tokenizer.into(),
                requests: Arc::clone(&requests),
            });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            requests,
            task,
        }
    }

    fn assert_requests(&self, expected: &[&str]) {
        assert_eq!(*self.requests.lock().unwrap(), expected);
    }

    async fn run(&self, dir: &TempDir, args: &[&str]) -> Output {
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        Command::new(env!("CARGO_BIN_EXE_code-explorer"))
            .current_dir(dir.path())
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env_remove("CODE_EXPLORER_HOME")
            .env_remove("no_proxy")
            .env("NO_PROXY", "127.0.0.1")
            .env(BASE_URL_ENV, &self.base)
            .args(args)
            .output()
            .await
            .expect("launch Code Explorer")
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn cache(dir: &TempDir) -> std::path::PathBuf {
    dir.path()
        .join("home/.codeexplorer/models/all-MiniLM-L6-v2")
}

fn assert_empty_cache(dir: &TempDir) {
    let path = cache(dir);
    assert!(!path.exists() || fs::read_dir(path).unwrap().next().is_none());
}

#[tokio::test]
async fn corrupted_model_reports_both_hashes_and_leaves_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start("corrupt", "").await;
    let output = server.run(&dir, &["embed", "--fetch-model"]).await;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("SHA-256 mismatch for model.onnx"), "{error}");
    assert!(
        error.contains("expected afdb6f1a0e45b715d0bb9b11772f032c399babd23bfc31fed1c170afc848bdb1"),
        "{error}"
    );
    assert!(
        error.contains("received 11d510e067d2cdcd7559bd86d27a2f4c20babd43670346b97af99b522c1f0075"),
        "{error}"
    );
    assert_empty_cache(&dir);
    server.assert_requests(&[MODEL]);
}

#[tokio::test]
async fn help_and_non_fetch_commands_do_not_contact_the_model_server() {
    let dir = tempfile::tempdir().unwrap();
    let server = TestServer::start("", "").await;
    let output = server.run(&dir, &["embed", "--help"]).await;
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(
        help.contains(BASE_URL_ENV) && help.contains("--fetch-model"),
        "{help}"
    );

    let output = server.run(&dir, &["embed"]).await;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("Run 'code-explorer embed --fetch-model'"),
        "{error}"
    );

    fs::write(
        dir.path().join("cache.py"),
        "def invalidate_cache():\n    return True\n",
    )
    .unwrap();
    let output = server.run(&dir, &["analyze", ".", "--skip-git"]).await;
    assert!(output.status.success(), "{output:?}");
    let output = server
        .run(&dir, &["query", "invalidate_cache", "--hybrid"])
        .await;
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("invalidate_cache"));
    server.assert_requests(&[]);
    assert_empty_cache(&dir);
}

// Keep the pinned artifacts out of Git. This test serves copies supplied by the
// caller from disk, including when Cargo itself is run offline.
#[tokio::test]
#[ignore = "requires CODE_EXPLORER_TEST_MODEL_DIR with the two pinned files"]
async fn valid_fetch_is_idempotent_and_invalid_second_file_leaves_no_cache() {
    let source = std::env::var_os("CODE_EXPLORER_TEST_MODEL_DIR").unwrap();
    let source = Path::new(&source);
    let model = Bytes::from(fs::read(source.join("model.onnx")).unwrap());
    let tokenizer = Bytes::from(fs::read(source.join("tokenizer.json")).unwrap());
    let server = TestServer::start(model.clone(), tokenizer.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let output = server.run(&dir, &["embed", "--fetch-model"]).await;
    assert!(output.status.success(), "{output:?}");
    server.assert_requests(&[MODEL, TOKENIZER]);
    assert_eq!(fs::read(cache(&dir).join("model.onnx")).unwrap(), model);
    assert_eq!(
        fs::read(cache(&dir).join("tokenizer.json")).unwrap(),
        tokenizer
    );

    let output = server.run(&dir, &["embed", "--fetch-model"]).await;
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("already installed"));
    server.assert_requests(&[MODEL, TOKENIZER]);

    fs::write(cache(&dir).join("tokenizer.json"), "corrupt").unwrap();
    let output = server.run(&dir, &["embed", "--fetch-model"]).await;
    assert!(output.status.success(), "{output:?}");
    server.assert_requests(&[MODEL, TOKENIZER, TOKENIZER]);
    assert_eq!(
        fs::read(cache(&dir).join("tokenizer.json")).unwrap(),
        tokenizer
    );

    fs::write(
        dir.path().join("cache.py"),
        "def invalidate_cache():\n    return True\n",
    )
    .unwrap();
    let output = server.run(&dir, &["analyze", ".", "--skip-git"]).await;
    assert!(output.status.success(), "{output:?}");
    let output = server
        .run(&dir, &["embed", "--model", "custom-missing.onnx"])
        .await;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("ONNX model not found at custom-missing.onnx"));
    server.assert_requests(&[MODEL, TOKENIZER, TOKENIZER]);

    let corrupt = TestServer::start(model, "corrupt").await;
    let fresh = tempfile::tempdir().unwrap();
    let output = corrupt.run(&fresh, &["embed", "--fetch-model"]).await;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("SHA-256 mismatch for tokenizer.json"),
        "{error}"
    );
    assert_empty_cache(&fresh);
    corrupt.assert_requests(&[MODEL, TOKENIZER]);
}
