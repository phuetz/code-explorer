use code_explorer_core::storage::{
    git,
    repo_manager::{self, IndexStorage},
};
use std::path::{Path, PathBuf};

pub use code_explorer_ingest::freshness::only_agent_integration_committed;

#[derive(clap::Args, Default)]
pub struct StorageArgs {
    /// External root for per-repository indexes and their registry [env: CODE_EXPLORER_STORAGE_DIR]
    #[arg(long, value_name = "DIR")]
    storage_dir: Option<PathBuf>,
}

impl StorageArgs {
    fn root(self) -> Option<PathBuf> {
        self.storage_dir.or_else(|| {
            std::env::var_os("CODE_EXPLORER_STORAGE_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
    }

    pub fn resolve(self) -> anyhow::Result<IndexStorage> {
        Ok(IndexStorage::new(self.root().as_deref())?)
    }

    pub fn for_clean(self) -> anyhow::Result<IndexStorage> {
        let root = self.root();
        if let Some(dir) = &root {
            repo_manager::check_deletion_path(dir)?;
        }
        Ok(IndexStorage::new(root.as_deref())?)
    }
}

/// Commands without a --storage-dir option still share the session layout.
pub fn session_storage() -> anyhow::Result<IndexStorage> {
    StorageArgs::default().resolve()
}

pub fn index_paths(repo: &Path) -> anyhow::Result<repo_manager::StoragePaths> {
    Ok(session_storage()?.paths(repo)?)
}

pub fn check_and_warn_stale_index(repo_path: &Path, storage_path: &Path) {
    if let Ok(Some(meta)) = repo_manager::load_meta(storage_path) {
        let sources_changed = || {
            code_explorer_ingest::freshness::indexed_sources_changed_in(
                repo_path,
                storage_path,
                &mut Default::default(),
            )
        };
        if let Some(current_commit) = git::current_commit(repo_path) {
            let integration_only =
                only_agent_integration_committed(repo_path, &meta.last_commit, &current_commit);
            let commit_changed = current_commit != meta.last_commit && !integration_only;
            let dirty = sources_changed();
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
        } else if sources_changed() {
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
    if !graph.iter_nodes().any(|node| {
        !matches!(
            node.label,
            NodeLabel::Project
                | NodeLabel::Package
                | NodeLabel::Module
                | NodeLabel::Folder
                | NodeLabel::File
                | NodeLabel::Import
                | NodeLabel::Community
                | NodeLabel::Process
        )
    }) {
        eprintln!("Warning: index contains 0 symbols; check the supported files and exclusions.");
    }
}
