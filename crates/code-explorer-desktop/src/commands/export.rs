//! Export commands for generating DOCX documentation from the desktop app.
//!
//! Uses _index.json to discover all documentation pages (including ASP.NET)
//! and converts them to a professional Word document with full formatting.

use std::path::PathBuf;

use tauri::State;

use crate::state::AppState;

/// Export documentation as a DOCX file.
/// Returns the path to the generated file.
#[tauri::command]
pub async fn export_docs_docx(state: State<'_, AppState>) -> Result<String, String> {
    let repo_path = get_active_repo_path(&state).await?;
    let docs_dir = repo_path.join(".codeexplorer").join("docs");

    if !docs_dir.exists() {
        return Err(
            "Documentation not generated yet. Run 'Analyze' first, then generate docs.".to_string(),
        );
    }

    let output_path = docx_output_path(&repo_path)?;
    let repo_name = repo_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Project");

    let docs_dir_clone = docs_dir.clone();
    let output_clone = output_path.clone();
    let name = repo_name.to_string();

    tokio::task::spawn_blocking(move || {
        generate_docx_from_docs(&docs_dir_clone, &output_clone, &name)
    })
    .await
    .map_err(|e| format!("Task error: {}", e))?
    .map_err(|e| format!("DOCX generation failed: {}", e))?;

    Ok(output_path.display().to_string())
}

/// Export documentation as an Obsidian Vault.
#[tauri::command]
pub async fn export_obsidian_vault(state: State<'_, AppState>) -> Result<String, String> {
    let repo_path = get_active_repo_path(&state).await?;
    let (graph, _, _, _) = state.get_repo(None).await?;
    let docs_dir = repo_path.join(".codeexplorer").join("docs");

    if !docs_dir.exists() {
        std::fs::create_dir_all(&docs_dir).map_err(|e| e.to_string())?;
    }

    use code_explorer_core::graph::types::{NodeLabel, RelationshipType};
    use code_explorer_output::obsidian::{generate_obsidian_vault, CommunityInfo};
    use std::collections::BTreeMap;

    let mut communities = BTreeMap::new();
    for node in graph.iter_nodes() {
        if node.label == NodeLabel::Community {
            let label = node
                .properties
                .heuristic_label
                .clone()
                .unwrap_or_else(|| node.properties.name.clone());
            communities.insert(
                node.id.clone(),
                CommunityInfo {
                    label,
                    description: node.properties.description.clone(),
                    member_ids: Vec::new(),
                },
            );
        }
    }

    for rel in graph.iter_relationships() {
        if rel.rel_type == RelationshipType::MemberOf {
            if let Some(info) = communities.get_mut(&rel.target_id) {
                info.member_ids.push(rel.source_id.clone());
            }
        }
    }

    let vault_path = tokio::task::spawn_blocking(move || {
        generate_obsidian_vault(&graph, &docs_dir, &communities)
    })
    .await
    .map_err(|e| format!("Task error: {}", e))?
    .map_err(|e| format!("Obsidian export failed: {}", e))?;

    Ok(vault_path)
}

/// Get ASP.NET specific stats for the UI dashboard.
#[tauri::command]
pub async fn get_aspnet_stats(state: State<'_, AppState>) -> Result<AspNetStats, String> {
    let (graph, _indexes, _fts_index, _repo_path) = state.get_repo(None).await?;

    use code_explorer_core::graph::types::NodeLabel;

    let mut stats = AspNetStats::default();
    for node in graph.iter_nodes() {
        match node.label {
            NodeLabel::Controller => stats.controllers += 1,
            NodeLabel::ControllerAction => stats.actions += 1,
            NodeLabel::ApiEndpoint => stats.api_endpoints += 1,
            NodeLabel::View => stats.views += 1,
            NodeLabel::DbEntity => stats.entities += 1,
            NodeLabel::DbContext => stats.db_contexts += 1,
            NodeLabel::Area => stats.areas += 1,
            _ => {}
        }
    }

    Ok(stats)
}

#[derive(Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AspNetStats {
    pub controllers: usize,
    pub actions: usize,
    pub api_endpoints: usize,
    pub views: usize,
    pub entities: usize,
    pub db_contexts: usize,
    pub areas: usize,
}

// ─── DOCX Generation Engine ──────────────────────────────────────────────
// Reads _index.json for page order, converts all Markdown to OOXML.

fn generate_docx_from_docs(
    docs_dir: &std::path::Path,
    output_path: &std::path::Path,
    project_name: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    code_explorer_output::docx::export_docs_as_docx(docs_dir, output_path, project_name)
        .map_err(Into::into)
}

/// Helper to get the active repo path
async fn get_active_repo_path(state: &State<'_, AppState>) -> Result<PathBuf, String> {
    let name = state
        .active_repo_name()
        .await
        .ok_or_else(|| "No active repository".to_string())?;

    let registry = state.registry().await;
    let entry = registry
        .iter()
        .find(|e| e.name == name)
        .ok_or_else(|| format!("Repository '{}' not found", name))?;

    Ok(PathBuf::from(&entry.path))
}

fn docx_output_path(repo_path: &std::path::Path) -> Result<PathBuf, String> {
    crate::security::output_path(
        repo_path,
        std::path::Path::new(".codeexplorer/documentation.docx"),
    )
}

#[cfg(all(test, unix))]
mod security_tests {
    use super::*;
    #[test]
    fn docx_output_rejects_linked_file_and_parent() {
        let root = std::env::temp_dir().join(format!(
            "ce-docx-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo = root.join("repo");
        let outside = root.join("outside");
        std::fs::create_dir_all(repo.join(".codeexplorer")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let target = outside.join("must-not-exist.docx");
        std::os::unix::fs::symlink(&target, repo.join(".codeexplorer/documentation.docx")).unwrap();
        let file_rejected = docx_output_path(&repo).is_err();
        std::fs::remove_file(repo.join(".codeexplorer/documentation.docx")).unwrap();
        let normal_accepted = docx_output_path(&repo).is_ok();
        std::fs::remove_dir(repo.join(".codeexplorer")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join(".codeexplorer")).unwrap();
        let parent_rejected = docx_output_path(&repo).is_err();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(file_rejected && normal_accepted && parent_rejected);
    }
}
