//! The `status` command: check Code Explorer index status for the current directory.

use code_explorer_core::storage::{
    git,
    repo_manager::{self, IndexStorage},
};
use std::path::Path;

/// Without Git, the source comparison still proves freshness when a valid
/// manifest was saved with the index. Missing manifests stay conservative.
fn revision_matches_index(
    storage: &Path,
    indexed_commit: &str,
    current_commit: Option<&str>,
    integration_only: bool,
) -> bool {
    match current_commit {
        Some(head) => head == indexed_commit || integration_only,
        None => {
            indexed_commit == "unknown"
                && code_explorer_ingest::manifest::load_manifest(
                    &code_explorer_ingest::manifest::manifest_path(storage),
                )
                .is_ok_and(|manifest| manifest.is_some())
        }
    }
}

pub fn run(repo: Option<&str>, json: bool, index_storage: &IndexStorage) -> anyhow::Result<()> {
    let start = super::query_cmd::repo_start(repo)?;
    let mut cwd = index_storage.resolve_repo_root(&start);
    let mut storage_paths = index_storage.paths(&cwd)?;
    // A .git marker fences the index lookup even when it is incomplete.
    // For an unindexed directory, report the requested path in that case.
    if cwd != start && !storage_paths.has_index() && !git::is_git_repo(&cwd) {
        cwd = start;
        storage_paths = index_storage.paths(&cwd)?;
    }
    let indexed = storage_paths.has_index();
    if indexed {
        let snapshot = code_explorer_db::snapshot::snapshot_path(&storage_paths.storage_path);
        code_explorer_db::snapshot::load_snapshot(&snapshot).map_err(|error| {
            anyhow::anyhow!("Cannot read graph snapshot {}: {error}. Run 'code-explorer analyze --force' to rebuild the index.", snapshot.display())
        })?;
    }
    let changed_sources = code_explorer_ingest::freshness::indexed_source_change_count_in(
        &cwd,
        &storage_paths.storage_path,
    );
    let dirty = changed_sources.is_none_or(|count| count > 0);
    if json {
        let meta = if indexed {
            repo_manager::load_meta(&storage_paths.storage_path)?
        } else {
            None
        };
        let current_commit = git::current_commit(&cwd);
        let integration_only =
            meta.as_ref()
                .zip(current_commit.as_ref())
                .is_some_and(|(meta, head)| {
                    super::utils::only_agent_integration_committed(&cwd, &meta.last_commit, head)
                });
        let up_to_date = !dirty
            && meta.as_ref().is_some_and(|meta| {
                revision_matches_index(
                    &storage_paths.storage_path,
                    &meta.last_commit,
                    current_commit.as_deref(),
                    integration_only,
                )
            });
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "directory": cwd,
                "indexed": indexed && meta.is_some(),
                "status": if !indexed { "NOT INDEXED" } else if up_to_date { "INDEXED" } else { "STALE" },
                "up_to_date": up_to_date,
                "dirty_working_tree": git::has_uncommitted_changes_with_locks(&cwd, !index_storage.is_external()),
                "indexed_sources_changed": dirty,
                "changed_source_files": changed_sources,
                "agent_integration_only_commit_change": integration_only,
                "current_commit": current_commit,
                "meta": meta,
            }))?
        );
        return Ok(());
    }

    println!("Code Explorer Status");
    println!("  Directory: {}", cwd.display());

    // Check if indexed
    if !indexed {
        println!("  Status: NOT INDEXED");
        println!();
        println!("No index found here. From the directory shown above, run `code-explorer analyze .` to create one.");
        return Ok(());
    }

    // Load and display metadata
    match repo_manager::load_meta(&storage_paths.storage_path)? {
        Some(meta) => {
            // A snapshot-less index (an interrupted `analyze`) is not an index:
            // `query` and `report` cannot read it.
            let snapshot = code_explorer_db::snapshot::snapshot_path(&storage_paths.storage_path);
            if !snapshot.exists() {
                println!("  Status: INCOMPLETE (the graph snapshot is missing)");
                println!("  Indexed at: {}", meta.indexed_at);
                println!();
                println!("Run `code-explorer analyze --force` to rebuild the index.");
                return Ok(());
            }
            let current_commit = git::current_commit(&cwd);
            let integration_only = current_commit.as_ref().is_some_and(|head| {
                super::utils::only_agent_integration_committed(&cwd, &meta.last_commit, head)
            });
            let up_to_date = !dirty
                && revision_matches_index(
                    &storage_paths.storage_path,
                    &meta.last_commit,
                    current_commit.as_deref(),
                    integration_only,
                );
            println!("  Status: {}", if up_to_date { "INDEXED" } else { "STALE" });
            println!("  Indexed at: {}", meta.indexed_at);
            println!("  Commit: {}", meta.last_commit);
            println!("  Storage: {}", storage_paths.storage_path.display());
            if dirty {
                match changed_sources {
                    Some(count) => println!("  Sources: MODIFIED ({count} changed source files since indexing)"),
                    None => println!("  Sources: UNKNOWN (manifest missing/unreadable or source scan failed; reindex required)"),
                }
            }

            // Check if index is stale
            match current_commit {
                Some(ref commit) if commit != &meta.last_commit && !integration_only => {
                    println!();
                    println!("  WARNING: Index is stale!");
                    println!("    Indexed commit: {}", meta.last_commit);
                    println!("    Current commit: {commit}");
                    println!("    Run `code-explorer analyze` to update.");
                }
                None => {
                    println!("  Git: not available or not a git repo");
                }
                _ => {
                    if dirty {
                        println!();
                        println!("  WARNING: Index is stale!");
                        println!("    Indexed commit: {}", meta.last_commit);
                        println!("    Current commit: (uncommitted changes)");
                        println!("    Run `code-explorer analyze` to update.");
                    } else {
                        println!("  Index is up-to-date.");
                        if integration_only {
                            println!("  Only agent integration files were committed; indexed Git history is unchanged.");
                        }
                    }
                }
            }

            if let Some(stats) = &meta.stats {
                println!();
                println!("  Statistics:");
                if let Some(n) = stats.files {
                    println!("    Files:       {n}");
                }
                if let Some(n) = stats.nodes {
                    println!("    Nodes:       {n}");
                }
                if let Some(n) = stats.edges {
                    println!("    Edges:       {n}");
                }
                if let Some(n) = stats.documents {
                    if n > 0 {
                        println!("    Documents:   {n}");
                    }
                }
                if let Some(n) = stats.communities {
                    println!("    Communities: {n}");
                }
                if let Some(n) = stats.processes {
                    println!("    Processes:   {n}");
                }
                if let Some(n) = stats.embeddings {
                    println!("    Embeddings:  {n}");
                }
                if let Some(ms) = stats.index_duration_ms {
                    println!("    Duration:    {:.2}s", ms as f64 / 1000.0);
                }
            }

            // Detailed per-phase timing breakdown, if metrics.json is present.
            if let Ok(Some(metrics)) = repo_manager::load_metrics(&storage_paths.storage_path) {
                if !metrics.phases.is_empty() {
                    println!();
                    println!("  Phase breakdown:");
                    for pt in &metrics.phases {
                        println!("    {:<18} {:>7} ms", pt.name, pt.duration_ms);
                    }
                    println!(
                        "  Throughput: {:.0} files/s, {:.0} nodes/s",
                        metrics.files_per_sec, metrics.nodes_per_sec
                    );
                }
            }
        }
        None => {
            println!("  Status: INDEX CORRUPTED (meta.json missing)");
            println!("  Run `code-explorer analyze --force` to re-index.");
        }
    }

    Ok(())
}
