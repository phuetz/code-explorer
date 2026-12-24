use crate::manifest::FileManifest;
use code_explorer_core::storage::{git, repo_manager};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Sources changed less than this long before a check are always re-read.
const STAMP_MARGIN: Duration = Duration::from_secs(2);

/// A commit of agent integration files alone does not change the code graph.
/// Keep the indexed Git revision intact: history-based reports may still need
/// reanalysis. Unknown revisions or any other changed path stay conservative.
pub fn only_agent_integration_committed(repo_path: &Path, indexed: &str, head: &str) -> bool {
    if indexed == head {
        return false;
    }
    let Ok(output) = git::command(repo_path)
        .args(["diff", "--name-only", "-z", indexed, head, "--"])
        .output()
    else {
        return false;
    };
    if !output.status.success() || output.stdout.is_empty() {
        return false;
    }
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .all(|path| matches!(path, b"CLAUDE.md" | b"AGENTS.md" | b".mcp.json"))
}

/// Sources already found identical to the manifest. Long-lived callers (the
/// MCP server) keep one per repository so a clean index is not re-read and
/// re-hashed on every query; a fresh value checks every source.
#[derive(Default)]
pub struct VerifiedSources {
    manifest_stamp: Option<SourceStamp>,
    manifest: Option<FileManifest>,
    files: HashMap<String, SourceStamp>,
}

/// File identity and change times. On Unix the inode change time moves with
/// any write, even when a tool restores the modification time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(unix)]
    inode: u64,
}

impl SourceStamp {
    fn of(metadata: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            #[cfg(unix)]
            inode: metadata.ino(),
        }
    }

    /// Latest recorded change, or `None` when it cannot be known.
    fn latest_change(&self) -> Option<SystemTime> {
        #[cfg(unix)]
        {
            let (secs, nanos) = self.changed;
            let changed = SystemTime::UNIX_EPOCH
                + Duration::new(u64::try_from(secs).ok()?, u32::try_from(nanos).ok()?);
            Some(self.modified?.max(changed))
        }
        #[cfg(not(unix))]
        {
            self.modified
        }
    }
}

