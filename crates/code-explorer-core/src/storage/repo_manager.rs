use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

const CODE_EXPLORER_DIR: &str = ".codeexplorer";

/// Layout version of an on-disk index.
///
/// Stamped into `meta.json` by [`save_meta`] so `code-explorer doctor` can tell
/// "written by this build" from "written by an older build that predates the
/// stamp" (`schema_version: None`) or by a newer one.
pub const INDEX_SCHEMA_VERSION: u32 = 1;

// ─── Metadata Types ──────────────────────────────────────────────────────

/// Repository index metadata, stored in `.codeexplorer/meta.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoMeta {
    pub repo_path: String,
    pub last_commit: String,
    pub indexed_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<RepoStats>,
    /// Index layout version, stamped by [`save_meta`]. `None` for an index
    /// written before the stamp existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
}

/// Statistics about an indexed repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoStats {
    /// Source candidates excluded before parsing, grouped by provenance kind.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub excluded_sources: std::collections::BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nodes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edges: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub communities: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embeddings: Option<usize>,
    /// Prose documents indexed (Markdown, text, reStructuredText). `None` on
    /// an index written before prose indexing existed, `Some(0)` when prose
    /// was deliberately left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents: Option<usize>,
    /// Total wall-clock time of the last index, in milliseconds. Headline metric;
    /// the full per-phase breakdown lives in `.codeexplorer/metrics.json`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index_duration_ms: Option<u64>,
}

/// An entry in the global registry (~/.codeexplorer/registry.json).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryEntry {
    pub name: String,
    pub path: String,
    pub storage_path: String,
    pub indexed_at: String,
    pub last_commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<RepoStats>,
}

/// Public, path-redacted identifier for a registry entry.
///
/// Repository names are not guaranteed unique: a user can index two folders
/// named `code-explorer` from different parents. Browser clients need a stable
/// value to send back to the local server without exposing full filesystem
/// paths, so derive a short deterministic id from the canonical registry path.
pub fn registry_entry_id(entry: &RegistryEntry) -> String {
    repo_id_for_path(&entry.path)
}

/// Derive the same public id from a path string.
pub fn repo_id_for_path(path: &str) -> String {
    let normalized = normalize_repo_id_path(path);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("repo_{hash:016x}")
}

// ─── Path Helpers ────────────────────────────────────────────────────────

/// Get the `.codeexplorer` storage path for a repository.
pub fn get_storage_path(repo_path: &Path) -> PathBuf {
    repo_path
        .canonicalize()
        .unwrap_or_else(|_| repo_path.to_path_buf())
        .join(CODE_EXPLORER_DIR)
}

/// Get paths to key storage files.
pub struct StoragePaths {
    pub storage_path: PathBuf,
    pub lbug_path: PathBuf,
    pub meta_path: PathBuf,
    pub metrics_path: PathBuf,
}

/// `.codeexplorer` is created, written and cleaned by path throughout the
/// tools. A repository can ship it as a link, absolute or relative, to any
/// directory of the user: every index write and documentation cleanup would
/// then land there. Refuse a path whose `.codeexplorer` component is a link
/// or not a directory; a missing component is fine (it is created later).
///
/// This checks a pathname: a process of the same account that swaps the
/// directory for a link after the check is not stopped here. The
/// documentation tree, which is cleaned recursively, is instead replaced
/// beneath a retained descriptor (`DocumentationDir::replace_tree`).
pub fn ensure_storage_not_linked(path: &Path) -> std::io::Result<()> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if component.as_os_str() != CODE_EXPLORER_DIR {
            continue;
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "Refusing to use {}: the index directory is a link or not a directory",
                        current.display()
                    ),
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn get_storage_paths(repo_path: &Path) -> StoragePaths {
    let storage_path = get_storage_path(repo_path);
    StoragePaths {
        lbug_path: storage_path.join("lbug"),
        meta_path: storage_path.join("meta.json"),
        metrics_path: storage_path.join("metrics.json"),
        storage_path,
    }
}

