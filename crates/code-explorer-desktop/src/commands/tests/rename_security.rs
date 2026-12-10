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
fn rename_applies_all_occurrences_and_preserves_crlf() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("source.rs"), "é old old\r\n// stable\r\n").unwrap();
    let mut first = edit("source.rs");
    first.col = 4;
    let mut second = edit("source.rs");
    second.col = 8;
    apply(&repo.0, &[first, second]).unwrap();
    assert_eq!(
        std::fs::read(repo.0.join("source.rs")).unwrap(),
        "é new new\r\n// stable\r\n".as_bytes()
    );
}

#[test]
fn rename_validates_all_files_before_writing() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("a.rs"), "old\n").unwrap();
    assert!(apply(&repo.0, &[edit("a.rs"), edit("missing.rs")]).is_err());
    assert_eq!(
        std::fs::read_to_string(repo.0.join("a.rs")).unwrap(),
        "old\n"
    );
}

#[test]
fn rename_text_search_keeps_each_uncovered_column() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("source.rs"), "old old old\r\n").unwrap();
    let covered = HashSet::from([("source.rs".to_string(), 1, 1)]);
    let edits = walk_repo(&repo.0, &regex::Regex::new("old").unwrap(), "new", &covered);
    assert_eq!(edits.iter().map(|e| e.col).collect::<Vec<_>>(), [5, 9]);
}

fn homonym_graph(repo: &Repo) -> code_explorer_core::graph::KnowledgeGraph {
    let mut graph = code_explorer_core::graph::KnowledgeGraph::new();
    for (id, name, path) in [
        ("id:a", "Foo", "a.rs"),
        ("id:b", "Foo", "b.rs"),
        ("id:c", "foo", "c.rs"),
    ] {
        std::fs::write(repo.0.join(path), format!("fn {name}() {{}}\n")).unwrap();
        graph.add_node(GraphNode {
            id: id.into(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: name.into(),
                file_path: path.into(),
                start_line: Some(1),
                end_line: Some(1),
                ..Default::default()
            },
        });
    }
    graph
}

#[test]
fn rename_ambiguous_homonyms_do_not_modify_files() {
    let repo = Repo::new();
    let graph = homonym_graph(&repo);
    assert!(rename_in_graph(&graph, &repo.0, "Foo", "Bar", false).is_err());
    assert_eq!(
        std::fs::read_to_string(repo.0.join("a.rs")).unwrap(),
        "fn Foo() {}\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.0.join("b.rs")).unwrap(),
        "fn Foo() {}\n"
    );
}

#[test]
fn rename_refuses_addresses_and_dotted_files_but_keeps_shell_functions() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("main.tf"), "resource \"aws_vpc\" \"main\" {}\n").unwrap();
    std::fs::write(repo.0.join("outputs.tf"), "value = aws_vpc.main.id\n").unwrap();
    let deploy =
        "deploy.prod() {}\ndeploy-prod() {}\nrelease() {\n  deploy.prod\n  deploy-prod\n}\n";
    std::fs::write(repo.0.join("deploy.sh"), deploy).unwrap();
    let mut graph = code_explorer_core::graph::KnowledgeGraph::new();
    for (id, label, name, path, line) in [
        (
            "CodeElement:main.tf:aws_vpc.main",
            NodeLabel::CodeElement,
            "aws_vpc.main",
            "main.tf",
            1,
        ),
        (
            "File:outputs.tf",
            NodeLabel::File,
            "outputs.tf",
            "outputs.tf",
            1,
        ),
        (
            "Function:deploy.sh:deploy.prod",
            NodeLabel::Function,
            "deploy.prod",
            "deploy.sh",
            1,
        ),
        (
            "Function:deploy.sh:deploy-prod",
            NodeLabel::Function,
            "deploy-prod",
            "deploy.sh",
            2,
        ),
    ] {
        graph.add_node(GraphNode {
            id: id.into(),
            label,
            properties: NodeProperties {
                name: name.into(),
                file_path: path.into(),
                start_line: Some(line),
                end_line: Some(line),
                ..Default::default()
            },
        });
    }
    for target in [
        "aws_vpc.main",
        "CodeElement:main.tf:aws_vpc.main",
        "outputs.tf",
    ] {
        let error = rename_in_graph(&graph, &repo.0, target, "vpc2", false).unwrap_err();
        assert!(
            error.contains("whole-word replacement cannot"),
            "{target}: {error}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(repo.0.join("outputs.tf")).unwrap(),
        "value = aws_vpc.main.id\n"
    );
    for (target, name, definition, call) in [
        ("deploy.prod", "deploy.prod", 1, 4),
        ("Function:deploy.sh:deploy.prod", "deploy.prod", 1, 4),
        ("deploy-prod", "deploy-prod", 2, 5),
    ] {
        let preview = rename_in_graph(&graph, &repo.0, target, "ship", true)
            .unwrap_or_else(|error| panic!("{target}: {error}"));
        let mut lines: Vec<u32> = preview
            .graph_edits
            .iter()
            .chain(&preview.text_search_edits)
            .inspect(|edit| assert_eq!(edit.old_text, name, "{target}"))
            .map(|edit| edit.line)
            .collect();
        lines.sort_unstable();
        assert_eq!(lines, [definition, call], "{target}: {preview:?}");
    }
    assert_eq!(
        std::fs::read_to_string(repo.0.join("deploy.sh")).unwrap(),
        deploy
    );
}

#[test]
fn rename_exact_id_uses_resolved_name_and_respects_case() {
    let repo = Repo::new();
    let graph = homonym_graph(&repo);
    let result = rename_in_graph(&graph, &repo.0, "id:a", "Bar", false).unwrap();
    assert_eq!(result.graph_edits.len(), 1);
    assert_eq!(
        std::fs::read_to_string(repo.0.join("a.rs")).unwrap(),
        "fn Bar() {}\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.0.join("b.rs")).unwrap(),
        "fn Foo() {}\n"
    );
    let result = rename_in_graph(&graph, &repo.0, "foo", "baz", false).unwrap();
    assert_eq!(result.graph_edits.len(), 1);
    assert_eq!(
        std::fs::read_to_string(repo.0.join("c.rs")).unwrap(),
        "fn baz() {}\n"
    );
}
