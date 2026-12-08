use std::path::Path;
use std::process::Command;

/// Bind Git to the audited path, including archives nested in another repository.
/// Git must neither inherit another worktree from the environment nor discover
/// an ancestor repository. Linked worktrees still use Git's native .git handling.
pub fn command(path: &Path) -> Command {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut command = Command::new("git");
    command.arg("-C").arg(&root);
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_PREFIX",
    ] {
        command.env_remove(name);
    }
    command.env("GIT_CEILING_DIRECTORIES", root.parent().unwrap_or(&root));
    command
}

/// Check whether the audited path is the root of its own Git worktree.
pub fn is_git_repo(path: &Path) -> bool {
    let Some(root) = git_root(path).and_then(|root| Path::new(&root).canonicalize().ok()) else {
        return false;
    };
    path.canonicalize().is_ok_and(|path| path == root)
}

/// Get the current HEAD commit hash.
pub fn current_commit(repo_path: &Path) -> Option<String> {
    command(repo_path)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|s| s.trim().to_string())
}

/// Get the git repository root.
pub fn git_root(path: &Path) -> Option<String> {
    command(path)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|s| s.trim().to_string())
}

/// Get the current branch name (`HEAD` when detached).
pub fn current_branch(repo_path: &Path) -> Option<String> {
    command(repo_path)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Get the shared `.git` directory. For a linked worktree this is the `.git`
/// of the main checkout, which is how a worktree is told apart from a plain
/// clone (`--git-dir` differs from `--git-common-dir`).
pub fn git_common_dir(repo_path: &Path) -> Option<String> {
    command(repo_path)
        .args(["rev-parse", "--git-common-dir"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Get the worktree-private `.git` directory.
pub fn git_dir(repo_path: &Path) -> Option<String> {
    command(repo_path)
        .args(["rev-parse", "--git-dir"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Count commits reachable from `to` but not from `from` (`from..to`).
///
/// `None` when either revision is unknown to this checkout — after a branch
/// switch the indexed commit may not be an ancestor of HEAD at all, and the
/// caller must say "different history", not "0 commits behind".
pub fn commits_between(repo_path: &Path, from: &str, to: &str) -> Option<usize> {
    command(repo_path)
        .args(["rev-list", "--count", &format!("{from}..{to}")])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
}

/// Whether `commit` exists in this checkout.
pub fn commit_exists(repo_path: &Path, commit: &str) -> bool {
    command(repo_path)
        .args(["cat-file", "-e", &format!("{commit}^{{commit}}")])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Check tracked and untracked changes, excluding the generated root index.
/// `None` means Git could not determine the status.
pub fn has_uncommitted_changes(repo_path: &Path) -> Option<bool> {
    has_uncommitted_changes_with_locks(repo_path, true)
}

pub fn has_uncommitted_changes_with_locks(
    repo_path: &Path,
    allow_optional_locks: bool,
) -> Option<bool> {
    let mut git = command(repo_path);
    if !allow_optional_locks {
        git.env("GIT_OPTIONAL_LOCKS", "0");
    }
    git.args([
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=all",
        "--",
        ".",
        ":(exclude).codeexplorer",
    ])
    .output()
    .ok()
    .filter(|output| output.status.success())
    .map(|output| !output.stdout.is_empty())
}