// ─── Global Registry ─────────────────────────────────────────────────────

/// Get the global Code Explorer directory (~/.codeexplorer/).
pub fn get_global_dir() -> PathBuf {
    dirs_or_home().join(".codeexplorer")
}

/// Get the path to the global registry file.
pub fn get_global_registry_path() -> PathBuf {
    get_global_dir().join("registry.json")
}

/// Read the global registry. Returns empty vec if not found.
pub fn read_registry() -> Result<Vec<RegistryEntry>> {
    read_registry_from(&get_global_registry_path())
}

/// Read a registry file from an explicit path. Returns an empty vec when the
/// file does not exist yet.
///
/// Long-lived readers (the MCP server) need to re-read a specific registry
/// file to pick up repositories indexed after they started, and tests need to
/// point at a sandbox registry without mutating process-global environment
/// variables — both go through this function.
pub fn read_registry_from(path: &Path) -> Result<Vec<RegistryEntry>> {
    match std::fs::read_to_string(path) {
        Ok(raw) => {
            let entries: Vec<RegistryEntry> = serde_json::from_str(&raw)?;
            Ok(entries)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(CoreError::Io(e)),
    }
}

/// Write the global registry to disk atomically (temp file + rename).
///
/// Writing directly with `fs::write` leaves a window where the file is empty
/// or partially written if the process is interrupted, and gives no atomicity
/// guarantees against concurrent writers. The temp+rename pattern ensures
/// any reader either sees the old contents or the complete new contents.
pub fn write_registry(entries: &[RegistryEntry]) -> Result<()> {
    let dir = get_global_dir();
    std::fs::create_dir_all(&dir)?;
    let final_path = get_global_registry_path();
    let json = serde_json::to_string_pretty(entries)?;
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = dir.join(format!("registry.json.tmp.{pid}.{nanos}"));
    std::fs::write(&tmp_path, json)?;
    if let Err(e) = std::fs::rename(&tmp_path, &final_path) {
        // Best-effort cleanup of the orphaned temp file so interrupted writes
        // don't leak accumulating `.tmp.*` files in ~/.codeexplorer/ over time
        // (e.g. when the destination is locked on Windows or permission
        // changes mid-run).
        let _ = std::fs::remove_file(&tmp_path);
        return Err(CoreError::Io(e));
    }
    Ok(())
}

/// Acquire an exclusive sentinel-file lock around `op`. Retries briefly so
/// concurrent indexers serialize on the registry instead of clobbering each
/// other's writes. Times out after a few seconds and returns an error.
fn with_registry_lock<T>(op: impl FnOnce() -> Result<T>) -> Result<T> {
    let dir = get_global_dir();
    std::fs::create_dir_all(&dir)?;
    let lock_path = dir.join("registry.json.lock");

    let max_attempts = 50;
    let backoff_ms = 100;
    for attempt in 0..max_attempts {
        match std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&lock_path)
        {
            Ok(file) => {
                drop(file);
                let result = op();
                // Best-effort cleanup; tolerate races on Windows where another
                // process may have already removed the lock during recovery.
                let _ = std::fs::remove_file(&lock_path);
                return result;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // If the lock file is stale (older than 30s), reclaim it.
                if let Ok(meta) = std::fs::metadata(&lock_path) {
                    if let Ok(modified) = meta.modified() {
                        if let Ok(age) = std::time::SystemTime::now().duration_since(modified) {
                            if age.as_secs() > 30 {
                                let _ = std::fs::remove_file(&lock_path);
                                continue; // retry immediately after reclaiming stale lock
                            }
                        }
                    }
                }
                if attempt + 1 < max_attempts {
                    std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                    continue;
                }
                return Err(CoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "Registry lock contention: another Code Explorer process is updating the registry",
                )));
            }
            Err(e) => return Err(CoreError::Io(e)),
        }
    }
    Err(CoreError::Io(std::io::Error::other(
        "Registry lock acquisition exhausted",
    )))
}

