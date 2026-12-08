use super::*;
struct Vault(PathBuf);
impl Vault {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "ce-vault-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn root(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
    fn access(&self) -> VaultAccess {
        let access = VaultAccess::default();
        access.authorize(&self.0).unwrap();
        access
    }
}
impl Drop for Vault {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn vault_refuses_sensitive_names_and_large_reads() {
    let vault = Vault::new();
    let unauthorized = VaultAccess::default();
    assert!(read_note_inner(&unauthorized, &vault.root(), "new.md").is_err());
    let access = vault.access();
    for name in [".env", ".env.local", ".env.notes.md", "fixture.pem", "fixture.key"] {
        std::fs::write(vault.0.join(name), "SYNTHETIC").unwrap();
        assert_eq!(
            resolve_note_path(&vault.0.canonicalize().unwrap(), name).unwrap_err(),
            "Sensitive note path refused",
            "{name}"
        );
        assert!(
            read_note_inner(&access, &vault.root(), name).is_err(),
            "must refuse {name}"
        );
        assert!(save_note_inner(&access, &vault.root(), name, "new".into()).is_err());
    }
    std::fs::write(vault.0.join("large.md"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    assert!(read_note_inner(&access, &vault.root(), "large.md").is_err());
    assert!(save_note_inner(&access, &vault.root(), "new.md", "[[ok]]".into()).is_ok());
    assert_eq!(
        read_note_inner(&access, &vault.root(), "new.md").unwrap(),
        "[[ok]]"
    );
}
#[cfg(unix)]
#[test]
fn vault_refuses_dangling_and_parent_symlinks_before_write() {
    let vault = Vault::new();
    let access = vault.access();
    let outside = Vault::new();
    let target = outside.0.join("must-not-exist.md");
    std::os::unix::fs::symlink(&target, vault.0.join("dangling.md")).unwrap();
    assert!(save_note_inner(&access, &vault.root(), "dangling.md", "SYNTHETIC".into()).is_err());
    assert!(!target.exists());
    std::os::unix::fs::symlink(&outside.0, vault.0.join("directory")).unwrap();
    assert!(
        save_note_inner(&access, &vault.root(), "directory/new.md", "SYNTHETIC".into()).is_err()
    );
}
#[test]
fn vault_graph_bounds_reads_and_depth() {
    let vault = Vault::new();
    let access = vault.access();
    std::fs::write(vault.0.join("ok.md"), "[[ok-target]]").unwrap();
    std::fs::write(
        vault.0.join("large.md"),
        format!("[[oversized-target]]{}", "x".repeat(1024 * 1024)),
    )
    .unwrap();
    let deep = (0..40).fold(vault.0.clone(), |p, _| p.join("d"));
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("deep.md"), "[[deep-target]]").unwrap();
    let graph = get_vault_graph_inner(&access, &vault.root()).unwrap();
    assert!(graph.edges.iter().any(|e| e.target == "ok-target"));
    assert!(!graph.edges.iter().any(|e| e.target == "oversized-target"));
    assert!(!graph.nodes.iter().any(|n| n.label == "deep"));
}
