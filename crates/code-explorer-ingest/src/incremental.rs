//! Incremental update engine for the ingestion pipeline.
//!
//! Instead of re-indexing the entire repository, this module:
//! 1. Loads the previous file manifest (SHA-256 digests)
//! 2. Scans current files and computes a new manifest
//! 3. Diffs the two manifests to find added / modified / removed files
//! 4. Rebuilds all local pipeline products when code changed
//! 5. Otherwise updates only changed documents
//! 6. Returns the new manifest for persistence after the graph snapshot

use std::collections::HashSet;
use std::path::Path;

use code_explorer_core::graph::KnowledgeGraph;
use tracing::{debug, info};

use code_explorer_core::graph::types::NodeLabel;

use crate::manifest::{self, FileChange, FileManifest};
use crate::phases;
use crate::phases::docs::{self as docs_phase, DocEntry};

// ─── Result ──────────────────────────────────────────────────────────────

/// Summary of what the incremental update did.
#[derive(Debug, Default)]
pub struct IncrementalResult {
    pub added: usize,
    pub modified: usize,
    pub removed: usize,
    pub nodes_removed: usize,
    pub nodes_added: usize,
    pub edges_added: usize,
    pub unchanged: usize,
    /// Prose documents re-indexed in this run.
    pub documents_updated: usize,
    /// Empty `Folder` nodes pruned after removals and renames.
    pub folders_pruned: usize,
    /// New manifest computed during this update. The caller is responsible
    /// for persisting it via [`crate::manifest::save_manifest`] **after**
    /// the corresponding graph snapshot has been written. Saving the
    /// manifest before the snapshot is durable can cause silent data
    /// staleness: a crash between the two writes leaves the next run
    /// believing the on-disk graph is current.
    pub new_manifest: FileManifest,
}

impl IncrementalResult {
    pub fn total_changed(&self) -> usize {
        self.added + self.modified + self.removed
    }
}

// ─── Engine ──────────────────────────────────────────────────────────────

