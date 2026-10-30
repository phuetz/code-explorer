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
    // Compare while walking: once any indexed source differs there is no
    // need to read or hash the rest of the tree. Keep the same filters and
    // text decoding as the indexing walk, and check removals at the end.
    let mut seen = 0usize;
    for entry in structure::build_walker(repo_path, &rules) {
        let Ok(entry) = entry else {
            return true;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let path = entry.path();
        let Ok(relative) = path.strip_prefix(repo_path) else {
            return true;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        let Ok(metadata) = entry.metadata() else {
            return true;
        };
        if metadata.len() > 2 * 1024 * 1024
            || crate::phases::file_type::detect_language_for_path(path, &relative).is_none()
        {
            continue;
        }
        seen += 1;
        let Some(previous) = old.files.get(&relative) else {
            return true;
        };
        let Ok(content) = code_explorer_core::storage::text::read_text(path) else {
            return true;
        };
        if manifest::compute_hash_from_content(&content) != previous.hash {
            return true;
        }
    }
    seen != old.files.len()
}
