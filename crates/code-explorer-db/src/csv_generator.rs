//! Streaming CSV generation from a KnowledgeGraph.
//!
//! Produces one CSV file per node label and one for CodeRelation edges.
//! RFC 4180 compliant output via the `csv` crate. Includes LRU caching
//! for source file content, binary detection, UTF-8 sanitization, and
//! content truncation.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lru::LruCache;
use tracing::warn;

use code_explorer_core::graph::types::{GraphNode, NodeLabel};
use code_explorer_core::graph::KnowledgeGraph;

use crate::error::{DbError, Result};

/// Maximum characters for symbol content (Function, Class, etc.)
const SYMBOL_CONTENT_MAX: usize = 5000;
/// Maximum characters for file content
const FILE_CONTENT_MAX: usize = 10000;
/// Bound retained source text during CSV export (separate from the graph).
const FILE_CACHE_CAPACITY: usize = 3000;
const FILE_CACHE_BYTE_BUDGET: usize = 128 * 1024 * 1024;
/// Number of rows to buffer before flushing to disk
const FLUSH_INTERVAL: usize = 500;
/// Threshold: if more than 10% of bytes are non-printable, treat as binary
const BINARY_THRESHOLD: f64 = 0.10;

/// Check if content is likely binary (>10% non-printable characters).
fn is_binary_content(data: &[u8]) -> bool {
    if data.is_empty() {
        return false;
    }
    let non_printable = data
        .iter()
        .filter(|&&b| {
            // Allow tab, newline, carriage return
            b < 0x20 && b != b'\t' && b != b'\n' && b != b'\r'
        })
        .count();
    (non_printable as f64 / data.len() as f64) > BINARY_THRESHOLD
}

/// Sanitize a string for CSV output: remove null bytes and control characters
/// (except tab/newline/CR), and ensure valid UTF-8.
fn sanitize_utf8(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            // Keep printable chars, tab, newline, CR
            c == '\t' || c == '\n' || c == '\r' || (c >= ' ' && c != '\x7f')
        })
        .collect()
}

