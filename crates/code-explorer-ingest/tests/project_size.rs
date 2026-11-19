use code_explorer_core::config::exclusions::ExclusionRules;
use code_explorer_ingest::phases::{docs, structure};

#[test]
fn configured_size_applies_to_all_walks() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("large.py"), "# padding\n".repeat(300_000)).unwrap();
    std::fs::write(root.path().join("large.md"), "text line\n".repeat(300_000)).unwrap();
    let rules = ExclusionRules::for_repo(root.path());
    assert_eq!(
        structure::scan_candidates(root.path(), &rules)
            .unwrap()
            .candidates,
        0
    );
    std::fs::write(
        root.path().join("code-explorer.toml"),
        "[ingestion]\nmax_file_size_mb=4\n",
    )
    .unwrap();
    assert_eq!(
        structure::scan_candidates(root.path(), &rules)
            .unwrap()
            .candidates,
        1
    );
    assert_eq!(
        structure::list_indexable_files(root.path(), &rules).unwrap(),
        ["large.py"]
    );
    assert_eq!(
        structure::walk_repository_with(root.path(), &rules)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        docs::walk_documents_with(root.path(), &rules)
            .unwrap()
            .len(),
        1
    );
}
