use code_explorer_core::storage::{git, repo_manager};
use std::path::Path;

/// A commit of agent integration files alone does not change the code graph.
/// Keep the indexed Git revision intact: history-based reports may still need
/// reanalysis. Unknown revisions or any other changed path stay conservative.
pub fn only_agent_integration_committed(repo_path: &Path, indexed: &str, head: &str) -> bool {
    if indexed == head {
        return false;
    }
    let Ok(output) = git::command(repo_path)
        .args(["diff", "--name-only", "-z", indexed, head, "--"])
        .output()
    else {
        return false;
    };
    if !output.status.success() || output.stdout.is_empty() {
        return false;
    }
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .all(|path| matches!(path, b"CLAUDE.md" | b"AGENTS.md" | b".mcp.json"))
}

/// Freshness concerns indexed sources, not the integration files installed
/// after `analyze`. Compare contents, including added and removed sources;
/// an already-dirty tree can be freshly indexed too.
pub fn indexed_sources_changed(repo_path: &Path) -> bool {
    use code_explorer_core::config::exclusions::ExclusionRules;
    use code_explorer_ingest::{manifest, phases::structure};
    let storage = repo_manager::get_storage_path(repo_path);
    let Ok(Some(old)) = manifest::load_manifest(&manifest::manifest_path(&storage)) else {
        return git::has_uncommitted_changes(repo_path);
    };
    let saved = std::fs::read(storage.join("analyze.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok());
    let rules = saved
        .as_ref()
        .and_then(|saved| {
            let options = &saved["source_options"];
            let patterns: Vec<_> = options["exclude_patterns"]
                .as_array()?
                .iter()
                .filter_map(|v| v.as_str())
                .collect();
            let includes: Vec<_> = options["include_patterns"]
                .as_array()?
                .iter()
                .filter_map(|v| v.as_str())
                .collect();
            Some(ExclusionRules::from_parts(false, &patterns, &includes))
        })
        .unwrap_or_else(|| ExclusionRules::for_repo(repo_path));
    let Ok(entries) = structure::walk_repository_with(repo_path, &rules) else {
        return true;
    };
    let current = manifest::build_manifest_from_entries(&entries);
    !manifest::diff_manifests(&old, &current).is_empty()
}

pub fn check_and_warn_stale_index(repo_path: &Path) {
    let storage_paths = repo_manager::get_storage_paths(repo_path);
    if let Ok(Some(meta)) = repo_manager::load_meta(&storage_paths.storage_path) {
        let dirty = indexed_sources_changed(repo_path);
        if let Some(current_commit) = git::current_commit(repo_path) {
            let integration_only =
                only_agent_integration_committed(repo_path, &meta.last_commit, &current_commit);
            if (current_commit != meta.last_commit && !integration_only) || dirty {
                let reason = if dirty {
                    "; sources modifiees depuis indexation"
                } else {
                    ""
                };
                eprintln!(
                    "WARNING: index perime (commit {}, HEAD {}{})",
                    meta.last_commit, current_commit, reason
                );
            }
        } else if dirty {
            eprintln!(
                "WARNING: index perime (commit {}, HEAD unknown; sources modifiees depuis indexation)",
                meta.last_commit
            );
        }
    }
}

/// Warn when the snapshot contains no searchable symbols.
pub fn warn_if_no_symbols(graph: &code_explorer_core::graph::KnowledgeGraph) {
    use code_explorer_core::graph::types::NodeLabel;
    if !graph.iter_nodes().any(|node| !matches!(node.label,
        NodeLabel::Project | NodeLabel::Package | NodeLabel::Module | NodeLabel::Folder
        | NodeLabel::File | NodeLabel::Import | NodeLabel::Community | NodeLabel::Process
    )) {
        eprintln!("Warning: index contains 0 symbols; check the supported files and exclusions.");
    }
}
