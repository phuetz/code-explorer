//! SFD draft workflow helpers shared between the desktop chat (Tauri) and
//! the HTTP MCP transport (chat-ui, agents).
//!
//! Three operations:
//! - [`list_pages`] enumerates `.codeexplorer/docs/modules/*.md` plus drafts
//!   under `_drafts/`, so a caller knows what already exists before writing.
//! - [`write_draft`] writes Markdown into `_drafts/`, never into the live
//!   `modules/` tree. Path traversal is rejected so a misbehaving LLM cannot
//!   write outside the drafts directory.
//! - [`validate_draft`] runs the full pre-delivery linter against either the
//!   whole docs tree or a sub-path (typically `_drafts`), returning the same
//!   structured `ValidationReport` the CLI `validate-docs` command emits.
//!
//! The desktop tool implementations were inlined in `chat.rs:589-767` until
//! P1.1.b — extracting them here so a single call path serves both UIs.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

use crate::validator::{self, ValidationReport};

/// Enumeration of the existing module pages and in-progress drafts under a
/// repo's `.codeexplorer/docs/` tree.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SfdPagesList {
    /// File names (e.g. `dossiers.md`) under `.codeexplorer/docs/modules/`.
    pub pages: Vec<String>,
    /// File names under `.codeexplorer/docs/_drafts/`.
    pub drafts: Vec<String>,
    /// Absolute path of the docs dir that was inspected, for context.
    pub docs_dir: PathBuf,
    /// True if the docs directory does not exist yet (caller should
    /// suggest running `code-explorer generate docs`).
    pub missing: bool,
}

/// Outcome of a successful draft write.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftWritten {
    /// Absolute path of the written `.md` file.
    pub path: PathBuf,
    /// Byte size of the content written.
    pub bytes: usize,
}

/// Walk `.codeexplorer/docs/modules/` and `.codeexplorer/docs/_drafts/` and return
/// the sorted list of `.md` file names. The returned struct also flags the
/// "no docs yet" case so callers can surface a friendly hint.
pub fn list_pages(repo_path: &Path) -> SfdPagesList {
    let docs_dir = repo_path.join(".codeexplorer").join("docs");
    if !docs_dir.exists() {
        return SfdPagesList {
            docs_dir,
            missing: true,
            ..Default::default()
        };
    }

    let mut pages = collect_md_filenames(&docs_dir.join("modules"));
    let mut drafts = collect_md_filenames(&docs_dir.join("_drafts"));
    pages.sort();
    drafts.sort();

    SfdPagesList {
        pages,
        drafts,
        docs_dir,
        missing: false,
    }
}

fn collect_md_filenames(dir: &Path) -> Vec<String> {
    if !dir.exists() {
        return Vec::new();
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };
    entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("md") {
                return None;
            }
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_string())
        })
        .collect()
}

