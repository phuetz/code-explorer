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
    use crate::{manifest, phases::structure};
    use code_explorer_core::config::exclusions::ExclusionRules;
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
    if entries.len() != old.files.len() {
        return true;
    }
    entries.iter().any(|entry| {
        old.files.get(&entry.path).map_or(true, |previous| {
            manifest::compute_hash_from_content(&entry.content) != previous.hash
        })
    })
}
