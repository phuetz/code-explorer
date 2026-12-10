//! Multi-file rename refactor — desktop equivalent of the MCP `rename` tool.
//!
//! Two confidence buckets:
//!   - `graph_edits`: scoped scans of node files at known line ranges, gated
//!     by graph edges (Calls/Uses/Imports/...). High confidence (0.9-1.0).
//!   - `text_search_edits`: ripgrep-style fallback over the whole repo,
//!     respecting .gitignore. Lower confidence — for review.
//!
//! When `dry_run = false`, only graph_edits are applied to disk.

use std::collections::HashSet;
use std::path::PathBuf;

use tauri::State;

use code_explorer_core::graph::types::*;

use crate::state::AppState;
use crate::types::*;

#[tauri::command]
pub async fn rename_run(
    state: State<'_, AppState>,
    request: RenameRequest,
) -> Result<RenameResult, String> {
    let target = request.target.trim();
    let new_name = request.new_name.as_str();
    if !code_explorer_core::symbol::is_valid_replacement_name(new_name) {
        return Err(
            "new_name must be a single valid identifier, without whitespace or source syntax"
                .into(),
        );
    }
    if target.is_empty() || new_name.is_empty() {
        return Err("target and new_name must be non-empty".into());
    }
    if target == new_name {
        return Err("target and new_name are identical".into());
    }
    let dry_run = request.dry_run.unwrap_or(true);

    let (graph, _idx, _fts, repo_path_str) = state.get_repo(None).await?;
    let repo_path = PathBuf::from(&repo_path_str);
    rename_in_graph(&graph, &repo_path, target, new_name, dry_run)
}

fn rename_in_graph(
    graph: &code_explorer_core::graph::KnowledgeGraph,
    repo_path: &std::path::Path,
    target: &str,
    new_name: &str,
    dry_run: bool,
) -> Result<RenameResult, String> {
    let node = code_explorer_core::symbol::selection::select_symbol(graph, target, None)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Symbol '{target}' not found in graph"))?;
    let target_ids = HashSet::from([node.id.clone()]);
    let target = node.properties.name.as_str();
    if let Some(kind) = code_explorer_core::symbol::unsupported_rename_target(node) {
        return Err(format!(
            "'{target}' is {kind}; whole-word replacement cannot rename it safely"
        ));
    }
    if target == new_name {
        return Err("target and new_name are identical".into());
    }

    // ── Collect referencing source nodes ───────────────────────
    let want = |rt: RelationshipType| {
        matches!(
            rt,
            RelationshipType::Calls
                | RelationshipType::Uses
                | RelationshipType::Imports
                | RelationshipType::Inherits
                | RelationshipType::Implements
                | RelationshipType::Extends
                | RelationshipType::Overrides
                | RelationshipType::CallsAction
                | RelationshipType::CallsService
        )
    };
    let mut ref_sources: HashSet<String> = HashSet::new();
    for rel in graph.iter_relationships() {
        if want(rel.rel_type) && target_ids.contains(&rel.target_id) {
            ref_sources.insert(rel.source_id.clone());
        }
    }

    // ── Build word-boundary regex once ─────────────────────────
    let word_re = match regex::Regex::new(&format!(r"\b{}\b", regex::escape(target))) {
        Ok(re) => re,
        Err(e) => return Err(format!("Invalid identifier '{target}': {e}")),
    };

    // ── graph_edits: definitions + scoped reference sites ──────
    let mut graph_edits: Vec<RenameEdit> = Vec::new();
    let mut covered: HashSet<(String, u32, u32)> = HashSet::new();

    for tid in &target_ids {
        if let Some(tn) = graph.get_node(tid) {
            for edit in scan_node(repo_path, tn, &word_re, new_name, "definition", 1.0) {
                let key = (edit.file.clone(), edit.line, edit.col);
                if covered.insert(key) {
                    graph_edits.push(edit);
                }
            }
        }
    }
    for src_id in &ref_sources {
        if let Some(src) = graph.get_node(src_id) {
            for edit in scan_node(repo_path, src, &word_re, new_name, "reference", 0.9) {
                let key = (edit.file.clone(), edit.line, edit.col);
                if covered.insert(key) {
                    graph_edits.push(edit);
                }
            }
        }
    }

    // ── text_search_edits: walk repo, skip already-covered lines ─
    let text_search_edits = walk_repo(repo_path, &word_re, new_name, &covered);

    let files_affected: HashSet<String> = graph_edits
        .iter()
        .chain(text_search_edits.iter())
        .map(|e| e.file.clone())
        .collect();

    let applied = if !dry_run && !graph_edits.is_empty() {
        Some(apply(repo_path, &graph_edits).map_err(|e| e.to_string())?)
    } else {
        None
    };

    Ok(RenameResult {
        target: target.to_string(),
        new_name: new_name.to_string(),
        dry_run,
        files_affected: files_affected.len() as u32,
        graph_edits,
        text_search_edits,
        applied,
    })
}

