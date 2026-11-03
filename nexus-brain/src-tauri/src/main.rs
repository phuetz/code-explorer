// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod vault_access;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tauri::{Manager, State};
use tauri_plugin_dialog::DialogExt;
use vault_access::VaultAccess;
use walkdir::WalkDir;

#[derive(Debug, Serialize, Deserialize)]
struct VaultEntry {
    name: String,
    path: String,
    is_dir: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct GraphNode {
    id: String,
    label: String,
    group: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct GraphEdge {
    source: String,
    target: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct VaultGraph {
    nodes: Vec<GraphNode>,
    edges: Vec<GraphEdge>,
}

#[tauri::command]
async fn choose_vault(app: tauri::AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(selected) = app
            .dialog()
            .file()
            .set_title("Select Code Explorer Vault")
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let path = selected.into_path().map_err(|e| e.to_string())?;
        let root = app.state::<VaultAccess>().authorize(&path)?;
        Ok(Some(root.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn resolve_note_path(root: &Path, note_path: &str) -> Result<PathBuf, String> {
    let candidate = root.join(note_path);
    let canonical = if candidate.exists() {
        candidate
            .canonicalize()
            .map_err(|err| format!("Failed to resolve note path: {err}"))?
    } else {
        let parent = candidate
            .parent()
            .ok_or_else(|| "Invalid note path".to_string())?
            .canonicalize()
            .map_err(|err| format!("Failed to resolve note parent: {err}"))?;
        let file_name = candidate
            .file_name()
            .ok_or_else(|| "Invalid note path".to_string())?;
        parent.join(file_name)
    };

    if !canonical.starts_with(&root) {
        return Err("Refusing to access a note outside of the vault".to_string());
    }

    if !canonical
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return Err("Only Markdown notes can be accessed".into());
    }
    Ok(canonical)
}

fn note_id_from_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .with_extension("")
        .to_string_lossy()
        .replace('\\', "/")
}

fn link_target_id(target: &str) -> String {
    target.trim().trim_end_matches(".md").replace('\\', "/")
}

#[tauri::command]
async fn list_vault(
    state: State<'_, VaultAccess>,
    path: String,
) -> Result<Vec<VaultEntry>, String> {
    let mut entries = Vec::new();
    let root = state.require(&path)?;

    for entry in WalkDir::new(&root)
        .max_depth(3)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let name = entry.file_name().to_string_lossy().to_string();
        let relative_path = entry
            .path()
            .strip_prefix(&root)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| name.clone());

        entries.push(VaultEntry {
            name,
            path: relative_path,
            is_dir: entry.file_type().is_dir(),
        });
    }
    Ok(entries)
}

#[tauri::command]
async fn get_vault_graph(
    state: State<'_, VaultAccess>,
    vault_path: String,
) -> Result<VaultGraph, String> {
    let root = state.require(&vault_path)?;
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut seen_nodes = HashSet::new();

    let re_link = Regex::new(r"\[\[([^\]|#]+)(?:#[^\]|]+)?(?:\|[^\]]+)?\]\]").unwrap();

    for entry in WalkDir::new(&root).into_iter().filter_map(|e| e.ok()) {
        if entry.file_type().is_file() && entry.path().extension().is_some_and(|ext| ext == "md") {
            let rel_path = entry
                .path()
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .to_string();
            let id = note_id_from_path(&root, entry.path());
            let name = entry
                .path()
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .to_string();

            let group = if rel_path.contains("Modules") {
                "module"
            } else if rel_path.contains("Processus") {
                "process"
            } else if rel_path.contains("Symboles") {
                "symbol"
            } else {
                "file"
            };

            if seen_nodes.insert(id.clone()) {
                nodes.push(GraphNode {
                    id: id.clone(),
                    label: name,
                    group: group.to_string(),
                });
            }

            // Extract links
            if let Ok(content) = read_bounded_note(entry.path()) {
                for cap in re_link.captures_iter(&content) {
                    edges.push(GraphEdge {
                        source: id.clone(),
                        target: link_target_id(&cap[1]),
                    });
                }
            }
        }
    }

    Ok(VaultGraph { nodes, edges })
}

#[tauri::command]
async fn read_note(
    state: State<'_, VaultAccess>,
    vault_path: String,
    note_path: String,
) -> Result<String, String> {
    let root = state.require(&vault_path)?;
    let full_path = resolve_note_path(&root, &note_path)?;
    read_bounded_note(&full_path)
}

#[tauri::command]
async fn save_note(
    state: State<'_, VaultAccess>,
    vault_path: String,
    note_path: String,
    content: String,
) -> Result<(), String> {
    let root = state.require(&vault_path)?;
    let full_path = resolve_note_path(&root, &note_path)?;
    if content.len() > 1_048_576 {
        return Err("Note exceeds 1 MiB limit".into());
    }
    std::fs::write(full_path, content).map_err(|e| e.to_string())
}

fn read_bounded_note(path: &Path) -> Result<String, String> {
    use std::io::Read;
    if !path.is_file() {
        return Err("Note must be a regular file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1_048_576 {
        return Err("Note exceeds 1 MiB limit".into());
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notes_are_bounded_and_confined_to_selected_vault() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        std::fs::write(root.path().join("note.md"), "hello").unwrap();
        std::fs::write(root.path().join("large.md"), "x".repeat(1_048_577)).unwrap();
        std::fs::write(root.path().join(".env"), "synthetic").unwrap();
        let path = resolve_note_path(&root_path, "note.md").unwrap();
        assert_eq!(read_bounded_note(&path).unwrap(), "hello");
        assert!(read_bounded_note(&root.path().join("large.md")).is_err());
        assert!(resolve_note_path(&root_path, ".env").is_err());
        assert!(
            resolve_note_path(&root_path, outside.path().join("new.md").to_str().unwrap()).is_err()
        );
        #[cfg(unix)]
        {
            let target = outside.path().join("outside.md");
            std::fs::write(&target, "untouched").unwrap();
            std::os::unix::fs::symlink(target, root.path().join("alias.md")).unwrap();
            assert!(resolve_note_path(&root_path, "alias.md").is_err());
        }
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(VaultAccess::default())
        .invoke_handler(tauri::generate_handler![
            choose_vault,
            list_vault,
            read_note,
            save_note,
            get_vault_graph
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
