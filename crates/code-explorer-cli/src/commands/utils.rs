use code_explorer_core::storage::{git, repo_manager};
use std::path::Path;

pub use code_explorer_ingest::freshness::{
    indexed_sources_changed, only_agent_integration_committed,
};

pub fn check_and_warn_stale_index(repo_path: &Path) {
    let storage_paths = repo_manager::get_storage_paths(repo_path);
    if let Ok(Some(meta)) = repo_manager::load_meta(&storage_paths.storage_path) {
        if let Some(current_commit) = git::current_commit(repo_path) {
            let integration_only =
                only_agent_integration_committed(repo_path, &meta.last_commit, &current_commit);
            let commit_changed = current_commit != meta.last_commit && !integration_only;
            let dirty = indexed_sources_changed(repo_path);
            if commit_changed || dirty {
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
        } else if indexed_sources_changed(repo_path) {
            eprintln!(
                "WARNING: index perime (commit {}, HEAD unknown; sources modifiees depuis indexation)",
                meta.last_commit
            );
        }
    }
}
