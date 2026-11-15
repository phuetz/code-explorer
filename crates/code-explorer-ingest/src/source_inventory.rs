//! Shared code/document inventory and persisted document policy.
use std::path::Path;
use code_explorer_core::config::exclusions::ExclusionRules;
use crate::{manifest, phases::{docs::{self, DocEntry}, structure::{self, FileEntry}}};

pub fn saved_options(storage: &Path) -> serde_json::Value {
    std::fs::read(storage.join("analyze.json")).ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
}

pub fn documents_enabled(storage: &Path, fallback: bool) -> bool {
    let saved = saved_options(storage);
    saved["source_options"]["include_docs"].as_bool()
        .or_else(|| saved["source_options"]["index_docs"].as_bool())
        .or_else(|| code_explorer_core::storage::repo_manager::load_meta(storage).ok().flatten()
            .and_then(|meta| meta.stats).and_then(|stats| stats.documents).map(|count| count > 0))
        .unwrap_or(fallback)
}

pub fn manifest_for_entries(repo: &Path, code: &[FileEntry], docs: &[DocEntry]) -> manifest::FileManifest {
    let mut result = manifest::build_manifest_from_entries(code);
    let paths: Vec<_> = docs.iter().map(|doc| (doc.path.as_str(), repo.join(&doc.path))).collect();
    let borrowed: Vec<_> = paths.iter().map(|(rel, abs)| (*rel, abs.as_path())).collect();
    result.files.extend(manifest::build_manifest(&borrowed).files);
    result
}

pub fn inventory(repo: &Path, rules: &ExclusionRules, include_docs: Option<bool>) -> Result<(manifest::FileManifest, bool), crate::IngestError> {
    let code = structure::walk_repository_with(repo, rules)?;
    let docs = docs::walk_documents_with(repo, rules)?;
    let enabled = include_docs.unwrap_or_else(|| docs::should_index_docs(code.len(), docs.len()));
    Ok((manifest_for_entries(repo, &code, if enabled { &docs } else { &[] }), enabled))
}

/// Restore the fully resolved CLI rules, including an explicitly empty set.
pub fn saved_rules(repo: &Path, storage: &Path) -> ExclusionRules {
    let saved = saved_options(storage);
    let options = &saved["source_options"];
    match (options["exclude_patterns"].as_array(), options["include_patterns"].as_array()) {
        (Some(excludes), Some(includes)) => {
            let excludes: Vec<_> = excludes.iter().filter_map(|v| v.as_str()).collect();
            let includes: Vec<_> = includes.iter().filter_map(|v| v.as_str()).collect();
            ExclusionRules::from_parts(false, &excludes, &includes)
        }
        _ => ExclusionRules::for_repo(repo),
    }
}