/// Write Markdown into `<repo>/.codeexplorer/docs/_drafts/<page>` atomically
/// (write to `.tmp` then rename, so a partial flush never leaves a half-
/// written `.md` for the validator to choke on).
///
/// `page` must be a bare file name (e.g. `dossiers.md`). Path traversal,
/// backslashes, leading slashes and empty names are rejected — drafts must
/// land inside the drafts directory, never anywhere else on disk.
pub fn write_draft(repo_path: &Path, page: &str, content: &str) -> Result<DraftWritten> {
    let trimmed = page.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('\\')
        || trimmed.starts_with('/')
    {
        return Err(anyhow!(
            "invalid page name '{}' (no '..', '\\', leading '/', or empty)",
            page
        ));
    }
    let drafts_dir = repo_path.join(".codeexplorer").join("docs").join("_drafts");
    std::fs::create_dir_all(&drafts_dir)
        .with_context(|| format!("create drafts dir: {}", drafts_dir.display()))?;
    // The canonical drafts directory is the trust root (the owner may relocate
    // `_drafts` itself with a symlink); nothing below it may resolve elsewhere.
    // A repository that gets indexed can ship symlinks under `.codeexplorer/`,
    // and `page` comes from MCP clients, so a name like `link/x.md` must not be
    // allowed to write through `link` to another directory.
    let drafts_root = drafts_dir
        .canonicalize()
        .with_context(|| format!("resolve drafts dir: {}", drafts_dir.display()))?;
    let requested = drafts_root.join(trimmed);
    let parent = requested
        .parent()
        .ok_or_else(|| anyhow!("invalid page name '{}'", page))?
        .canonicalize()
        .with_context(|| format!("resolve draft directory for '{}'", page))?;
    if !parent.starts_with(&drafts_root) {
        return Err(anyhow!(
            "invalid page name '{}' (resolves outside the drafts directory)",
            page
        ));
    }
    let file_name = requested
        .file_name()
        .ok_or_else(|| anyhow!("invalid page name '{}'", page))?;
    let target = parent.join(file_name);
    let tmp = target.with_extension("md.tmp");
    // `remove_file` drops a planted symlink itself (not what it points to) and
    // `create_new` (O_EXCL) never follows one, so the temporary file is always
    // a fresh regular file inside the drafts directory.
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("clear stale tmp: {}", tmp.display())),
    }
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .with_context(|| format!("write draft tmp: {}", tmp.display()))?;
        file.write_all(content.as_bytes())
            .with_context(|| format!("write draft tmp: {}", tmp.display()))?;
    }
    std::fs::rename(&tmp, &target)
        .with_context(|| format!("rename {} -> {}", tmp.display(), target.display()))?;
    Ok(DraftWritten {
        path: target,
        bytes: content.len(),
    })
}