fn scan_node(
    repo: &std::path::Path,
    node: &code_explorer_core::graph::types::GraphNode,
    re: &regex::Regex,
    new_name: &str,
    reason: &str,
    confidence: f64,
) -> Vec<RenameEdit> {
    let fp = &node.properties.file_path;
    if fp.is_empty() {
        return Vec::new();
    }
    let content = match crate::security::read_source(repo, fp, None) {
        Ok((_, content)) => content,
        Err(_) => return Vec::new(),
    };
    let start = node.properties.start_line.unwrap_or(1).saturating_sub(1) as usize;
    let end = node.properties.end_line.unwrap_or(u32::MAX) as usize;

    let mut out = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        if idx < start || idx > end.saturating_sub(1) {
            continue;
        }
        for m in re.find_iter(line) {
            out.push(RenameEdit {
                file: fp.clone(),
                line: (idx + 1) as u32,
                col: (m.start() + 1) as u32,
                old_text: m.as_str().to_string(),
                new_text: new_name.to_string(),
                snippet: truncate(line, 160),
                confidence,
                reason: reason.to_string(),
            });
        }
    }
    out
}

fn walk_repo(
    repo: &std::path::Path,
    re: &regex::Regex,
    new_name: &str,
    covered: &HashSet<(String, u32, u32)>,
) -> Vec<RenameEdit> {
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(repo)
        .hidden(false)
        .git_ignore(true)
        .build();
    for entry in walker.flatten() {
        let path = entry.path();
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if matches!(
                ext,
                "png"
                    | "jpg"
                    | "jpeg"
                    | "gif"
                    | "ico"
                    | "pdf"
                    | "zip"
                    | "tar"
                    | "gz"
                    | "bin"
                    | "exe"
                    | "dll"
                    | "so"
                    | "dylib"
                    | "jar"
                    | "class"
                    | "o"
                    | "a"
                    | "lib"
                    | "wasm"
                    | "mp4"
                    | "mp3"
                    | "woff"
                    | "woff2"
                    | "ttf"
                    | "eot"
            ) {
                continue;
            }
        }
        let rel = match path.strip_prefix(repo) {
            Ok(p) => p.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        let content = match crate::security::read_source(repo, &rel, None) {
            Ok((_, content)) => content,
            Err(_) => continue,
        };
        for (idx, line) in content.lines().enumerate() {
            let line_no = (idx + 1) as u32;
            for m in re.find_iter(line) {
                if covered.contains(&(rel.clone(), line_no, (m.start() + 1) as u32)) {
                    continue;
                }
                out.push(RenameEdit {
                    file: rel.clone(),
                    line: line_no,
                    col: (m.start() + 1) as u32,
                    old_text: m.as_str().to_string(),
                    new_text: new_name.to_string(),
                    snippet: truncate(line, 160),
                    confidence: 0.5,
                    reason: "text-search".into(),
                });
            }
        }
        if out.len() > 500 {
            break;
        }
    }
    out
}

fn truncate(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.len() <= max {
        t.to_string()
    } else {
        let mut end = max;
        while !t.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &t[..end])
    }
}

fn apply(repo: &std::path::Path, edits: &[RenameEdit]) -> std::io::Result<serde_json::Value> {
    let edits: Vec<_> = edits
        .iter()
        .map(|e| code_explorer_core::rename::Edit {
            file: e.file.clone(),
            line: e.line,
            col: e.col,
            old_text: e.old_text.clone(),
            new_text: e.new_text.clone(),
        })
        .collect();
    let applied = code_explorer_core::rename::apply(&edits, |file| {
        let (path, content) =
            crate::security::read_source(repo, file, None).map_err(std::io::Error::other)?;
        let path = crate::security::output_path(repo, &path).map_err(std::io::Error::other)?;
        Ok((path, content))
    })?;
    Ok(
        serde_json::json!({"files": applied.iter().map(|(file, count)| serde_json::json!({"file": file, "applied": count})).collect::<Vec<_>>()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rename_utf8_byte_limit_boundaries() {
        assert_eq!(truncate("abcde", 3), "abc…");
        assert_eq!(truncate("éz", 0), "…");
        assert_eq!(truncate("abcdéz", 6), "abcdé…");
    }

    #[test]
    fn test_rename_utf8_byte_limit_accent() {
        assert_eq!(truncate("abcdéz", 5), "abcd…");
    }

    #[test]
    fn test_rename_utf8_byte_limit_cjk() {
        assert_eq!(truncate("abcd世z", 5), "abcd…");
    }

    #[test]
    fn test_rename_utf8_byte_limit_emoji() {
        assert_eq!(truncate("abcd😀z", 5), "abcd…");
    }

    #[test]
    fn test_truncate_short() {
        assert_eq!(truncate("hello", 10), "hello");
    }

    #[test]
    fn test_truncate_long() {
        assert_eq!(truncate("abcdefghij", 5), "abcde…");
    }
}

#[cfg(test)]
#[path = "tests/rename_security.rs"]
mod security_tests;
