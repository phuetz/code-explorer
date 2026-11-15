use super::*;
struct Repo(std::path::PathBuf);
impl Repo {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "ce-rename-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn edit(file: &str) -> RenameEdit {
    RenameEdit {
        file: file.into(),
        line: 1,
        col: 1,
        old_text: "old".into(),
        new_text: "new".into(),
        snippet: String::new(),
        confidence: 1.0,
        reason: "test".into(),
    }
}
#[test]
fn rename_walk_omits_sensitive_large_and_symlink_sources() {
    let repo = Repo::new();
    for file in [
        ".env",
        ".env.local",
        "fixture.pem",
        "fixture.key",
        "source.rs",
    ] {
        std::fs::write(repo.0.join(file), "old\n").unwrap();
    }
    std::fs::write(
        repo.0.join("large.txt"),
        format!("old\n{}", "x".repeat(1024 * 1024)),
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo.0.join(".env"), repo.0.join("alias.rs")).unwrap();
    let edits = walk_repo(
        &repo.0,
        &regex::Regex::new("old").unwrap(),
        "new",
        &HashSet::new(),
    );
    assert_eq!(
        edits.iter().map(|e| e.file.as_str()).collect::<Vec<_>>(),
        ["source.rs"]
    );
}
#[test]
fn rename_scan_and_apply_enforce_same_source_boundary() {
    let repo = Repo::new();
    let outside = Repo::new();
    std::fs::write(outside.0.join("source.rs"), "old\n").unwrap();
    std::fs::write(repo.0.join(".env"), "old\n").unwrap();
    std::fs::write(
        repo.0.join("large.rs"),
        format!("old\n{}", "x".repeat(1024 * 1024)),
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.0.join("source.rs"), repo.0.join("alias.rs")).unwrap();
    let mut files = vec![
        ".env".to_string(),
        "large.rs".to_string(),
        outside.0.join("source.rs").to_string_lossy().into_owned(),
    ];
    #[cfg(unix)]
    files.push("alias.rs".into());
    for file in files {
        let node = GraphNode {
            id: "fixture".into(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "old".into(),
                file_path: file.clone(),
                ..Default::default()
            },
        };
        assert!(
            scan_node(
                &repo.0,
                &node,
                &regex::Regex::new("old").unwrap(),
                "new",
                "definition",
                1.0
            )
            .is_empty(),
            "must not scan {file}"
        );
        assert!(
            apply(&repo.0, &[edit(&file)]).is_err(),
            "must not write {file}"
        );
    }
    std::fs::write(repo.0.join("source.rs"), "old\n").unwrap();
    apply(&repo.0, &[edit("source.rs")]).unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.0.join("source.rs")).unwrap(),
        "new\n"
    );
    assert_eq!(
        std::fs::read_to_string(outside.0.join("source.rs")).unwrap(),
        "old\n"
    );
}

#[test]
fn rename_preserves_crlf_and_utf8() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("source.rs"), "é old old\r\n// stable\r\n").unwrap();
    let mut first = edit("source.rs"); first.col = 4;
    let mut second = edit("source.rs"); second.col = 8;
    apply(&repo.0, &[first, second]).unwrap();
    assert_eq!(std::fs::read_to_string(repo.0.join("source.rs")).unwrap(), "é new new\r\n// stable\r\n");
}
#[test]
fn rename_prevalidates_second_file() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("a.rs"), "old").unwrap();
    assert!(apply(&repo.0, &[edit("a.rs"), edit("z.rs")]).is_err());
    assert_eq!(std::fs::read_to_string(repo.0.join("a.rs")).unwrap(), "old");
}
#[test]
fn rename_fallback_keeps_both_occurrences() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("source.rs"), "old old").unwrap();
    assert_eq!(walk_repo(&repo.0, &regex::Regex::new("old").unwrap(), "new", &HashSet::new()).len(), 2);
}

#[test]
fn rename_selection_rejects_homonyms_and_preserves_case() {
    let mut graph = code_explorer_core::graph::KnowledgeGraph::new();
    for (id, name) in [("a", "Foo"), ("b", "Foo"), ("c", "foo")] {
        graph.add_node(GraphNode { id: id.into(), label: NodeLabel::Function, properties: NodeProperties { name: name.into(), ..Default::default() } });
    }
    assert!(rename_selection(&graph, "Foo").is_err());
    assert_eq!(rename_selection(&graph, "foo").unwrap().0, HashSet::from(["c".to_string()]));
}
#[test]
fn rename_selection_uses_resolved_name_for_exact_id() {
    let mut graph = code_explorer_core::graph::KnowledgeGraph::new();
    graph.add_node(GraphNode { id: "Function:source.rs:Foo".into(), label: NodeLabel::Function, properties: NodeProperties { name: "Foo".into(), ..Default::default() } });
    assert_eq!(rename_selection(&graph, "Function:source.rs:Foo").unwrap().1, "Foo");
}
