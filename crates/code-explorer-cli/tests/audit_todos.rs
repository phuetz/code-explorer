use std::process::Command;

#[test]
fn query_finds_indexed_comments_with_marker_union_and_pagination() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("small.py"), "# TODO audituniquemarker first\n# FIXME audituniquemarker second\n# HACK unrelated\ndef small(): return 1\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_code-explorer"))
            .args(args)
            .current_dir(root.path())
            .env("CODE_EXPLORER_HOME", root.path().join("home"))
            .output()
            .unwrap()
    };
    assert!(run(&["analyze", ".", "--skip-git"]).status.success());
    let output = run(&["query", "TODO FIXME audituniquemarker", "--limit", "1"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("small.py:1") && text.contains("first"),
        "{text}"
    );
    assert!(!text.contains("second"));
    assert!(text.contains("Next page: --page 2"));
    let list_id = text
        .lines()
        .find_map(|line| line.strip_prefix("Next page: --page 2 --list-id "))
        .expect("comment continuation must contain its fingerprint");
    let output = run(&[
        "query",
        "TODO FIXME audituniquemarker",
        "--limit",
        "1",
        "--page",
        "2",
        "--list-id",
        list_id,
    ]);
    assert!(output.status.success());
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("small.py:2 [FIXME] audituniquemarker second"));
    let changed_limit = run(&[
        "query",
        "TODO FIXME audituniquemarker",
        "--limit",
        "2",
        "--page",
        "2",
        "--list-id",
        list_id,
    ]);
    assert!(!changed_limit.status.success());
    std::fs::write(root.path().join("small.py"), "# TODO audituniquemarker new\n# TODO audituniquemarker first\n# FIXME audituniquemarker second\n# HACK unrelated\ndef small(): return 1\n").unwrap();
    assert!(run(&["analyze", ".", "--skip-git", "--force"])
        .status
        .success());
    let stale = run(&[
        "query",
        "TODO FIXME audituniquemarker",
        "--limit",
        "1",
        "--page",
        "2",
        "--list-id",
        list_id,
    ]);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("La liste de résultats a changé"));
    let output = run(&["query", "TODO audituniquemarker", "--file-type", "rs"]);
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("0 match(es)"));
}
