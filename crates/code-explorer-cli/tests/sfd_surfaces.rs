//! Exercise the real HTTP binary and the desktop's actual application state.
//! No browser, provider, detached process, or desktop/GUI dependency is needed.
#[allow(dead_code)]
#[path = "../../code-explorer-desktop/src/state.rs"]
mod desktop_state;
#[allow(dead_code)]
#[path = "../../code-explorer-desktop/src/types.rs"]
mod types;

use code_explorer_core::graph::KnowledgeGraph;
use serde_json::{json, Value};
use std::{
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn indexed_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let storage = dir.path().join(".codeexplorer");
    std::fs::create_dir_all(&storage).unwrap();
    code_explorer_db::snapshot::save_snapshot(&KnowledgeGraph::new(), &storage.join("graph.bin"))
        .unwrap();
    std::fs::write(
        storage.join("meta.json"),
        serde_json::to_vec(&json!({
            "repoPath": dir.path().to_string_lossy(), "lastCommit": "test",
            "indexedAt": "2026-10-20T00:00:00Z", "schemaVersion": 1, "stats": null
        }))
        .unwrap(),
    )
    .unwrap();
    dir
}

struct Server {
    child: Child,
    base: String,
    token: String,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Server {
    async fn start(enabled: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let token = uuid::Uuid::new_v4().to_string();
        let mut command = Command::new(env!("CARGO_BIN_EXE_code-explorer"));
        command.args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()]);
        if enabled {
            command.arg("--sfd-tools");
        }
        let child = command
            .env("CODE_EXPLORER_HTTP_TOKEN", &token)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut server = Self {
            child,
            base: format!("http://127.0.0.1:{port}"),
            token,
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if client
                .get(format!("{}/health", server.base))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                return server;
            }
            assert!(
                server.child.try_wait().unwrap().is_none(),
                "serve exited before accepting requests (sfd={enabled})"
            );
            assert!(Instant::now() < deadline, "HTTP startup timeout");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    async fn rpc(&self, method: &str, params: Value) -> Value {
        let response = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
            .post(format!("{}/mcp", self.base))
            .bearer_auth(&self.token)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        response.json().await.unwrap()
    }
}

fn check_catalogue(response: &Value, enabled: bool) {
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), if enabled { 11 } else { 8 });
    for name in ["list_sfd_pages", "write_sfd_draft", "validate_sfd"] {
        assert_eq!(tools.iter().any(|t| t["name"] == name), enabled);
    }
}
fn tool_args(repo: &Path, name: &str) -> Value {
    let mut args = json!({"repo": repo.to_string_lossy()});
    if name == "write_sfd_draft" {
        args["page"] = json!("reprise.md");
        args["content"] = json!("# Reprise SFD\n\nContenu de validation.\n");
    }
    if name == "validate_sfd" {
        args["path"] = json!("_drafts");
    }
    json!({"name": name, "arguments": args})
}

#[tokio::test]
async fn empty_sfd_and_unsupported_draft_names_block_delivery() {
    let repo = indexed_repo();
    let drafts = repo.path().join(".codeexplorer/docs/_drafts");
    std::fs::create_dir_all(&drafts).unwrap();
    let mut backend = code_explorer_mcp::backend::local::LocalBackend::new().with_sfd_tools(true);
    let validate = tool_args(repo.path(), "validate_sfd");
    let empty = backend
        .call_tool("validate_sfd", &validate["arguments"])
        .await
        .unwrap();
    assert_eq!(empty["_meta"]["status"], "red", "{empty}");
    assert_eq!(empty["_meta"]["report"]["total_pages"], 0);

    let mut write = tool_args(repo.path(), "write_sfd_draft");
    for name in ["etude-economie", "etude-economie.MD", ".md"] {
        write["arguments"]["page"] = json!(name);
        let error = backend
            .call_tool("write_sfd_draft", &write["arguments"])
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            code_explorer_mcp::error::McpError::InvalidArguments { reason, .. }
                if reason.contains(".md extension")
        ));
    }
    assert_eq!(std::fs::read_dir(&drafts).unwrap().count(), 0);
    let empty = backend
        .call_tool("validate_sfd", &validate["arguments"])
        .await
        .unwrap();
    assert_eq!(empty["_meta"]["status"], "red");

    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .current_dir(repo.path())
        .args(["validate-docs", "--docs-dir"])
        .arg(&drafts)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let empty: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(empty["status"], "red");
    assert_eq!(empty["total_pages"], 0);

    write["arguments"]["page"] = json!("etude-economie.md");
    backend
        .call_tool("write_sfd_draft", &write["arguments"])
        .await
        .unwrap();
    let report = backend
        .call_tool("validate_sfd", &validate["arguments"])
        .await
        .unwrap();
    assert_eq!(report["_meta"]["report"]["total_pages"], 1);
}

#[tokio::test]
async fn http_sfd_option_controls_catalogue_and_execution() {
    for enabled in [false, true] {
        let repo = indexed_repo();
        let server = Server::start(enabled).await;
        check_catalogue(&server.rpc("tools/list", json!({})).await, enabled);
        for name in ["list_sfd_pages", "write_sfd_draft", "validate_sfd"] {
            let result = server.rpc("tools/call", tool_args(repo.path(), name)).await;
            if enabled {
                assert!(result.get("error").is_none(), "{name}: {result}");
            } else {
                assert_eq!(result["error"]["data"]["code"], "UNKNOWN_TOOL");
            }
        }
        let draft = repo.path().join(".codeexplorer/docs/_drafts/reprise.md");
        assert_eq!(draft.exists(), enabled);
    }
}

#[test]
fn desktop_sfd_option_controls_shared_backend() {
    // Child test processes isolate the startup environment from parallel tests.
    for enabled in [false, true] {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "desktop_startup_probe", "--nocapture"])
            .env(
                "CE_TEST_DESKTOP_SFD_PROBE",
                if enabled { "enabled" } else { "disabled" },
            )
            .env("CODE_EXPLORER_SFD_TOOLS", if enabled { "1" } else { "0" })
            .status()
            .unwrap();
        assert!(
            status.success(),
            "desktop startup setting enabled={enabled}"
        );
    }
}

#[tokio::test]
async fn desktop_startup_probe() {
    let Ok(mode) = std::env::var("CE_TEST_DESKTOP_SFD_PROBE") else {
        return;
    };
    let enabled = mode == "enabled";
    let state = desktop_state::AppState::new();
    let mut backend = state.mcp_backend.lock().await;
    assert_eq!(
        backend.sfd_tools_enabled(),
        enabled,
        "desktop startup must propagate the SFD option to the shared chat backend"
    );
    let request = code_explorer_mcp::jsonrpc::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: json!(1),
        method: "tools/list".into(),
        params: json!({}),
    };
    let catalogue = code_explorer_mcp::server::handle_request(&request, &mut backend).await;
    check_catalogue(&serde_json::to_value(catalogue).unwrap(), enabled);
    let repo = indexed_repo();
    for name in ["list_sfd_pages", "write_sfd_draft", "validate_sfd"] {
        let params = tool_args(repo.path(), name);
        let result = backend.call_tool(name, &params["arguments"]).await;
        if enabled {
            assert!(result.is_ok(), "{name}: {result:?}");
        } else {
            assert!(matches!(
                result,
                Err(code_explorer_mcp::error::McpError::UnknownTool(_))
            ));
        }
    }
    assert_eq!(
        repo.path()
            .join(".codeexplorer/docs/_drafts/reprise.md")
            .exists(),
        enabled
    );
}
