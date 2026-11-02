use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;

use code_explorer_core::graph::KnowledgeGraph;

use crate::error::DbError;

// NOTE: Bincode serialization was attempted but is incompatible with the
// `#[serde(skip_serializing_if)]` attributes on NodeProperties (~40 fields).
// Bincode is a positional format and cannot handle conditionally skipped fields.
// Migrating to bincode would require either:
//   1. Removing all skip_serializing_if attributes (breaking JSON API output)
//   2. Creating separate Encode/Decode impls (bincode 2.x)
//   3. Using a map-based binary format like MessagePack (rmp-serde)
// For now, JSON serialization is retained for full serde compatibility.

fn snapshot_err(cause: String) -> DbError {
    DbError::CsvError {
        table: "snapshot".to_string(),
        cause,
    }
}

/// Save a KnowledgeGraph to a JSON snapshot file.
/// Uses serde_json for full compatibility with enum rename and skip attributes.
/// Writes a temporary file, then replaces the destination with a rename.
pub fn save_snapshot(graph: &KnowledgeGraph, path: &Path) -> Result<(), DbError> {
    code_explorer_core::storage::repo_manager::ensure_storage_not_linked(path)
        .map_err(|e| snapshot_err(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| snapshot_err(e.to_string()))?;
    }

    // Write to temporary file first to avoid data loss on partial write.
    //
    // Use a unique pid+nanosecond suffix so concurrent saves (e.g. the
    // desktop app and the CLI both touching the same repo, or two CLI
    // invocations from different shells) cannot collide on a single shared
    // `graph.tmp`. With a fixed temp name, both processes would race on
    // file creation and the loser could end up with a half-written or
    // foreign payload landing as the "atomic" snapshot.
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_path = path.with_extension(format!("tmp.{pid}.{nanos}"));
    let file = File::create(&temp_path)
        .map_err(|e| snapshot_err(format!("Failed to create temporary snapshot file: {e}")))?;

    let mut writer = BufWriter::new(file);
    serde_json::to_writer(&mut writer, graph).map_err(|e| snapshot_err(e.to_string()))?;

    // Explicit flush to ensure all data is written to the file
    writer
        .flush()
        .map_err(|e| snapshot_err(format!("Failed to flush snapshot data: {e}")))?;

    // Close the handle before rename (required on Windows).
    drop(writer);

    // std::fs::rename replaces an existing file on Unix and Windows. Keeping
    // the destination in place until that operation also rejects directories
    // without moving them aside or exposing a missing snapshot to readers.
    if let Err(e) = std::fs::rename(&temp_path, path) {
        // Best-effort cleanup so a failed rename doesn't leave behind a
        // growing pile of `.tmp.*` files in `.codeexplorer/` after interrupted
        // saves (e.g. full disk, permission errors on shared volumes).
        let _ = std::fs::remove_file(&temp_path);
        return Err(snapshot_err(format!(
            "Failed to finalize snapshot (rename): {e}"
        )));
    }

    Ok(())
}

/// Load a KnowledgeGraph from a JSON snapshot file.
pub fn load_snapshot(path: &Path) -> Result<KnowledgeGraph, DbError> {
    // An index behind a linked `.codeexplorer` is not this repository's: refuse
    // it before any command goes on to write next to it.
    code_explorer_core::storage::repo_manager::ensure_storage_not_linked(path)
        .map_err(|e| snapshot_err(e.to_string()))?;
    let file =
        File::open(path).map_err(|e| snapshot_err(format!("Failed to open snapshot: {e}")))?;
    let reader = BufReader::new(file);
    let graph: KnowledgeGraph = serde_json::from_reader(reader)
        .map_err(|e| snapshot_err(format!("Failed to deserialize snapshot: {e}")))?;
    Ok(graph)
}

/// Check if a snapshot exists.
pub fn snapshot_exists(path: &Path) -> bool {
    path.exists() && path.is_file()
}

/// Get the snapshot path for a repository's storage directory.
pub fn snapshot_path(storage_path: &Path) -> std::path::PathBuf {
    storage_path.join("graph.bin")
}

#[cfg(test)]
mod tests {
    use super::*;
    use code_explorer_core::graph::types::*;

    #[test]
    fn snapshot_replacement_preserves_files_and_refuses_directories() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ce-snapshot-replace-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("graph.bin");
        let graph = KnowledgeGraph::new();
        save_snapshot(&graph, &path).unwrap();
        save_snapshot(&graph, &path).unwrap();
        load_snapshot(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("keep.txt"), "keep").unwrap();
        assert!(save_snapshot(&graph, &path).is_err());
        assert_eq!(
            std::fs::read_to_string(path.join("keep.txt")).unwrap(),
            "keep"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_snapshot_roundtrip() {
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "Function:test.rs:foo".to_string(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "foo".to_string(),
                file_path: "test.rs".to_string(),
                start_line: Some(1),
                end_line: Some(10),
                ..Default::default()
            },
        });
        graph.add_node(GraphNode {
            id: "Function:test.rs:bar".to_string(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "bar".to_string(),
                file_path: "test.rs".to_string(),
                ..Default::default()
            },
        });
        graph.add_relationship(GraphRelationship {
            id: "calls_foo_bar".to_string(),
            source_id: "Function:test.rs:foo".to_string(),
            target_id: "Function:test.rs:bar".to_string(),
            rel_type: RelationshipType::Calls,
            confidence: 0.95,
            reason: "exact".to_string(),
            step: None,
        });

        let dir = std::env::temp_dir().join("code_explorer_snapshot_test");
        let path = dir.join("graph.bin");

        save_snapshot(&graph, &path).unwrap();
        assert!(snapshot_exists(&path));

        let loaded = load_snapshot(&path).unwrap();
        assert_eq!(loaded.node_count(), 2);
        assert_eq!(loaded.relationship_count(), 1);
        assert!(loaded.get_node("Function:test.rs:foo").is_some());
        assert!(loaded.get_node("Function:test.rs:bar").is_some());

        // Cleanup
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_behind_a_linked_storage_is_neither_read_nor_written() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("ce-snapshot-link-{}-{nonce}", std::process::id()));
        let outside = root.join("outside");
        std::fs::create_dir_all(root.join("repo")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        save_snapshot(&KnowledgeGraph::new(), &outside.join("graph.bin")).unwrap();
        let before = std::fs::read(outside.join("graph.bin")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("repo/.codeexplorer")).unwrap();
        let linked = root.join("repo/.codeexplorer/graph.bin");

        let loaded = load_snapshot(&linked);
        let saved = save_snapshot(&KnowledgeGraph::new(), &linked);
        let after = std::fs::read(outside.join("graph.bin")).unwrap();
        let entries = std::fs::read_dir(&outside).unwrap().count();
        let _ = std::fs::remove_dir_all(&root);

        assert!(loaded.is_err());
        assert!(saved.is_err());
        assert_eq!(before, after);
        assert_eq!(entries, 1);
    }
}
