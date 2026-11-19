use std::process::{Command, Output};
#[test]
fn cli_errors_are_failures_and_corrupt_snapshot_is_actionable() {
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join("sample.py"), "def sample(): return 1\n").unwrap();
    let run = |args: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_code-explorer"))
            .args(args)
            .current_dir(repo.path())
            .env("CODE_EXPLORER_HOME", repo.path().join("home"))
            .output()
            .unwrap()
    };
    assert!(run(&["analyze", ".", "--skip-git"]).status.success());
    for args in [
        ["cypher", "DROP TABLE nodes"],
        ["context", "missing_xyz"],
        ["impact", "missing_xyz"],
    ] {
        assert!(!run(&args).status.success(), "{args:?}");
    }
    std::fs::write(repo.path().join(".codeexplorer/graph.bin"), b"{invalid").unwrap();
    for args in [
        vec!["status"],
        vec!["status", "--json"],
        vec!["query", "sample"],
    ] {
        let result = run(&args);
        assert!(!result.status.success());
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(message.contains("snapshot"), "{message}");
        assert!(!message.contains("CSV"), "{message}");
    }
}
