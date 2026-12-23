//! The `cypher` command: execute raw Cypher queries against the knowledge graph.

use anyhow::Result;
use colored::Colorize;

use code_explorer_core::storage::repo_manager::IndexStorage;
use code_explorer_db::inmemory::cypher::{self, GraphIndexes};
use code_explorer_db::inmemory::fts::FtsIndex;
use code_explorer_db::snapshot;

pub async fn run(query: &str, repo: Option<&str>, storage: &IndexStorage) -> Result<()> {
    let repo_path = if let Some(p) = repo {
        std::path::PathBuf::from(p)
    } else {
        std::env::current_dir()?
    };

    let snap_path = storage.paths(&repo_path)?.storage_path.join("graph.bin");
    if !snap_path.exists() {
        anyhow::bail!("No index found. Run 'code-explorer analyze' first.");
    }

    let graph = snapshot::load_snapshot(&snap_path)
        .map_err(|e| anyhow::anyhow!("Failed to load graph: {}", e))?;

    // Block write operations. Delegate to the canonical check in
    // `code_explorer_db::query::is_write_query`, which strips comments, does
    // proper word-boundary matching, and covers DETACH/ALTER (omitted by
    // the previous in-file allowlist). Keeping the write-check logic in one
    // place avoids drift between the CLI and the in-memory backend's own
    // safety net in `InMemoryBackend::execute_query`.
    if code_explorer_db::query::is_write_query(query) {
        anyhow::bail!("Only read-only queries are allowed.");
    }

    // Build indexes and FTS
    let indexes = GraphIndexes::build(&graph);
    let fts_index = FtsIndex::build(&graph);

    // Parse and execute
    let stmt = cypher::parse(query).map_err(|e| anyhow::anyhow!("Parse error: {}", e))?;

    let results = cypher::execute(&stmt, &graph, &indexes, &fts_index)
        .map_err(|e| anyhow::anyhow!("Query error: {}", e))?;

    if results.is_empty() {
        println!("{} No results.", "WARN".yellow());
        return Ok(());
    }

    // Print results as formatted JSON
    println!(
        "{} {} result{}",
        "OK".green(),
        results.len(),
        if results.len() == 1 { "" } else { "s" }
    );
    println!();
    println!("{}", serde_json::to_string_pretty(&results)?);

    Ok(())
}
