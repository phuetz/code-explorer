//! One snapshot load and one directed BFS per path question.
use code_explorer_core::{graph::RelationshipType, storage::repo_manager::IndexStorage};

pub async fn run(
    from: &str,
    to: &str,
    rel: &str,
    max_depth: usize,
    repo: Option<&str>,
    json: bool,
    index_storage: &IndexStorage,
) -> anyhow::Result<()> {
    let relation = RelationshipType::from_str_type(rel).ok_or_else(|| {
        anyhow::anyhow!("Unknown relationship '{rel}'; use CALLS, IMPORTS, HAS_METHOD, …")
    })?;
    let root = super::query_cmd::resolve_repo_path_with(repo, index_storage)?;
    let storage = index_storage.paths(&root)?;
    crate::commands::utils::check_and_warn_stale_index(&root, &storage.storage_path);
    let snap = code_explorer_db::snapshot::snapshot_path(&storage.storage_path);
    if !snap.exists() {
        anyhow::bail!("No graph snapshot found. Run 'code-explorer analyze' first.");
    }
    let graph = code_explorer_db::snapshot::load_snapshot(&snap)?;
    let result = code_explorer_core::path::find_path(&graph, from, to, relation, max_depth)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if !result.found {
        println!("No directed path found ({rel}, maximum {max_depth} edges).");
    } else {
        println!("Directed path ({rel}, {} edges):", result.edges.len());
        for (i, node) in result.nodes.iter().enumerate() {
            if i > 0 {
                let edge = &result.edges[i - 1];
                println!(
                    "  -[{}, {:.2}, {}]->",
                    edge.rel_type, edge.confidence, edge.reason
                );
            }
            println!(
                "  {} ({}:{})",
                node.id,
                node.file_path,
                node.start_line.unwrap_or(0)
            );
        }
    }
    Ok(())
}