/// Truncate content to the specified max length, respecting char boundaries.
fn truncate_content(s: &str, max_len: usize) -> &str {
    if s.len() <= max_len {
        return s;
    }
    // Find the last char boundary at or before max_len
    let mut end = max_len;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Source file content cache with LRU eviction.
struct CachedFile {
    text: String,
    lines: Vec<(usize, usize)>,
}

impl CachedFile {
    fn new(text: String) -> Self {
        // Match `str::lines`: split at LF, drop a preceding CR, and do not
        // expose an extra empty line after a trailing LF.
        let mut lines = Vec::new();
        let bytes = text.as_bytes();
        let mut start = 0;
        for (index, &byte) in bytes.iter().enumerate() {
            if byte == b'\n' {
                let end = if index > start && bytes[index - 1] == b'\r' {
                    index - 1
                } else {
                    index
                };
                lines.push((start, end));
                start = index + 1;
            }
        }
        if start < bytes.len() {
            lines.push((start, bytes.len()));
        }
        Self { text, lines }
    }

    fn retained_bytes(&self) -> usize {
        self.text.capacity() + self.lines.capacity() * std::mem::size_of::<(usize, usize)>()
    }
}

struct FileContentCache {
    cache: LruCache<PathBuf, Option<CachedFile>>,
    bytes: usize,
    peak_bytes: usize,
    evictions: usize,
}

impl FileContentCache {
    fn new() -> Self {
        Self {
            cache: LruCache::new(std::num::NonZeroUsize::new(FILE_CACHE_CAPACITY).unwrap()),
            bytes: 0,
            peak_bytes: 0,
            evictions: 0,
        }
    }

    /// Read file content, returning None for binary files or read errors.
    fn get_content(&mut self, file_path: &Path) -> Option<&CachedFile> {
        if !self.cache.contains(file_path) {
            let result = match std::fs::read(file_path) {
                Ok(bytes) => {
                    if is_binary_content(&bytes) {
                        None
                    } else {
                        String::from_utf8(bytes)
                            .ok()
                            .map(|s| CachedFile::new(sanitize_utf8(&s)))
                    }
                }
                Err(_) => None,
            };

            if self.cache.len() == FILE_CACHE_CAPACITY {
                self.evict_lru();
            }
            self.bytes += result.as_ref().map_or(0, CachedFile::retained_bytes);
            self.cache.put(file_path.to_path_buf(), result);
            while self.bytes > FILE_CACHE_BYTE_BUDGET {
                self.evict_lru();
            }
            self.peak_bytes = self.peak_bytes.max(self.bytes);
        }
        self.cache.get(file_path).and_then(Option::as_ref)
    }

    fn evict_lru(&mut self) {
        if let Some((_, old)) = self.cache.pop_lru() {
            self.bytes -= old.as_ref().map_or(0, CachedFile::retained_bytes);
            self.evictions += 1;
        }
    }
}

/// Extract the source content for a node from the file system, applying
/// line range extraction and truncation.
fn extract_node_content(
    node: &GraphNode,
    repo_root: &Path,
    cache: &mut FileContentCache,
) -> String {
    // Folders never have readable content — bail before touching the cache.
    // The previous order called `cache.get_content` (which `fs::read`s the
    // path) on a directory first, which always errored, returned `None`,
    // and short-circuited at `return String::new()` below — so the Folder
    // branch further down was unreachable dead code and every Folder node
    // produced a spurious filesystem read error. Handle Folder explicitly
    // first.
    if node.label == NodeLabel::Folder {
        return String::new();
    }

    let file_path = repo_root.join(&node.properties.file_path);
    let cached = match cache.get_content(&file_path) {
        Some(c) => c,
        None => return String::new(),
    };

    let max_len = if node.label == NodeLabel::File {
        FILE_CONTENT_MAX
    } else {
        SYMBOL_CONTENT_MAX
    };

    // For files, return the whole (truncated) content
    if node.label == NodeLabel::File {
        return truncate_content(&cached.text, max_len).to_string();
    }

    // For symbols with line ranges, extract the relevant slice
    let start = node.properties.start_line.unwrap_or(1).max(1) as usize;
    let end = node.properties.end_line.unwrap_or(u32::MAX) as usize;

    if start > cached.lines.len() {
        return String::new();
    }

    let slice_start = start - 1;
    let slice_end = end.min(cached.lines.len());
    // Guard against malformed line ranges where end < start (e.g. corrupted
    // snapshot data or a future parser bug). `lines[4..3]` would panic with
    // "slice index starts at 4 but ends at 3", crashing CSV generation for
    // an entire node label table.
    if slice_start >= slice_end {
        return String::new();
    }
    let mut extracted = String::new();
    let mut first = true;
    for &(from, to) in &cached.lines[slice_start..slice_end] {
        if !first {
            extracted.push('\n');
        }
        first = false;
        extracted.push_str(&cached.text[from..to]);
        if extracted.len() >= max_len {
            break;
        }
    }
    truncate_content(&extracted, max_len).to_string()
}

/// Generate all CSV files for nodes and relationships from a KnowledgeGraph.
///
/// Creates one CSV per node label (e.g., `Function.csv`, `Class.csv`) and
/// one `CodeRelation.csv` for edges. Files are written to `output_dir`.
/// A previous export's CSV for a label that this graph no longer contains
/// is removed, so `analyze --force` cannot leave a stale `ApiEndpoint.csv`.
///
/// Returns the paths of all generated CSV files.
pub fn generate_all_csvs(
    graph: &KnowledgeGraph,
    repo_root: &Path,
    output_dir: &Path,
) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(output_dir).map_err(|e| DbError::CsvError {
        table: "output_dir".into(),
        cause: e.to_string(),
    })?;

    let mut generated = Vec::new();

    // Group nodes by label
    let node_csvs = generate_node_csvs(graph, repo_root, output_dir)?;
    generated.extend(node_csvs);

    let rel_csv = generate_relation_csv(graph, output_dir)?;
    generated.push(rel_csv);

    remove_csvs_of_absent_node_types(output_dir, &generated)?;

    Ok(generated)
}

/// Drop `{Label}.csv` files whose label is absent from this export.
///
/// Only a stem that is a known [`NodeLabel`] is removed. `CodeRelation.csv`
/// and anything that is not a node-type table stay.
fn remove_csvs_of_absent_node_types(output_dir: &Path, written: &[PathBuf]) -> Result<()> {
    use std::collections::HashSet;
    use std::ffi::OsString;

    let written_names: HashSet<OsString> = written
        .iter()
        .filter_map(|path| path.file_name().map(|name| name.to_os_string()))
        .collect();

    let entries = std::fs::read_dir(output_dir).map_err(|e| DbError::CsvError {
        table: "output_dir".into(),
        cause: e.to_string(),
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| DbError::CsvError {
            table: "output_dir".into(),
            cause: e.to_string(),
        })?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name() else {
            continue;
        };
        if written_names.contains(name) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if NodeLabel::from_str_label(stem).is_none() {
            continue;
        }
        std::fs::remove_file(&path).map_err(|e| DbError::CsvError {
            table: stem.to_string(),
            cause: e.to_string(),
        })?;
    }
    Ok(())
}