/// The state of every file an analysis of `repo_path` may read, configuration
/// included, and of its commit: two equal values mean an analysis made between
/// them has nothing to add. No content is read. `None` means it cannot be told.
///
/// The manifest does not answer that question: import resolution also reads
/// `tsconfig.json`, `package.json`, `go.mod` and others, which are not sources.
pub fn inputs_stamp(repo_path: &Path, storage: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};

    let saved: serde_json::Value = std::fs::read(storage.join("analyze.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let rules = crate::phases::structure::saved_exclusion_rules(repo_path, &saved);
    let mut state = vec![format!("commit {:?}", git::current_commit(repo_path))];
    for entry in crate::phases::structure::build_walker(repo_path, &rules) {
        let entry = entry.ok()?;
        if entry.file_type().is_some_and(|kind| kind.is_file()) {
            let stamp = SourceStamp::of(&entry.metadata().ok()?);
            state.push(format!("{:?} {stamp:?}", entry.path()));
        }
    }
    // Read by an analysis although the walk above does not reach them.
    let settings = repo_path.join(".codeexplorer");
    let apart = [settings.join("config"), settings.join("third-party.json")]
        .into_iter()
        .chain(crate::phases::imports::discover_ts_config_paths(repo_path));
    for path in apart {
        let stamp = std::fs::metadata(&path).ok().map(|m| SourceStamp::of(&m));
        state.push(format!("{path:?} {stamp:?}"));
    }
    state.sort();
    Some(format!("{:x}", Sha256::digest(state.join("\n"))))
}

/// Freshness concerns indexed sources, not the integration files installed
/// after `analyze`. Compare contents, including added and removed sources;
/// an already-dirty tree can be freshly indexed too.
pub fn indexed_sources_changed(repo_path: &Path) -> bool {
    indexed_sources_changed_with(repo_path, &mut VerifiedSources::default())
}

pub fn indexed_sources_changed_with(repo_path: &Path, verified: &mut VerifiedSources) -> bool {
    indexed_sources_changed_in(
        repo_path,
        &repo_manager::get_storage_path(repo_path),
        verified,
    )
}

/// Same check, skipping the read of sources whose stamp is unchanged since
/// they were last found identical. A source is remembered only when its last
/// change is older than the check by a safety margin, so a write landing in
/// the same timestamp tick as the read cannot be mistaken for no change.
pub fn indexed_sources_changed_in(
    repo_path: &Path,
    storage: &Path,
    verified: &mut VerifiedSources,
) -> bool {
    sources_changed_at(repo_path, storage, verified, SystemTime::now())
}

fn sources_changed_at(
    repo_path: &Path,
    storage: &Path,
    verified: &mut VerifiedSources,
    now: SystemTime,
) -> bool {
    source_change_count_at(repo_path, storage, verified, now, false).is_none_or(|count| count > 0)
}

/// Count changed sources against the index, not against HEAD. Untracked sources
/// obey the same exclusions as indexing. `None` means freshness is unprovable.
pub fn indexed_source_change_count(repo_path: &Path) -> Option<usize> {
    indexed_source_change_count_in(repo_path, &repo_manager::get_storage_path(repo_path))
}

pub fn indexed_source_change_count_in(repo_path: &Path, storage: &Path) -> Option<usize> {
    source_change_count_at(
        repo_path,
        storage,
        &mut VerifiedSources::default(),
        SystemTime::now(),
        true,
    )
}

fn source_change_count_at(
    repo_path: &Path,
    storage: &Path,
    verified: &mut VerifiedSources,
    now: SystemTime,
    count_all: bool,
) -> Option<usize> {
    use crate::{manifest, phases::structure};
    let manifest_file = manifest::manifest_path(storage);
    let stamp = std::fs::metadata(&manifest_file)
        .ok()
        .map(|metadata| SourceStamp::of(&metadata));
    if stamp.is_none() || stamp != verified.manifest_stamp {
        // A new or missing manifest invalidates everything verified against it.
        *verified = VerifiedSources::default();
        let Ok(Some(manifest)) = manifest::load_manifest(&manifest_file) else {
            return None;
        };
        verified.manifest = Some(manifest);
        verified.manifest_stamp = stamp;
    }
    let old = verified.manifest.as_ref()?;
    let trusted_before = now.checked_sub(STAMP_MARGIN);
    let saved = std::fs::read(storage.join("analyze.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok());
    let rules = saved
        .as_ref()
        .map(|options| structure::saved_exclusion_rules(repo_path, options))
        .unwrap_or_else(|| {
            code_explorer_core::config::exclusions::ExclusionRules::for_repo(repo_path)
        });
    let docs = crate::phases::docs::walk_documents_with(repo_path, &rules).ok()?;
    let code_count = structure::walk_repository_with(repo_path, &rules)
        .ok()?
        .len();
    let track_documents = saved
        .as_ref()
        .and_then(|s| s["source_options"]["include_docs"].as_bool())
        .unwrap_or_else(|| {
            (saved.as_ref().is_none_or(|s| s["source_options"].is_null())
                && old
                    .files
                    .keys()
                    .any(|p| crate::phases::docs::DocKind::from_path(p).is_some()))
                || crate::phases::docs::should_index_docs(code_count, docs.len())
        });
    // Boolean callers stop at the first difference; status counts the whole
    // scope. Use the indexer's filters/decoding and check removals at the end.
    let max_bytes = code_explorer_core::config::project::ProjectConfig::load(repo_path)
        .ingestion
        .max_file_size_bytes();
    let mut seen = 0usize;
    let mut changed = 0usize;
    for entry in structure::build_walker(repo_path, &rules) {
        let Ok(entry) = entry else {
            return None;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let path = entry.path();
        let Ok(relative) = path.strip_prefix(repo_path) else {
            return None;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        let Ok(metadata) = entry.metadata() else {
            return None;
        };
        let is_document =
            track_documents && crate::phases::docs::DocKind::from_path(&relative).is_some();
        if metadata.len() > max_bytes
            || (!is_document
                && crate::phases::file_type::detect_language_for_path(path, &relative).is_none())
        {
            continue;
        }
        if is_document && std::fs::read_to_string(path).is_err() {
            continue;
        }
        let Some(previous) = old.files.get(&relative) else {
            changed += 1;
            if !count_all {
                return Some(changed);
            }
            continue;
        };
        seen += 1;
        let current = SourceStamp::of(&metadata);
        if verified.files.get(&relative) == Some(&current) {
            continue;
        }
        let hash = if is_document {
            manifest::compute_hash(path).ok()?
        } else {
            let content = code_explorer_core::storage::text::read_text(path).ok()?;
            manifest::compute_hash_from_content(&content)
        };
        if hash != previous.hash {
            changed += 1;
            if !count_all {
                return Some(changed);
            }
            continue;
        }
        if current
            .latest_change()
            .zip(trusted_before)
            .is_some_and(|(latest, limit)| latest < limit)
        {
            verified.files.insert(relative, current);
        }
    }
    Some(changed + old.files.len() - seen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{manifest, phases::structure};

    fn indexed_repo(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("ce-freshness-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/app.js"), "function a() {}\n").unwrap();
        let entries = structure::walk_repository(&root).unwrap();
        let storage = repo_manager::get_storage_path(&root);
        manifest::save_manifest(
            &manifest::build_manifest_from_entries(&entries),
            &manifest::manifest_path(&storage),
        )
        .unwrap();
        root
    }

    #[cfg(unix)]
    #[test]
    fn verified_sources_still_detect_rewrites_keeping_size_and_mtime() {
        let repo = indexed_repo("rewrite");
        let later = SystemTime::now() + Duration::from_secs(60);
        let mut verified = VerifiedSources::default();
        assert!(!sources_changed_at(
            &repo,
            &repo.join(".codeexplorer"),
            &mut verified,
            later
        ));
        assert_eq!(verified.files.len(), 1);

        let file = repo.join("src/app.js");
        let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&file, "function b() {}\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert!(sources_changed_at(
            &repo,
            &repo.join(".codeexplorer"),
            &mut verified,
            later
        ));
        assert!(indexed_sources_changed(&repo));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn recently_changed_sources_are_not_remembered() {
        let repo = indexed_repo("recent");
        let mut verified = VerifiedSources::default();
        assert!(!indexed_sources_changed_with(&repo, &mut verified));
        assert!(verified.files.is_empty());
        std::fs::write(repo.join("src/app.js"), "function a() { return 1; }\n").unwrap();
        assert!(indexed_sources_changed_with(&repo, &mut verified));
        std::fs::remove_dir_all(&repo).unwrap();
    }
}