/// Run the validator against `<repo>/.codeexplorer/docs/` (when `sub_path` is
/// empty) or against a sub-directory like `_drafts`.
///
/// `sub_path` is sandboxed: `..` and absolute paths are rejected so callers
/// can pass it straight from untrusted LLM output.
pub fn validate_draft(repo_path: &Path, sub_path: &str) -> Result<ValidationReport> {
    let docs_dir = if sub_path.is_empty() {
        repo_path.join(".codeexplorer").join("docs")
    } else {
        if sub_path.contains("..") || sub_path.starts_with('/') || sub_path.starts_with('\\') {
            return Err(anyhow!(
                "invalid path '{}' (no '..' or absolute paths)",
                sub_path
            ));
        }
        repo_path.join(".codeexplorer").join("docs").join(sub_path)
    };
    validator::validate(&docs_dir, &repo_path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn list_pages_missing_docs_returns_missing_flag() {
        let tmp = TempDir::new().unwrap();
        let result = list_pages(tmp.path());
        assert!(result.missing);
        assert!(result.pages.is_empty());
        assert!(result.drafts.is_empty());
    }

    #[test]
    fn list_pages_returns_sorted_md_names() {
        let tmp = TempDir::new().unwrap();
        let modules = tmp.path().join(".codeexplorer/docs/modules");
        let drafts = tmp.path().join(".codeexplorer/docs/_drafts");
        std::fs::create_dir_all(&modules).unwrap();
        std::fs::create_dir_all(&drafts).unwrap();
        std::fs::write(modules.join("z.md"), "").unwrap();
        std::fs::write(modules.join("a.md"), "").unwrap();
        std::fs::write(modules.join("ignore.txt"), "").unwrap();
        std::fs::write(drafts.join("b.md"), "").unwrap();
        let result = list_pages(tmp.path());
        assert!(!result.missing);
        assert_eq!(result.pages, vec!["a.md", "z.md"]);
        assert_eq!(result.drafts, vec!["b.md"]);
    }

    #[test]
    fn write_draft_rejects_path_traversal() {
        let tmp = TempDir::new().unwrap();
        for bad in ["../escape.md", "../../etc/passwd", "/abs.md", "  ", ""] {
            let err = write_draft(tmp.path(), bad, "x").unwrap_err();
            assert!(
                err.to_string().contains("invalid page name"),
                "{} should be rejected, got {}",
                bad,
                err
            );
        }
    }

    #[test]
    fn write_draft_writes_atomically_into_drafts_dir() {
        let tmp = TempDir::new().unwrap();
        let written = write_draft(tmp.path(), "dossiers.md", "# Dossiers\n").unwrap();
        assert_eq!(written.bytes, 11);
        assert!(written.path.ends_with(".codeexplorer/docs/_drafts/dossiers.md"));
        let body = std::fs::read_to_string(&written.path).unwrap();
        assert_eq!(body, "# Dossiers\n");
        let leftover = written.path.with_extension("md.tmp");
        assert!(!leftover.exists(), "tmp file should have been renamed away");
    }

    // --- I2 (audit Grok 2026-10-08): write_draft must not follow links out of
    // the drafts directory. A repository that Code Explorer indexes can ship
    // symlinks under `.codeexplorer/`, and the page name comes from MCP clients.

    #[cfg(unix)]
    fn drafts_dir(repo: &Path) -> std::path::PathBuf {
        let dir = repo.join(".codeexplorer").join("docs").join("_drafts");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn write_draft_refuses_to_write_through_a_symlinked_subdirectory() {
        let repo = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let drafts = drafts_dir(repo.path());
        std::os::unix::fs::symlink(outside.path(), drafts.join("link")).unwrap();

        let result = write_draft(repo.path(), "link/nested.md", "WRITTEN_OUTSIDE");

        assert!(result.is_err(), "écriture à travers un lien acceptée: {result:?}");
        assert!(
            !outside.path().join("nested.md").exists(),
            "un fichier a été écrit hors de _drafts"
        );
        assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn write_draft_does_not_follow_a_planted_tmp_symlink() {
        let repo = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let victim = outside.path().join("victim.txt");
        std::fs::write(&victim, "ORIGINAL").unwrap();
        let drafts = drafts_dir(repo.path());
        std::os::unix::fs::symlink(&victim, drafts.join("page.md.tmp")).unwrap();

        let written = write_draft(repo.path(), "page.md", "# page\n");

        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "ORIGINAL",
            "le lien .tmp a été suivi hors de _drafts"
        );
        let written = written.expect("le brouillon reste écrivable");
        assert_eq!(std::fs::read_to_string(written.path).unwrap(), "# page\n");
    }

    #[cfg(unix)]
    #[test]
    fn write_draft_still_accepts_real_subdirectories_and_a_relocated_drafts_dir() {
        let repo = TempDir::new().unwrap();
        let drafts = drafts_dir(repo.path());
        std::fs::create_dir(drafts.join("sub")).unwrap();
        let ok = write_draft(repo.path(), "sub/p.md", "x").unwrap();
        assert!(ok.path.ends_with("_drafts/sub/p.md"));

        // `_drafts` itself relocated by the owner (legitimate symlink).
        let other = TempDir::new().unwrap();
        let repo2 = TempDir::new().unwrap();
        let docs = repo2.path().join(".codeexplorer").join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::os::unix::fs::symlink(other.path(), docs.join("_drafts")).unwrap();
        write_draft(repo2.path(), "a.md", "y").unwrap();
        assert_eq!(std::fs::read_to_string(other.path().join("a.md")).unwrap(), "y");
    }

    /// The validator reports on `.md` files below `_drafts`; it must not walk
    /// through links to read files (or loop forever) outside that tree.
    #[cfg(unix)]
    #[test]
    fn validate_draft_does_not_walk_symlinks_out_of_the_tree() {
        let repo = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        std::fs::write(outside.path().join("private.md"), "TODO: secret note\n").unwrap();
        let drafts = drafts_dir(repo.path());
        std::fs::write(drafts.join("ok.md"), "# ok\n").unwrap();
        std::os::unix::fs::symlink(outside.path(), drafts.join("link")).unwrap();
        std::os::unix::fs::symlink(&drafts, drafts.join("loop")).unwrap();

        let report = validate_draft(repo.path(), "_drafts").unwrap();

        assert_eq!(report.total_pages, 1, "seul ok.md est dans l'arbre");
        assert!(report.pages.iter().all(|p| !p.path.contains("private.md")));
    }

    #[test]
    fn validate_draft_rejects_unsafe_sub_path() {
        let tmp = TempDir::new().unwrap();
        let err = validate_draft(tmp.path(), "../etc").unwrap_err();
        assert!(err.to_string().contains("invalid path"));
    }
}
