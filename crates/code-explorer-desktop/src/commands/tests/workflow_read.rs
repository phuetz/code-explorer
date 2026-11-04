use super::*;

struct Repo(std::path::PathBuf);
impl Repo {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "ce-workflow-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn read(&self, path: &str) -> (String, Option<serde_json::Value>, Option<String>) {
        run_read_file(
            &self.0,
            &serde_json::json!({"path": path, "maxBytes": u64::MAX}),
        )
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn workflow_rejects_sensitive_sources() {
    let repo = Repo::new();
    for path in [".env", ".env.local", "fixture.pem", "fixture.key"] {
        std::fs::write(repo.0.join(path), "SYNTHETIC").unwrap();
        let (text, _, error) = repo.read(path);
        assert!(error.is_some() && text.is_empty(), "must refuse {path}");
    }
}

#[test]
fn workflow_bounds_source_before_presentation_limit() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("large.rs"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    assert!(
        repo.read("large.rs").2.is_some(),
        "must refuse > 1 MiB even with maxBytes=u64::MAX"
    );
    std::fs::write(repo.0.join("small.rs"), "hello é\n").unwrap();
    assert_eq!(repo.read("small.rs").0, "hello é\n");
}

#[cfg(unix)]
#[test]
fn workflow_rejects_symlinks_and_escape() {
    use std::os::unix::fs::symlink;
    let repo = Repo::new();
    let outside = Repo::new();
    std::fs::write(outside.0.join("fixture.rs"), "SYNTHETIC").unwrap();
    std::fs::write(repo.0.join(".env"), "SYNTHETIC").unwrap();
    symlink(outside.0.join("fixture.rs"), repo.0.join("outside.rs")).unwrap();
    symlink(repo.0.join(".env"), repo.0.join("alias.rs")).unwrap();
    symlink(&outside.0, repo.0.join("directory")).unwrap();
    for path in [
        "outside.rs",
        "alias.rs",
        "directory/fixture.rs",
        "../fixture.rs",
    ] {
        assert!(repo.read(path).2.is_some(), "must refuse {path}");
    }
}