/// Generate one CSV file per node label from the knowledge graph.
pub fn generate_node_csvs(
    graph: &KnowledgeGraph,
    repo_root: &Path,
    output_dir: &Path,
) -> Result<Vec<PathBuf>> {
    // Group nodes by label string
    let mut by_label: HashMap<String, Vec<&GraphNode>> = HashMap::new();
    for node in graph.iter_nodes() {
        by_label
            .entry(node.label.as_str().to_string())
            .or_default()
            .push(node);
    }

    let mut cache = FileContentCache::new();
    let mut generated = Vec::new();

    for (label, nodes) in &by_label {
        let csv_path = output_dir.join(format!("{label}.csv"));
        let file = std::fs::File::create(&csv_path).map_err(|e| DbError::CsvError {
            table: label.clone(),
            cause: e.to_string(),
        })?;
        let mut writer = csv::WriterBuilder::new()
            .has_headers(true)
            .from_writer(std::io::BufWriter::new(file));

        // Write header
        writer
            .write_record([
                "id",
                "name",
                "filePath",
                "content",
                "startLine",
                "endLine",
                "language",
                "isExported",
            ])
            .map_err(|e| DbError::CsvError {
                table: label.clone(),
                cause: e.to_string(),
            })?;

        let mut rows_since_flush = 0;

        for node in nodes {
            let content = extract_node_content(node, repo_root, &mut cache);
            let start_line = node
                .properties
                .start_line
                .map(|v| v.to_string())
                .unwrap_or_default();
            let end_line = node
                .properties
                .end_line
                .map(|v| v.to_string())
                .unwrap_or_default();
            let language = node
                .properties
                .language
                .map(|l| l.as_str().to_string())
                .unwrap_or_default();
            let is_exported = node
                .properties
                .is_exported
                .map(|b| if b { "true" } else { "false" })
                .unwrap_or("false")
                .to_string();

            writer
                .write_record([
                    &node.id,
                    &node.properties.name,
                    &node.properties.file_path,
                    &content,
                    &start_line,
                    &end_line,
                    &language,
                    &is_exported,
                ])
                .map_err(|e| DbError::CsvError {
                    table: label.clone(),
                    cause: e.to_string(),
                })?;

            rows_since_flush += 1;
            if rows_since_flush >= FLUSH_INTERVAL {
                writer.flush().map_err(|e| DbError::CsvError {
                    table: label.clone(),
                    cause: e.to_string(),
                })?;
                rows_since_flush = 0;
            }
        }

        writer.flush().map_err(|e| DbError::CsvError {
            table: label.clone(),
            cause: e.to_string(),
        })?;

        generated.push(csv_path);
    }

    tracing::info!(
        cache_peak_bytes = cache.peak_bytes,
        cache_evictions = cache.evictions,
        cache_budget_bytes = FILE_CACHE_BYTE_BUDGET,
        "CSV source cache complete"
    );
    Ok(generated)
}