/// Register (add or update) a repo in the global registry.
pub fn register_repo(repo_path: &Path, meta: &RepoMeta) -> Result<()> {
    let resolved = repo_path
        .canonicalize()
        .unwrap_or_else(|_| repo_path.to_path_buf());
    let name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();
    let storage_path = get_storage_path(&resolved);

    // Hold the lock across the read-modify-write so concurrent indexers
    // serialize instead of last-writer-wins clobbering each other.
    with_registry_lock(|| {
        let mut entries = read_registry()?;

        // Find existing entry by path (case-insensitive on Windows)
        let existing = entries.iter().position(|e| paths_equal(&e.path, &resolved));

        let entry = RegistryEntry {
            name: name.clone(),
            path: resolved.display().to_string(),
            storage_path: storage_path.display().to_string(),
            indexed_at: meta.indexed_at.clone(),
            last_commit: meta.last_commit.clone(),
            stats: meta.stats.clone(),
        };

        if let Some(idx) = existing {
            entries[idx] = entry;
        } else {
            entries.push(entry);
        }

        write_registry(&entries)
    })
}

/// Remove a repo from the global registry.
pub fn unregister_repo(repo_path: &Path) -> Result<()> {
    let resolved = repo_path
        .canonicalize()
        .unwrap_or_else(|_| repo_path.to_path_buf());
    with_registry_lock(|| {
        let mut entries = read_registry()?;
        entries.retain(|e| !paths_equal(&e.path, &resolved));
        write_registry(&entries)
    })
}

/// Check if a path has a Code Explorer index.
pub fn has_index(repo_path: &Path) -> bool {
    let paths = get_storage_paths(repo_path);
    paths.meta_path.is_file() && paths.storage_path.join("graph.bin").is_file()
}

/// Directory an index command should open for `start`.
///
/// Ancestors are visited from `start` upward. The first directory that
/// already has an index wins. Otherwise the first directory that is its own
/// Git root wins, and the walk stops: a nested clone without an index must
/// not be reported as the parent's index. With neither, `start` is returned.
///
/// A Git root is a `.git` file, directory or symlink. Git itself is not
/// spawned: a probe on every ancestor would be the wrong cost, and an empty
/// `.git` marker is enough to fence a nested checkout.
pub fn resolve_repo_root(start: &Path) -> PathBuf {
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    let mut current = start.clone();
    loop {
        if has_index(&current) {
            return current;
        }
        if own_git_root(&current) {
            return current;
        }
        match current.parent() {
            Some(parent) if parent != current => current = parent.to_path_buf(),
            _ => return start,
        }
    }
}

fn own_git_root(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join(".git")).is_ok()
}

/// Load metadata from an indexed repo.
pub fn load_meta(storage_path: &Path) -> Result<Option<RepoMeta>> {
    let meta_path = storage_path.join("meta.json");
    match std::fs::read_to_string(&meta_path) {
        Ok(raw) => {
            let meta: RepoMeta = serde_json::from_str(&raw)?;
            Ok(Some(meta))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CoreError::Io(e)),
    }
}

/// Save metadata to storage atomically (temp file + rename).
///
/// A direct `fs::write` leaves a window where readers can observe a partial
/// or empty `meta.json` if the process is interrupted, which can prevent the
/// repo from being recognised on the next launch. The temp+rename pattern
/// guarantees readers either see the previous contents or the complete new
/// contents.
pub fn save_meta(storage_path: &Path, meta: &RepoMeta) -> Result<()> {
    ensure_storage_not_linked(storage_path)?;
    std::fs::create_dir_all(storage_path)?;
    let meta_path = storage_path.join("meta.json");
    // The writer is always the current build, so stamp the current layout
    // version rather than trusting whatever the caller left in the struct.
    let stamped = RepoMeta {
        schema_version: Some(INDEX_SCHEMA_VERSION),
        ..meta.clone()
    };
    let json = serde_json::to_string_pretty(&stamped)?;
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = storage_path.join(format!("meta.json.tmp.{pid}.{nanos}"));
    std::fs::write(&tmp_path, json)?;
    if let Err(e) = std::fs::rename(&tmp_path, &meta_path) {
        // Best-effort cleanup of the orphaned temp file so a failed rename
        // (e.g. destination locked on Windows) does not leave stray
        // `.tmp.*` files accumulating in `.codeexplorer/`.
        let _ = std::fs::remove_file(&tmp_path);
        return Err(CoreError::Io(e));
    }
    Ok(())
}

