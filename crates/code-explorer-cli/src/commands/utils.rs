use code_explorer_core::storage::{git, repo_manager};
use std::path::Path;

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
            if current_commit != meta.last_commit || dirty {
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
