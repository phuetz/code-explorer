//! The `list` command: display all indexed repositories.

use std::path::Path;

use code_explorer_core::storage::repo_manager::{self, IndexStorage, RegistryEntry};

/// Only a confirmed absence counts: an unreadable folder is still listed.
fn is_missing(entry: &RegistryEntry) -> bool {
    matches!(Path::new(&entry.path).try_exists(), Ok(false))
}

pub fn run(json: bool, all: bool, storage: &IndexStorage) -> anyhow::Result<()> {
    storage.check_registry()?;
    let entries = repo_manager::read_registry_from(&storage.registry_path())?;
    if json {
        // Scripts keep receiving every entry, with a flag on the missing ones.
        let mut rows = serde_json::to_value(&entries)?;
        for (row, entry) in rows.as_array_mut().into_iter().flatten().zip(&entries) {
            if is_missing(entry) {
                row["missing"] = true.into();
            }
        }
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }

    if entries.is_empty() {
        println!("No repositories indexed yet.");
        println!("Run `code-explorer analyze /path/to/repo` to get started.");
        return Ok(());
    }

    let shown: Vec<_> = entries
        .iter()
        .map(|entry| (entry, is_missing(entry)))
        .filter(|(_, missing)| all || !missing)
        .collect();
    println!("Indexed repositories ({}):", shown.len());
    println!();

    for &(entry, missing) in &shown {
        let mark = if missing { " [folder not found]" } else { "" };
        println!("  {} ({}){mark}", entry.name, entry.path);
        println!("    Indexed at: {}", entry.indexed_at);
        println!("    Commit: {}", entry.last_commit);
        if let Some(stats) = &entry.stats {
            let parts: Vec<String> = [
                stats.files.map(|n| format!("{n} files")),
                stats.nodes.map(|n| format!("{n} nodes")),
                stats.edges.map(|n| format!("{n} edges")),
                stats.communities.map(|n| format!("{n} communities")),
                stats.processes.map(|n| format!("{n} processes")),
            ]
            .into_iter()
            .flatten()
            .collect();
            if !parts.is_empty() {
                println!("    Stats: {}", parts.join(", "));
            }
        }
        println!();
    }

    let hidden = entries.len() - shown.len();
    if hidden > 0 {
        let noun = if hidden == 1 {
            "repository"
        } else {
            "repositories"
        };
        println!("{hidden} registered {noun} not shown: folder not found.");
        println!("Use `code-explorer list --all` to see them. Nothing was deleted.");
    }

    Ok(())
}