/// Load detailed indexing metrics, if a `metrics.json` exists.
pub fn load_metrics(storage_path: &Path) -> Result<Option<crate::pipeline::types::IndexMetrics>> {
    let metrics_path = storage_path.join("metrics.json");
    match std::fs::read_to_string(&metrics_path) {
        Ok(raw) => Ok(Some(serde_json::from_str(&raw)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CoreError::Io(e)),
    }
}

/// Save detailed indexing metrics to `.codeexplorer/metrics.json` atomically
/// (temp file + rename — same rationale as [`save_meta`]).
pub fn save_metrics(
    storage_path: &Path,
    metrics: &crate::pipeline::types::IndexMetrics,
) -> Result<()> {
    ensure_storage_not_linked(storage_path)?;
    std::fs::create_dir_all(storage_path)?;
    let metrics_path = storage_path.join("metrics.json");
    let json = serde_json::to_string_pretty(metrics)?;
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = storage_path.join(format!("metrics.json.tmp.{pid}.{nanos}"));
    std::fs::write(&tmp_path, json)?;
    if let Err(e) = std::fs::rename(&tmp_path, &metrics_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(CoreError::Io(e));
    }
    Ok(())
}

// ─── Helpers ─────────────────────────────────────────────────────────────

/// Resolve the directory in which `.codeexplorer/` should live.
///
/// Order of resolution:
/// 1. **`CODE_EXPLORER_HOME`** — explicit override. The path is used as-is, with
///    `.codeexplorer` already implied (so `CODE_EXPLORER_HOME=D:\kit\data` makes the
///    global directory `D:\kit\data\.codeexplorer`). This is the portable-USB
///    mode: the launcher sets `CODE_EXPLORER_HOME=%~dp0data` and every read of
///    `~/.codeexplorer/` then resolves to the kit's own directory rather than
///    the operator's `%USERPROFILE%\.codeexplorer`.
/// 2. **`USERPROFILE`** (Windows) / **`HOME`** (other) — standard user home.
/// 3. The OS temporary directory on Windows, or `/tmp` on other platforms —
///    protects against panics if the environment is empty.
fn dirs_or_home() -> PathBuf {
    if let Ok(override_path) = std::env::var("CODE_EXPLORER_HOME") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/tmp"))
    }
}

fn paths_equal(a: &str, b: &Path) -> bool {
    let a_path = Path::new(a);
    let a_canon = a_path
        .canonicalize()
        .unwrap_or_else(|_| a_path.to_path_buf());
    let b_canon = b.canonicalize().unwrap_or_else(|_| b.to_path_buf());

    #[cfg(target_os = "windows")]
    {
        a_canon.to_string_lossy().to_lowercase() == b_canon.to_string_lossy().to_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        a_canon == b_canon
    }
}

