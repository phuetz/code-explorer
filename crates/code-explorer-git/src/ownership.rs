//! Analyze code ownership via git log.
//!
//! Uses commit counts per author per file (faster than git blame) to determine
//! the primary author and ownership distribution for each file.

use std::collections::HashMap;
use std::path::Path;

use crate::types::{AuthorContribution, FileOwnership};

/// Errors that can occur during ownership analysis.
#[derive(Debug, thiserror::Error)]
pub enum OwnershipError {
    #[error("git command failed: {0}")]
    GitCommand(String),
    #[error("not a git repository: {0}")]
    NotGitRepo(String),
}

/// Analyze code ownership for files in the repository.
///
/// Returns ownership information for each file, sorted by number of authors
/// (descending) to highlight files with distributed ownership first.
pub fn analyze_ownership(repo_path: &Path) -> Result<Vec<FileOwnership>, OwnershipError> {
    // Get commit info with author name, email, and associated files
    let log_output = code_explorer_core::storage::git::command(repo_path)
        .args(["log", "--pretty=format:COMMIT:%H %an <%ae>", "--name-only"])
        .output()
        .map_err(|e| OwnershipError::GitCommand(e.to_string()))?;

    if !log_output.status.success() {
        let stderr = String::from_utf8_lossy(&log_output.stderr);
        return Err(OwnershipError::NotGitRepo(stderr.to_string()));
    }

    let tracked = code_explorer_core::storage::git::command(repo_path)
        .args(["ls-files", "-z"])
        .output()
        .map_err(|e| OwnershipError::GitCommand(e.to_string()))?;
    if !tracked.status.success() {
        return Err(OwnershipError::GitCommand("git ls-files a échoué".into()));
    }
    let current: std::collections::HashSet<String> = String::from_utf8_lossy(&tracked.stdout)
        .split('\0')
        .filter(|p| !p.is_empty() && repo_path.join(p).is_file())
        .map(String::from)
        .collect();
    let log_text = String::from_utf8_lossy(&log_output.stdout);

    // Track commits per author per file
    // file -> (author_name, author_email) -> commit_count
    let mut file_author_commits: HashMap<String, HashMap<(String, String), u32>> = HashMap::new();

    let mut current_author: Option<(String, String)> = None; // (name, email)

    for line in log_text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("COMMIT:") {
            // Parse: HASH author_name <email>
            // Find the email in angle brackets. Require email_start < email_end,
            // otherwise a malformed line like "Foo> <Bar" would cause a slice
            // panic on `rest[email_start + 1..email_end]`.
            match (rest.rfind('<'), rest.rfind('>')) {
                (Some(email_start), Some(email_end)) if email_start < email_end => {
                    let email = rest[email_start + 1..email_end].trim().to_string();
                    // Author name is between the hash and the email
                    let after_hash = rest.split_once(' ').map(|x| x.1).unwrap_or("");
                    let name = after_hash[..after_hash.rfind('<').unwrap_or(after_hash.len())]
                        .trim()
                        .to_string();
                    current_author = Some((name, email));
                }
                _ => current_author = None,
            }
        } else if let Some(ref author) = current_author {
            // This is a filename
            let file = line.to_string();
            if !current.contains(&file) {
                continue;
            }
            *file_author_commits
                .entry(file)
                .or_default()
                .entry(author.clone())
                .or_insert(0) += 1;
        }
    }

    // Build ownership entries
    let mut ownerships: Vec<FileOwnership> = Vec::new();

    for (file, author_map) in &file_author_commits {
        let total_commits: u32 = author_map.values().sum();
        if total_commits == 0 {
            continue;
        }

        // Build author contributions sorted by commit count
        let mut authors: Vec<AuthorContribution> = author_map
            .iter()
            .map(|((name, email), &count)| AuthorContribution {
                name: name.clone(),
                email: email.clone(),
                commits: count,
                pct: count as f64 / total_commits as f64 * 100.0,
            })
            .collect();

        authors.sort_by(|a, b| {
            b.pct
                .partial_cmp(&a.pct)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.email.cmp(&b.email))
        });

        let primary_author = authors.first().map(|a| a.name.clone()).unwrap_or_default();
        let ownership_pct = authors.first().map(|a| a.pct).unwrap_or(0.0);

        ownerships.push(FileOwnership {
            path: file.clone(),
            primary_author,
            ownership_pct,
            author_count: authors.len() as u32,
            authors,
        });
    }

    // Sort by author_count descending (files with most distributed ownership first)
    ownerships.sort_by(|a, b| {
        b.author_count
            .cmp(&a.author_count)
            .then_with(|| a.path.cmp(&b.path))
    });

    Ok(ownerships)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn review_ownership_excludes_deleted_paths() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ce-ownership-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let result = Command::new("git")
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                ])
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "fixture Git: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["init", "-q"]);
        std::fs::write(dir.join("current.py"), "def current(): pass\n").unwrap();
        std::fs::write(dir.join("deleted.py"), "def old(): pass\n").unwrap();
        git(&["add", "current.py", "deleted.py"]);
        git(&["commit", "-qm", "Ajout initial"]);
        git(&["rm", "-q", "deleted.py"]);
        git(&["commit", "-qm", "Suppression du fichier ancien"]);
        let result = analyze_ownership(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            result.len(),
            1,
            "Historical deleted path counted as current ownership"
        );
        assert_eq!(result[0].path, "current.py");
    }

    fn run_git(repo: &Path, args: &[&str], name: &str, email: &str) {
        let status = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", name)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_COMMITTER_NAME", name)
            .env("GIT_COMMITTER_EMAIL", email)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .expect("git must be installed to run this test");
        assert!(status.success(), "git {args:?} failed");
    }

    /// I3 (audit Grok 2026-10-08): author e-mail addresses must not leave the
    /// process — `tool_ownership` serializes this structure straight into the
    /// MCP/HTTP answer, and the desktop copies it to the webview.
    #[test]
    fn ownership_output_never_carries_author_emails() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let repo = std::env::temp_dir().join(format!(
            "code-explorer-ownership-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&repo).unwrap();
        run_git(
            &repo,
            &["init", "-q"],
            "Ada Lovelace",
            "ada@example.invalid",
        );
        std::fs::write(repo.join("main.rs"), "fn main() {}\n").unwrap();
        run_git(
            &repo,
            &["add", "main.rs"],
            "Ada Lovelace",
            "ada@example.invalid",
        );
        run_git(
            &repo,
            &["commit", "-q", "-m", "init"],
            "Ada Lovelace",
            "ada@example.invalid",
        );

        let result = analyze_ownership(&repo);
        let _ = std::fs::remove_dir_all(&repo);
        let ownerships = result.expect("ownership analysis");

        assert_eq!(ownerships.len(), 1);
        assert_eq!(ownerships[0].primary_author, "Ada Lovelace");
        let json = serde_json::to_string(&ownerships).unwrap();
        assert!(json.contains("Ada Lovelace"), "{json}");
        assert!(
            !json.contains("ada@example.invalid"),
            "e-mail leaked: {json}"
        );
        assert!(!json.contains("email"), "email field serialized: {json}");
    }

    #[test]
    fn test_analyze_ownership_on_self() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        if !repo.join(".git").exists() {
            return;
        }

        let result = analyze_ownership(repo);
        assert!(
            result.is_ok(),
            "analyze_ownership should not error: {:?}",
            result.err()
        );

        let ownerships = result.unwrap();
        for o in &ownerships {
            assert!(!o.path.is_empty());
            assert!(!o.primary_author.is_empty());
            assert!(o.ownership_pct > 0.0 && o.ownership_pct <= 100.0);
            assert!(o.author_count >= 1);
            assert!(!o.authors.is_empty());

            // Percentages should sum to ~100
            let total_pct: f64 = o.authors.iter().map(|a| a.pct).sum();
            assert!(
                (total_pct - 100.0).abs() < 0.1,
                "percentages should sum to 100, got {}",
                total_pct
            );
        }
    }
}