/// Run an incremental update on an existing graph.
///
/// `repo_path`     — absolute path to the repository root
/// `storage_path`  — path to the `.codeexplorer` storage directory
/// `graph`         — mutable reference to the current knowledge graph
///
/// Returns an [`IncrementalResult`] summarizing what changed.
pub fn incremental_update(
    repo_path: &Path,
    storage_path: &Path,
    graph: &mut KnowledgeGraph,
) -> Result<IncrementalResult, crate::IngestError> {
    let manifest_file = manifest::manifest_path(storage_path);
    let mut result = IncrementalResult::default();

    // Step 1: Load old manifest (or start fresh)
    let old_manifest = manifest::load_manifest(&manifest_file)
        .map_err(|e| crate::IngestError::PhaseError {
            phase: "incremental".into(),
            message: format!("Failed to load manifest: {e}"),
        })?
        .unwrap_or_default();

    let saved: serde_json::Value = std::fs::read(storage_path.join("analyze.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let rules = phases::structure::saved_exclusion_rules(repo_path, &saved);
    // Use the same saved options for code, documents and package manifests.
    let file_entries = phases::structure::walk_repository_with(repo_path, &rules)?;
    let discovered_docs = docs_phase::walk_documents_with(repo_path, &rules)?;
    let track_documents = saved["source_options"]["include_docs"]
        .as_bool()
        .unwrap_or_else(|| {
            (saved["source_options"].is_null() && graph_has_documents(graph))
                || docs_phase::should_index_docs(file_entries.len(), discovered_docs.len())
        });
    let doc_entries: Vec<DocEntry> = if track_documents {
        discovered_docs
    } else {
        Vec::new()
    };

    // Step 3: Build new manifest from discovered files (code + prose)
    let mut new_manifest = manifest::build_manifest_from_entries(&file_entries);
    manifest::add_documents(&mut new_manifest, repo_path, &doc_entries);

    // Step 4: Diff manifests
    let changes = manifest::diff_manifests(&old_manifest, &new_manifest);

    if changes.is_empty() {
        info!("No file changes detected, graph is up to date");
        result.unchanged = file_entries.len() + doc_entries.len();
        result.new_manifest = new_manifest;
        return Ok(result);
    }

    // Collect paths of changed files
    let mut affected_files: HashSet<String> = HashSet::new();
    for change in &changes {
        match change {
            FileChange::Added(p) => {
                result.added += 1;
                affected_files.insert(p.clone());
            }
            FileChange::Modified(p) => {
                result.modified += 1;
                affected_files.insert(p.clone());
            }
            FileChange::Removed(p) => {
                result.removed += 1;
                affected_files.insert(p.clone());
            }
        }
    }

    // Defensive saturating subtraction: in normal operation `added + modified`
    // is bounded by `file_entries.len()` (Removed files don't appear in
    // `file_entries`), but a bug in `diff_manifests` reporting a path as
    // both Added and Modified would otherwise underflow this and panic the
    // pipeline in debug mode. Clamp to zero instead.
    result.unchanged = file_entries
        .len()
        .saturating_sub(result.added)
        .saturating_sub(result.modified);

    info!(
        added = result.added,
        modified = result.modified,
        removed = result.removed,
        "Incremental update: detected changes"
    );

    // Code changes affect repository-wide products (calls, communities,
    // processes, TODOs, API surface, DB schema, dead code). Build the same
    // complete local graph as analyze, then swap only after success.
    let code_changed = affected_files
        .iter()
        .any(|path| docs_phase::DocKind::from_path(path).is_none());
    if code_changed {
        let kept: Vec<String> =
            serde_json::from_value(saved["source_options"]["include_file"].clone())
                .unwrap_or_default();
        let dropped: Vec<String> =
            serde_json::from_value(saved["source_options"]["exclude_file"].clone())
                .unwrap_or_default();
        let third_party = code_explorer_core::config::third_party::ThirdPartyPolicy::for_repo(
            repo_path, false, &kept, &dropped,
        )
        .map_err(|e| crate::IngestError::PhaseError {
            phase: "incremental".into(),
            message: e.to_string(),
        })?;
        let options = crate::pipeline::PipelineOptions {
            include_docs: Some(track_documents),
            include_generated: saved["source_options"]["include_generated"]
                .as_bool()
                .unwrap_or(false),
            exclusions: Some(rules),
            third_party,
            incremental: true,
            storage_path: Some(storage_path.to_path_buf()),
            ..Default::default()
        };
        let rebuilt = crate::pipeline::run_local_pipeline(repo_path, None, &options)?;
        result.folders_pruned = graph
            .iter_nodes()
            .filter(|n| n.label == NodeLabel::Folder && rebuilt.graph.get_node(&n.id).is_none())
            .count();
        result.nodes_removed = graph.node_count();
        result.nodes_added = rebuilt.graph.node_count();
        result.edges_added = rebuilt.graph.relationship_count();
        result.documents_updated = rebuilt.doc_stats.documents;
        *graph = rebuilt.graph;
        result.new_manifest = new_manifest;
        return Ok(result);
    }

    // Document-only changes retain the source graph and its derived products.
    for path in &affected_files {
        let removed_count = graph.remove_nodes_by_file(path);
        result.nodes_removed += removed_count;
        debug!(path = %path, removed = removed_count, "Removed old graph nodes");
    }

    // Rebuild document links as well: unchanged documents can point to a
    // modified or newly added file, and code resolution clears import edges.
    if track_documents {
        let stale_doc_links: Vec<_> = graph
            .iter_relationships()
            .filter(|r| {
                r.rel_type == code_explorer_core::graph::types::RelationshipType::Imports
                    && graph.get_node(&r.source_id).is_some_and(|node| {
                        docs_phase::DocKind::from_path(&node.properties.file_path).is_some()
                    })
            })
            .map(|r| r.id.clone())
            .collect();
        for id in stale_doc_links {
            graph.remove_relationship(&id);
        }
        if !doc_entries.is_empty() {
            let mut to_index = doc_entries.clone();
            docs_phase::load_document_contents(repo_path, &mut to_index);
            let known_files: HashSet<String> = file_entries
                .iter()
                .map(|e| e.path.clone())
                .chain(doc_entries.iter().map(|d| d.path.clone()))
                .collect();
            let stats = docs_phase::create_document_nodes(graph, &to_index, &known_files);
            result.documents_updated = to_index
                .iter()
                .filter(|d| affected_files.contains(&d.path))
                .count();
            debug!(
                documents = stats.documents,
                headings = stats.headings,
                "Incremental update: re-indexed documents"
            );
        }
    }

    // Step 6c: A deletion or a rename empties folders. Their `Folder` nodes
    // survive `remove_nodes_by_file` (a folder is not a file) and keep showing
    // directories that no longer exist, so prune them.
    result.folders_pruned = graph.remove_empty_folders();
    if result.folders_pruned > 0 {
        debug!(
            folders = result.folders_pruned,
            "Incremental update: pruned empty folders"
        );
    }

    // Step 7: Hand the new manifest back to the caller — see the doc on
    // `IncrementalResult::new_manifest` for the rationale (snapshot must be
    // durable BEFORE the manifest is overwritten, otherwise a crash between
    // the two writes silently strands the on-disk graph in a stale state).
    result.new_manifest = new_manifest;

    Ok(result)
}

/// Whether the graph already holds prose documents (a `Section` node, or a
/// `File` node tagged with a document kind).
fn graph_has_documents(graph: &KnowledgeGraph) -> bool {
    graph.iter_nodes().any(|n| {
        n.label == NodeLabel::Section
            || (n.label == NodeLabel::File
                && n.properties
                    .heuristic_label
                    .as_deref()
                    .is_some_and(|l| matches!(l, "markdown" | "text" | "rst")))
    })
}

// ─── Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{diff_manifests, FileDigest, FileManifest};

    #[test]
    fn test_incremental_result_total() {
        let result = IncrementalResult {
            added: 3,
            modified: 2,
            removed: 1,
            ..Default::default()
        };
        assert_eq!(result.total_changed(), 6);
    }

    #[test]
    fn test_change_detection_logic() {
        // Simulate the change detection part without touching the filesystem
        let mut old = FileManifest::default();
        old.files.insert(
            "src/a.ts".into(),
            FileDigest {
                hash: "hash_a_v1".into(),
                size: 100,
                modified: 1000,
            },
        );
        old.files.insert(
            "src/b.ts".into(),
            FileDigest {
                hash: "hash_b".into(),
                size: 200,
                modified: 1000,
            },
        );
        old.files.insert(
            "src/deleted.ts".into(),
            FileDigest {
                hash: "hash_del".into(),
                size: 50,
                modified: 1000,
            },
        );

        let mut new = FileManifest::default();
        new.files.insert(
            "src/a.ts".into(),
            FileDigest {
                hash: "hash_a_v2".into(), // modified
                size: 110,
                modified: 2000,
            },
        );
        new.files.insert(
            "src/b.ts".into(),
            FileDigest {
                hash: "hash_b".into(), // unchanged
                size: 200,
                modified: 1000,
            },
        );
        new.files.insert(
            "src/new.ts".into(),
            FileDigest {
                hash: "hash_new".into(), // added
                size: 300,
                modified: 2000,
            },
        );

        let changes = diff_manifests(&old, &new);

        let added: Vec<_> = changes
            .iter()
            .filter(|c| matches!(c, FileChange::Added(_)))
            .collect();
        let modified: Vec<_> = changes
            .iter()
            .filter(|c| matches!(c, FileChange::Modified(_)))
            .collect();
        let removed: Vec<_> = changes
            .iter()
            .filter(|c| matches!(c, FileChange::Removed(_)))
            .collect();

        assert_eq!(added.len(), 1);
        assert_eq!(modified.len(), 1);
        assert_eq!(removed.len(), 1);
    }
}

#[cfg(test)]
mod watch_engine_tests {
    use super::*;
    use code_explorer_core::graph::types::NodeLabel;

    struct Sandbox {
        root: std::path::PathBuf,
    }

    impl Sandbox {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "code-explorer-incr-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(root.join(".codeexplorer")).unwrap();
            Self { root }
        }

        fn storage(&self) -> std::path::PathBuf {
            self.root.join(".codeexplorer")
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn remove(&self, rel: &str) {
            std::fs::remove_file(self.root.join(rel)).unwrap();
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Bring the graph and the manifest to a consistent starting state, the
    /// way `watch` does after its first full index.
    fn seed(sandbox: &Sandbox, graph: &mut KnowledgeGraph) {
        let files = phases::structure::walk_repository(&sandbox.root).unwrap();
        phases::structure::create_structure_nodes(graph, &files);
        let mut manifest = manifest::build_manifest_from_entries(&files);

        let mut docs = docs_phase::walk_documents(&sandbox.root).unwrap();
        if !docs.is_empty() {
            docs_phase::load_document_contents(&sandbox.root, &mut docs);
            let known: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();
            docs_phase::create_document_nodes(graph, &docs, &known);
            let owned: Vec<(String, std::path::PathBuf)> = docs
                .iter()
                .map(|d| (d.path.clone(), sandbox.root.join(&d.path)))
                .collect();
            let borrowed: Vec<(&str, &Path)> = owned
                .iter()
                .map(|(rel, abs)| (rel.as_str(), abs.as_path()))
                .collect();
            manifest
                .files
                .extend(manifest::build_manifest(&borrowed).files);
        }
        manifest::save_manifest(&manifest, &manifest::manifest_path(&sandbox.storage())).unwrap();
    }

    fn paths_in_graph(graph: &KnowledgeGraph) -> HashSet<String> {
        graph
            .iter_nodes()
            .map(|n| n.properties.file_path.clone())
            .collect()
    }

    #[tokio::test]
    async fn unchanged_caller_retains_call_after_callee_changes() {
        use code_explorer_core::graph::types::RelationshipType;
        let sandbox = Sandbox::new("incoming-call");
        sandbox.write("value.ts", "export function value() { return 1; }\n");
        sandbox.write(
            "client.ts",
            "import { value } from './value';\nexport function run() { return value(); }\n",
        );
        let opts = || crate::pipeline::PipelineOptions {
            skip_git: true,
            ..Default::default()
        };
        let mut graph = crate::pipeline::run_pipeline(&sandbox.root, None, opts())
            .await
            .unwrap()
            .graph;
        let files = phases::structure::walk_repository(&sandbox.root).unwrap();
        manifest::save_manifest(
            &manifest::build_manifest_from_entries(&files),
            &manifest::manifest_path(&sandbox.storage()),
        )
        .unwrap();
        let calls = |g: &KnowledgeGraph| -> HashSet<(String, String)> {
            g.iter_relationships()
                .filter(|r| r.rel_type == RelationshipType::Calls)
                .map(|r| (r.source_id.clone(), r.target_id.clone()))
                .collect()
        };
        assert!(calls(&graph).contains(&(
            "Function:client.ts:run".into(),
            "Function:value.ts:value".into()
        )));
        sandbox.write("value.ts", "export function value() { return 2; }\n");
        let update = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();
        let full = crate::pipeline::run_pipeline(&sandbox.root, None, opts())
            .await
            .unwrap()
            .graph;
        assert_eq!(calls(&graph), calls(&full));
        manifest::save_manifest(
            &update.new_manifest,
            &manifest::manifest_path(&sandbox.storage()),
        )
        .unwrap();
        sandbox.remove("value.ts");
        incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();
        let full = crate::pipeline::run_pipeline(&sandbox.root, None, opts())
            .await
            .unwrap()
            .graph;
        assert_eq!(calls(&graph), calls(&full));
    }

    #[test]
    fn a_deleted_source_file_leaves_no_node_and_no_empty_folder() {
        let sandbox = Sandbox::new("delete");
        sandbox.write("src/keep.rs", "pub fn keep() {}\n");
        sandbox.write("legacy/old.rs", "pub fn old() {}\n");
        let mut graph = KnowledgeGraph::new();
        seed(&sandbox, &mut graph);
        assert!(paths_in_graph(&graph).contains("legacy/old.rs"));
        assert!(paths_in_graph(&graph).contains("legacy"));

        sandbox.remove("legacy/old.rs");
        let result = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();

        assert_eq!(result.removed, 1);
        let paths = paths_in_graph(&graph);
        assert!(
            !paths.iter().any(|p| p.starts_with("legacy")),
            "a deleted file must leave neither its nodes nor its folder: {paths:?}"
        );
        assert!(paths.contains("src/keep.rs"));
        assert_eq!(result.folders_pruned, 1);
    }

    #[test]
    fn a_renamed_source_file_moves_instead_of_duplicating() {
        let sandbox = Sandbox::new("rename");
        sandbox.write("src/before.rs", "pub fn subject() {}\n");
        let mut graph = KnowledgeGraph::new();
        seed(&sandbox, &mut graph);

        std::fs::rename(
            sandbox.root.join("src/before.rs"),
            sandbox.root.join("src/after.rs"),
        )
        .unwrap();
        let result = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();

        assert_eq!(result.added, 1);
        assert_eq!(result.removed, 1);
        let paths = paths_in_graph(&graph);
        assert!(!paths.contains("src/before.rs"), "{paths:?}");
        assert!(paths.contains("src/after.rs"), "{paths:?}");
        // No relationship may still point at a node that is gone.
        let ids: HashSet<&str> = graph.iter_nodes().map(|n| n.id.as_str()).collect();
        for rel in graph.iter_relationships() {
            assert!(
                ids.contains(rel.source_id.as_str()),
                "dangling source {rel:?}"
            );
            assert!(
                ids.contains(rel.target_id.as_str()),
                "dangling target {rel:?}"
            );
        }
    }

    #[test]
    fn a_deleted_document_leaves_no_section_node() {
        let sandbox = Sandbox::new("doc-delete");
        sandbox.write("chapters/one.md", "# Chapter one\n\nbody\n");
        sandbox.write("chapters/two.md", "# Chapter two\n\nbody\n");
        let mut graph = KnowledgeGraph::new();
        seed(&sandbox, &mut graph);
        let sections = |g: &KnowledgeGraph| -> Vec<String> {
            g.iter_nodes()
                .filter(|n| n.label == NodeLabel::Section)
                .map(|n| n.properties.name.clone())
                .collect()
        };
        assert_eq!(sections(&graph).len(), 2);

        sandbox.remove("chapters/one.md");
        let result = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();

        assert_eq!(result.removed, 1);
        assert_eq!(sections(&graph), vec!["Chapter two".to_string()]);
        assert!(!paths_in_graph(&graph).contains("chapters/one.md"));
    }

    #[test]
    fn an_edited_document_gets_its_new_headings() {
        let sandbox = Sandbox::new("doc-edit");
        sandbox.write("guide.md", "# Old title\n\nbody\n");
        let mut graph = KnowledgeGraph::new();
        seed(&sandbox, &mut graph);

        sandbox.write(
            "guide.md",
            "# New title\n\nbody\n\n## Added section\n\nmore\n",
        );
        let result = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();

        assert_eq!(result.modified, 1);
        assert_eq!(result.documents_updated, 1);
        let names: HashSet<String> = graph
            .iter_nodes()
            .filter(|n| n.label == NodeLabel::Section)
            .map(|n| n.properties.name.clone())
            .collect();
        assert!(names.contains("New title"), "{names:?}");
        assert!(names.contains("Added section"), "{names:?}");
        assert!(!names.contains("Old title"), "{names:?}");
    }

    #[test]
    fn watch_reindexes_document_added_after_last_deletion() {
        let sandbox = Sandbox::new("doc-readded");
        sandbox.write("guide.md", "# Old\n");
        sandbox.write(
            ".codeexplorer/analyze.json",
            r#"{"source_options":{"include_docs":true}}"#,
        );
        let mut graph = KnowledgeGraph::new();
        seed(&sandbox, &mut graph);
        sandbox.remove("guide.md");
        let update = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();
        manifest::save_manifest(
            &update.new_manifest,
            &manifest::manifest_path(&sandbox.storage()),
        )
        .unwrap();
        sandbox.write("new.md", "# NewTitle\n");
        let update = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();
        assert!(graph
            .iter_nodes()
            .any(|n| n.label == NodeLabel::Section && n.properties.name == "NewTitle"));
        manifest::save_manifest(
            &update.new_manifest,
            &manifest::manifest_path(&sandbox.storage()),
        )
        .unwrap();
        assert_eq!(
            crate::freshness::indexed_source_change_count(&sandbox.root),
            Some(0)
        );
    }

    #[test]
    fn source_change_preserves_document_links() {
        use code_explorer_core::graph::types::RelationshipType;
        let sandbox = Sandbox::new("doc-links");
        sandbox.write("src/main.rs", "fn main() {}\n");
        sandbox.write("guide.md", "# Guide\n[Other](other.md)\n");
        sandbox.write("other.md", "# Other\n");
        let mut graph = KnowledgeGraph::new();
        seed(&sandbox, &mut graph);
        let links = |g: &KnowledgeGraph| {
            g.iter_relationships()
                .filter(|r| {
                    r.rel_type == RelationshipType::Imports && r.source_id.contains("guide.md")
                })
                .count()
        };
        assert_eq!(links(&graph), 1);
        sandbox.write("src/main.rs", "fn main() { let x = 1; }\n");
        incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();
        assert_eq!(links(&graph), 1);
    }

    #[test]
    fn watch_keeps_saved_cli_exclusions() {
        let sandbox = Sandbox::new("saved-exclusions");
        sandbox.write("src/main.rs", "fn main() {}\n");
        sandbox.write("skip/hidden.rs", "fn hidden() {}\n");
        sandbox.write("skip/hidden.md", "# Hidden\n");
        sandbox.write("keep/allowed.rs", "fn allowed() {}\n");
        sandbox.write(".codeexplorer/analyze.json", r#"{"source_options":{"exclude_patterns":["skip","keep"],"include_patterns":["keep"],"include_docs":true}}"#);
        let rules = code_explorer_core::config::exclusions::ExclusionRules::from_parts(
            false,
            &["skip", "keep"],
            &["keep"],
        );
        let files = phases::structure::walk_repository_with(&sandbox.root, &rules).unwrap();
        let mut graph = KnowledgeGraph::new();
        phases::structure::create_structure_nodes(&mut graph, &files);
        manifest::save_manifest(
            &manifest::build_manifest_from_entries(&files),
            &manifest::manifest_path(&sandbox.storage()),
        )
        .unwrap();
        sandbox.write("src/main.rs", "fn main() { let n = 1; }\n");
        let update = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();
        assert_eq!(update.added, 0);
        assert!(!paths_in_graph(&graph)
            .iter()
            .any(|p| p.starts_with("skip/")));
        assert!(paths_in_graph(&graph).contains("keep/allowed.rs"));
    }

    #[test]
    fn a_code_repository_is_not_turned_into_a_prose_repository_by_watching_it() {
        let sandbox = Sandbox::new("no-doc-drift");
        sandbox.write("src/a.rs", "pub fn a() {}\n");
        sandbox.write("README.md", "# Readme\n\nbody\n");
        let mut graph = KnowledgeGraph::new();
        // Seed WITHOUT documents, as a code-only index would be.
        let files = phases::structure::walk_repository(&sandbox.root).unwrap();
        phases::structure::create_structure_nodes(&mut graph, &files);
        manifest::save_manifest(
            &manifest::build_manifest_from_entries(&files),
            &manifest::manifest_path(&sandbox.storage()),
        )
        .unwrap();

        sandbox.write("src/a.rs", "pub fn a() { let _ = 1; }\n");
        incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();

        assert!(
            !graph.iter_nodes().any(|n| n.label == NodeLabel::Section),
            "an index without documents must stay without documents"
        );
    }

    #[tokio::test]
    async fn watch_rebuilds_enrichments_like_full_pipeline() {
        use code_explorer_core::graph::types::RelationshipType;
        let sandbox = Sandbox::new("enrichment-parity");
        sandbox.write(
            "a.ts",
            "// TODO: keep this marker\nimport { middle } from './b';\nexport function handleRequest() { return middle(); }\n",
        );
        sandbox.write(
            "b.ts",
            "import { target } from './c';\nexport function middle() { return target(); }\n",
        );
        sandbox.write("c.ts", "export function target() { return 1; }\n");
        sandbox.write(
            "api.py",
            concat!(
                "from fastapi import FastAPI\napp = FastAPI()\n",
                "@app.get('/items')\ndef items():\n    return []\n",
            ),
        );
        let mut graph = crate::pipeline::run_pipeline(&sandbox.root, None, Default::default())
            .await
            .unwrap()
            .graph;
        seed(&sandbox, &mut graph);
        let nodes = |g: &KnowledgeGraph, label| {
            let mut names: Vec<_> = g
                .iter_nodes()
                .filter(|n| n.label == label)
                .map(|n| n.properties.name.clone())
                .collect();
            names.sort();
            names
        };
        let steps = |g: &KnowledgeGraph| {
            let mut edges: Vec<_> = g
                .iter_relationships()
                .filter(|e| e.rel_type == RelationshipType::StepInProcess)
                .map(|e| (e.source_id.clone(), e.target_id.clone()))
                .collect();
            edges.sort();
            edges
        };
        assert_eq!(nodes(&graph, NodeLabel::TodoMarker).len(), 1);
        assert!(!nodes(&graph, NodeLabel::ApiEndpoint).is_empty());
        assert_eq!(steps(&graph).len(), 3);
        // Edit, remove, then remove the last code file: no stale derived nodes.
        for action in 0..3 {
            match action {
                0 => sandbox.write("b.ts", "export function middle() { return 42; }\n"),
                1 => sandbox.remove("a.ts"),
                _ => {
                    sandbox.remove("b.ts");
                    sandbox.remove("c.ts");
                    sandbox.remove("api.py");
                }
            }
            let result = incremental_update(&sandbox.root, &sandbox.storage(), &mut graph).unwrap();
            let full = crate::pipeline::run_pipeline(&sandbox.root, None, Default::default())
                .await
                .unwrap()
                .graph;
            for label in [
                NodeLabel::TodoMarker,
                NodeLabel::ApiEndpoint,
                NodeLabel::Process,
            ] {
                assert_eq!(
                    nodes(&graph, label),
                    nodes(&full, label),
                    "phase {action}, {label:?}"
                );
            }
            assert_eq!(steps(&graph), steps(&full), "phase {action}, process steps");
            assert_eq!(
                graph.node_count(),
                full.node_count(),
                "phase {action}, all nodes"
            );
            assert_eq!(
                graph.relationship_count(),
                full.relationship_count(),
                "phase {action}, all edges"
            );
            manifest::save_manifest(
                &result.new_manifest,
                &manifest::manifest_path(&sandbox.storage()),
            )
            .unwrap();
        }
    }
}