fn normalize_repo_id_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    #[cfg(target_os = "windows")]
    {
        normalized.to_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        normalized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn missing_windows_profile_uses_temporary_directory() {
        const CHILD: &str = "CE_TEST_HOME_FALLBACK_CHILD";
        if std::env::var_os(CHILD).is_some() {
            assert_eq!(dirs_or_home(), std::env::temp_dir());
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "storage::repo_manager::tests::missing_windows_profile_uses_temporary_directory",
                "--exact",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env_remove("CODE_EXPLORER_HOME")
            .env_remove("USERPROFILE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn entry(path: &str) -> RegistryEntry {
        RegistryEntry {
            name: "code-explorer".to_string(),
            path: path.to_string(),
            storage_path: format!("{path}/.codeexplorer"),
            indexed_at: "2026-05-06T05:00:00Z".to_string(),
            last_commit: "unknown".to_string(),
            stats: None,
        }
    }

    #[test]
    fn registry_entry_id_is_stable_and_path_redacted() {
        let id = registry_entry_id(&entry("D:/Repos/code-explorer"));

        assert_eq!(id, registry_entry_id(&entry("D:/Repos/code-explorer")));
        assert!(id.starts_with("repo_"));
        assert!(!id.contains("Repos"));
        assert!(!id.contains("code-explorer"));
    }

    #[test]
    fn registry_entry_id_disambiguates_duplicate_names() {
        let first = registry_entry_id(&entry("D:/Repos/code-explorer"));
        let second = registry_entry_id(&entry("D:/Archive/code-explorer"));

        assert_ne!(first, second);
    }

    #[test]
    fn metrics_save_load_round_trip() {
        use crate::pipeline::types::{IndexMetrics, PhaseTiming};

        let dir = std::env::temp_dir().join(format!(
            "ce_metrics_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));

        // No metrics file yet → None.
        assert!(load_metrics(&dir).unwrap().is_none());

        let metrics = IndexMetrics {
            schema_version: 1,
            tool_version: "0.1.0".to_string(),
            indexed_at: "2026-06-21T00:00:00Z".to_string(),
            total_duration_ms: 1234,
            phases: vec![
                PhaseTiming {
                    name: "parsing".to_string(),
                    duration_ms: 1000,
                },
                PhaseTiming {
                    name: "calls".to_string(),
                    duration_ms: 234,
                },
            ],
            files: 10,
            nodes: 100,
            edges: 200,
            communities: 3,
            processes: 1,
            files_per_sec: 8.1,
            nodes_per_sec: 81.0,
        };

        save_metrics(&dir, &metrics).unwrap();
        let loaded = load_metrics(&dir).unwrap().expect("metrics should load");

        assert_eq!(loaded.total_duration_ms, 1234);
        assert_eq!(loaded.phases.len(), 2);
        assert_eq!(loaded.phases[0].name, "parsing");
        assert_eq!(loaded.nodes, 100);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn storage_directory_that_is_a_link_is_refused() {
        let root = std::env::temp_dir().join(format!("ce-storage-link-{}", uuid::Uuid::new_v4()));
        let outside = root.join("outside");
        std::fs::create_dir_all(root.join("real/.codeexplorer")).unwrap();
        std::fs::create_dir_all(root.join("absent")).unwrap();
        std::fs::create_dir_all(root.join("file")).unwrap();
        std::fs::create_dir_all(root.join("linked")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("file/.codeexplorer"), "x").unwrap();
        std::os::unix::fs::symlink("../outside", root.join("linked/.codeexplorer")).unwrap();
        let check = |repo: &str| {
            ensure_storage_not_linked(&root.join(repo).join(".codeexplorer/graph.bin"))
        };

        assert!(check("real").is_ok());
        assert!(check("absent").is_ok());
        assert!(check("file").is_err());
        assert!(check("linked").is_err());
        let meta = RepoMeta {
            repo_path: "x".to_string(),
            last_commit: "c".to_string(),
            indexed_at: "t".to_string(),
            stats: None,
            schema_version: None,
        };
        assert!(save_meta(&root.join("linked/.codeexplorer"), &meta).is_err());
        let written: Vec<_> = std::fs::read_dir(&outside).unwrap().flatten().collect();
        let _ = std::fs::remove_dir_all(&root);
        assert!(written.is_empty(), "save_meta wrote through the link");
    }
}
