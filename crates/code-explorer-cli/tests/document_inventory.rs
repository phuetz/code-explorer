use code_explorer_ingest::{freshness, incremental, manifest};
use std::path::Path;
use std::process::Command;

fn analyze(repo: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(["analyze", ".", "--include-docs", "--skip-git"])
        .current_dir(repo)
        .env("CODE_EXPLORER_HOME", repo.join(".codeexplorer/test-home"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("source.rs"), "fn source() {}\n").unwrap();
    std::fs::write(dir.path().join("guide.md"), "# Before\n").unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["add", "source.rs", "guide.md"],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "fixture",
        ],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success());
    }
    analyze(dir.path());
    dir
}
#[test]
fn documentation_edit_invalidates_normal_analysis() {
    let dir = fixture();
    assert!(analyze(dir.path()).contains("up-to-date"));
    std::fs::write(dir.path().join("guide.md"), "# After\n").unwrap();
    assert!(!analyze(dir.path()).contains("up-to-date"));
    let graph =
        code_explorer_db::snapshot::load_snapshot(&dir.path().join(".codeexplorer/graph.bin"))
            .unwrap();
    assert!(graph.iter_nodes().any(|n| n.properties.name == "After"));
}
#[test]
fn document_manifest_and_freshness_agree() {
    let dir = fixture();
    assert!(!freshness::indexed_sources_changed(dir.path()));
    std::fs::write(dir.path().join("guide.md"), "# Changed\n").unwrap();
    assert!(freshness::indexed_sources_changed(dir.path()));
}
#[test]
fn watch_remembers_documents_after_last_document_is_deleted() {
    let dir = fixture();
    let storage = dir.path().join(".codeexplorer");
    let mut graph = code_explorer_db::snapshot::load_snapshot(&storage.join("graph.bin")).unwrap();
    // Start with the manifest returned by watch, which includes prose.
    std::fs::write(dir.path().join("guide.md"), "# Changed\n").unwrap();
    let result = incremental::incremental_update(dir.path(), &storage, &mut graph).unwrap();
    manifest::save_manifest(&result.new_manifest, &manifest::manifest_path(&storage)).unwrap();
    assert!(!freshness::indexed_sources_changed(dir.path()));
    std::fs::remove_file(dir.path().join("guide.md")).unwrap();
    let result = incremental::incremental_update(dir.path(), &storage, &mut graph).unwrap();
    manifest::save_manifest(&result.new_manifest, &manifest::manifest_path(&storage)).unwrap();
    std::fs::write(dir.path().join("new.md"), "# New\n").unwrap();
    let result = incremental::incremental_update(dir.path(), &storage, &mut graph).unwrap();
    assert_eq!(result.documents_updated, 1);
}
