//! The `mcp` command: starts the MCP server on stdio transport.

use code_explorer_core::storage::repo_manager::IndexStorage;
use code_explorer_mcp::backend::local::LocalBackend;
use code_explorer_mcp::server::start_mcp_server;

pub async fn run(
    repo: Option<&str>,
    sfd_tools: bool,
    all_tools: bool,
    allow_update: bool,
    storage: IndexStorage,
) -> anyhow::Result<()> {
    storage.check_registry()?;
    let mut backend = LocalBackend::with_index_storage(storage)
        .with_sfd_tools(sfd_tools)
        .with_all_tools(all_tools);
    if allow_update {
        backend = backend.with_index_updates(own_program()?);
    }
    if let Some(repo) = repo {
        backend.init()?;
        let entry = backend.resolve_repo(Some(repo))?;
        backend = backend.with_default_repo(entry.path);
    }
    start_mcp_server(backend)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}

/// The program running now. On Linux this name keeps working, and keeps
/// meaning this very build, after an upgrade replaced the file: a newer build
/// would not reuse the parse cache of this one.
fn own_program() -> std::io::Result<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let running = std::path::PathBuf::from(format!("/proc/{}/exe", std::process::id()));
        if running.exists() {
            return Ok(running);
        }
    }
    std::env::current_exe()
}
