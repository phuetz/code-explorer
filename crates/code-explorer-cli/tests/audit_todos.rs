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
    let output = run(&[
        "query",
        "TODO FIXME audituniquemarker",
        "--limit",
        "1",
        "--page",
        "2",
    ]);
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("small.py:2 [FIXME] audituniquemarker second"));
    let output = run(&["query", "TODO audituniquemarker", "--file-type", "rs"]);
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("0 match(es)"));
}
