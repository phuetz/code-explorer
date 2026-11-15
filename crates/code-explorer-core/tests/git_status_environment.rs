use code_explorer_core::storage::git;
use std::path::PathBuf;

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

#[test]
fn git_status_ignores_foreign_repository_environment() {
    let repo = Fixture(std::env::temp_dir().join(format!("ce-git-status-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&repo.0).unwrap();
    assert!(git::command(&repo.0).args(["init", "-q"]).status().unwrap().success());
    std::fs::write(repo.0.join("untracked.rs"), "fn synthetic() {}\n").unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "git_status_in_foreign_environment_child", "--ignored", "--nocapture"])
        .env("CE_STATUS_FIXTURE", &repo.0)
        .env("GIT_DIR", repo.0.join("missing.git"))
        .env("GIT_WORK_TREE", repo.0.join("another-worktree"))
        .output().unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

#[test]
#[ignore = "Executed in an isolated child environment by the parent regression"]
fn git_status_in_foreign_environment_child() {
    let root = PathBuf::from(std::env::var_os("CE_STATUS_FIXTURE").unwrap());
    assert!(git::git_root(&root).is_some());
    assert!(git::has_uncommitted_changes(&root), "untracked source must be dirty despite foreign GIT_DIR");
}
