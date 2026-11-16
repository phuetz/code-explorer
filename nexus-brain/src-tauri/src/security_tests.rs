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
}
impl Drop for Vault {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn run<F: std::future::Future>(future: F) -> F::Output {
    struct Wake;
    impl std::task::Wake for Wake {
        fn wake(self: std::sync::Arc<Self>) {}
    }
    let waker = std::task::Waker::from(std::sync::Arc::new(Wake));
    let mut cx = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(v) => v,
        _ => panic!("filesystem command unexpectedly yielded"),
    }
}
#[test]
fn vault_refuses_sensitive_names_and_large_reads() {
    let vault = Vault::new();
    for name in [".env", ".env.local", "fixture.pem", "fixture.key"] {
        std::fs::write(vault.0.join(name), "SYNTHETIC").unwrap();
        assert!(
            run(read_note(vault.root(), name.into())).is_err(),
            "must refuse {name}"
        );
        assert!(run(save_note(vault.root(), name.into(), "new".into())).is_err());
    }
    std::fs::write(vault.0.join("large.md"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    assert!(run(read_note(vault.root(), "large.md".into())).is_err());
    assert!(run(save_note(vault.root(), "new.md".into(), "[[ok]]".into())).is_ok());
    assert_eq!(
        run(read_note(vault.root(), "new.md".into())).unwrap(),
        "[[ok]]"
    );
}
#[cfg(unix)]
#[test]
fn vault_refuses_dangling_and_parent_symlinks_before_write() {
    let vault = Vault::new();
    let outside = Vault::new();
    let target = outside.0.join("must-not-exist.md");
    std::os::unix::fs::symlink(&target, vault.0.join("dangling.md")).unwrap();
    assert!(
        run(save_note(
            vault.root(),
            "dangling.md".into(),
            "SYNTHETIC".into()
        ))
        .is_err()
    );
    assert!(!target.exists());
    std::os::unix::fs::symlink(&outside.0, vault.0.join("directory")).unwrap();
    assert!(
        run(save_note(
            vault.root(),
            "directory/new.md".into(),
            "SYNTHETIC".into()
        ))
        .is_err()
    );
}
#[test]
fn vault_graph_bounds_reads_and_depth() {
    let vault = Vault::new();
    std::fs::write(vault.0.join("ok.md"), "[[ok-target]]").unwrap();
    std::fs::write(
        vault.0.join("large.md"),
        format!("[[oversized-target]]{}", "x".repeat(1024 * 1024)),
    )
    .unwrap();
    let deep = (0..40).fold(vault.0.clone(), |p, _| p.join("d"));
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("deep.md"), "[[deep-target]]").unwrap();
    let graph = run(get_vault_graph(vault.root())).unwrap();
    assert!(graph.edges.iter().any(|e| e.target == "ok-target"));
    assert!(!graph.edges.iter().any(|e| e.target == "oversized-target"));
    assert!(!graph.nodes.iter().any(|n| n.label == "deep"));
}
