use code_explorer_mcp::backend::local::LocalBackend;
use code_explorer_mcp::error::Result;
use serde_json::Value;

// Explicit allowlist: a newly added backend tool receives no write authority.
pub(super) fn allowed(name: &str) -> bool {
    matches!(name, "list_repos" | "query" | "context" | "impact" | "cypher"
        | "search_code" | "read_file" | "detect_changes" | "hotspots" | "coupling"
        | "ownership" | "coverage" | "diagram" | "report" | "search_processes"
        | "analyze_execution_trace" | "get_insights" | "find_cycles" | "find_similar_code"
        | "list_todos" | "get_complexity" | "list_endpoints" | "list_db_tables"
        | "list_env_vars" | "get_endpoint_handler")
}

pub(super) async fn execute(backend: &mut LocalBackend, name: &str, args: &Value) -> Result<Value> {
    if !allowed(name) {
        return Err(code_explorer_mcp::error::McpError::InvalidArguments {
            tool: name.into(), reason: "Tool unavailable in read-only analysis mode".into(),
        });
    }
    backend.call_tool(name, args).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn analysis_catalogue_excludes_mutations_and_unknown_tools() {
        for name in ["rename", "save_memory", "write_sfd_draft", "future_write_tool"] {
            assert!(!allowed(name), "{name}");
        }
        for name in ["query", "cypher", "read_file", "context", "impact", "hotspots"] {
            assert!(allowed(name), "{name}");
        }
    }

    #[tokio::test]
    async fn analysis_dispatch_prevents_model_requested_write() {
        let dir = tempfile::tempdir().unwrap();
        let storage = dir.path().join(".codeexplorer");
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::write(storage.join("meta.json"), json!({"repoPath":dir.path(), "lastCommit":"", "indexedAt":""}).to_string()).unwrap();
        let mut backend = LocalBackend::with_registry_path(dir.path().join("registry.json"));
        let result = execute(&mut backend, "save_memory", &json!({"repo":dir.path(), "scope":"project", "fact":"synthetic"})).await;
        assert!(result.is_err(), "mutation should be rejected: {result:?}");
        assert!(!storage.join("memory").exists());
        for name in ["rename", "write_sfd_draft", "future_write_tool"] {
            let error = execute(&mut backend, name, &json!({"target":"Foo", "new_name":"Bar", "dry_run":false})).await.unwrap_err();
            assert!(error.to_string().contains("read-only"), "{error}");
        }
    }
}