/// Generate the CodeRelation CSV from graph relationships.
pub fn generate_relation_csv(graph: &KnowledgeGraph, output_dir: &Path) -> Result<PathBuf> {
    let csv_path = output_dir.join("CodeRelation.csv");
    let file = std::fs::File::create(&csv_path).map_err(|e| DbError::CsvError {
        table: "CodeRelation".into(),
        cause: e.to_string(),
    })?;
    let mut writer = csv::WriterBuilder::new()
        .has_headers(true)
        .from_writer(std::io::BufWriter::new(file));

    writer
        .write_record(["from", "to", "type", "confidence", "reason", "step"])
        .map_err(|e| DbError::CsvError {
            table: "CodeRelation".into(),
            cause: e.to_string(),
        })?;

    let mut rows_since_flush = 0;

    graph.for_each_relationship(|rel| {
        let confidence = format!("{:.4}", rel.confidence);
        let step = rel.step.map(|s| s.to_string()).unwrap_or_default();
        let reason = sanitize_utf8(&rel.reason);

        if let Err(e) = writer.write_record([
            &rel.source_id,
            &rel.target_id,
            rel.rel_type.as_str(),
            &confidence,
            &reason,
            &step,
        ]) {
            warn!("Failed to write relation row: {e}");
        }

        rows_since_flush += 1;
        if rows_since_flush >= FLUSH_INTERVAL {
            let _ = writer.flush();
            rows_since_flush = 0;
        }
    });

    writer.flush().map_err(|e| DbError::CsvError {
        table: "CodeRelation".into(),
        cause: e.to_string(),
    })?;

    Ok(csv_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_binary_content() {
        assert!(!is_binary_content(b"Hello, world!\n"));
        assert!(!is_binary_content(b"fn main() {\n\tprintln!(\"hi\");\n}"));
        // More than 10% null bytes => binary
        let mut data = vec![0u8; 20];
        data.extend_from_slice(b"some text here");
        assert!(is_binary_content(&data));
        assert!(!is_binary_content(b""));
    }

    #[test]
    fn test_sanitize_utf8() {
        assert_eq!(sanitize_utf8("hello\x00world"), "helloworld");
        assert_eq!(sanitize_utf8("tab\there"), "tab\there");
        assert_eq!(sanitize_utf8("line\nbreak"), "line\nbreak");
        assert_eq!(sanitize_utf8("bell\x07ring"), "bellring");
    }

    #[test]
    fn test_truncate_content() {
        let s = "abcdefghij";
        assert_eq!(truncate_content(s, 5), "abcde");
        assert_eq!(truncate_content(s, 100), "abcdefghij");
        // Multi-byte: ensure we don't split a character
        let emoji = "Hello 🌍 world";
        let truncated = truncate_content(emoji, 8);
        assert!(truncated.len() <= 8);
        // Should be valid UTF-8
        assert!(std::str::from_utf8(truncated.as_bytes()).is_ok());
    }

    #[test]
    fn cached_line_ranges_match_string_lines() {
        for text in ["", "\n", "\nfirst\n", "α\r\nβ\n\r", "last\r"] {
            let cached = CachedFile::new(text.to_string());
            let indexed: Vec<&str> = cached
                .lines
                .iter()
                .map(|&(start, end)| &cached.text[start..end])
                .collect();
            assert_eq!(indexed, text.lines().collect::<Vec<_>>());
        }
    }

    #[test]
    fn test_extract_node_content_inverted_range() {
        use code_explorer_core::graph::types::{GraphNode, NodeProperties};

        // Create a temp file with known content
        let tmp_dir = std::env::temp_dir().join("code_explorer_csv_test_inverted");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let file_name = "src.txt";
        let file_path = tmp_dir.join(file_name);
        std::fs::write(&file_path, "line1\nline2\nline3\nline4\nline5\n").unwrap();

        // Malformed node: end_line (3) < start_line (5) — would have panicked
        // before the slice_start >= slice_end guard in extract_node_content.
        let mut node = GraphNode {
            id: "Function:src.txt:bad".into(),
            label: NodeLabel::Function,
            properties: NodeProperties::default(),
        };
        node.properties.name = "bad".into();
        node.properties.file_path = file_name.into();
        node.properties.start_line = Some(5);
        node.properties.end_line = Some(3);

        let mut cache = FileContentCache::new();
        // Must not panic, must return empty string
        let content = extract_node_content(&node, &tmp_dir, &mut cache);
        assert_eq!(content, "");

        // Also test the original happy path still works
        node.properties.start_line = Some(2);
        node.properties.end_line = Some(4);
        let content = extract_node_content(&node, &tmp_dir, &mut cache);
        assert_eq!(content, "line2\nline3\nline4");

        // Cleanup
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn export_removes_csv_of_a_node_type_absent_from_the_graph() {
        let dir = std::env::temp_dir().join(format!(
            "ce-csv-stale-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let stale = dir.join("ApiEndpoint.csv");
        std::fs::write(
            &stale,
            "id,name,filePath,content,startLine,endLine,language,isExported\n\
             ApiEndpoint:ANY:/login,ANY /login,urls.py,,1,1,python,false\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "keep\n").unwrap();

        let graph = KnowledgeGraph::new();
        generate_all_csvs(&graph, &dir, &dir).expect("export");

        assert!(
            !stale.exists(),
            "a node type absent from the graph must not leave its CSV"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("notes.txt")).unwrap(),
            "keep\n"
        );
        assert!(dir.join("CodeRelation.csv").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
