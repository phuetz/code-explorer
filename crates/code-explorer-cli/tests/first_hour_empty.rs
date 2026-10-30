use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .current_dir(dir)
        .env("CODE_EXPLORER_HOME", dir.join("home"))
        .args(args)
        .output()
        .expect("launch CLI")
}

#[test]
fn missing_index_is_an_error_for_cypher_and_report() {
    let dir = tempfile::tempdir().unwrap();
    for args in [&["cypher", "MATCH (n) RETURN n"][..], &["report"][..]] {
        let output = run(dir.path(), args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("No index found"));
    }
}

#[test]
fn empty_index_warns_during_analyze_and_query() {
    let dir = tempfile::tempdir().unwrap();
    let analyze = run(dir.path(), &["analyze", ".", "--skip-git"]);
    assert!(analyze.status.success(), "{analyze:?}");
    assert!(String::from_utf8_lossy(&analyze.stderr).contains("index contains 0 symbols"));
    let query = run(
        dir.path(),
        &["query", "absent", "--repo", dir.path().to_str().unwrap()],
    );
    assert!(query.status.success(), "{query:?}");
    assert!(String::from_utf8_lossy(&query.stderr).contains("index contains 0 symbols"));
}

#[test]
fn upstream_module_call_does_not_follow_transitive_file_imports() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("nettoyage.py"), "def inventaire():\n    return 1\n\ndef main():\n    return inventaire()\n\nif __name__ == '__main__':\n    main()\n").unwrap();
    std::fs::write(dir.path().join("client.py"), "import nettoyage\n").unwrap();
    std::fs::write(dir.path().join("autre.py"), "import client\n").unwrap();
    let analyze = run(dir.path(), &["analyze", ".", "--skip-git"]);
    assert!(analyze.status.success(), "{analyze:?}");
    let impact = run(
        dir.path(),
        &["impact", "inventaire", "--direction", "upstream"],
    );
    let stdout = String::from_utf8_lossy(&impact.stdout);
    assert!(impact.status.success(), "{impact:?}");
    assert!(
        stdout.contains("main") && stdout.contains("nettoyage.py"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("client.py") && !stdout.contains("autre.py"),
        "{stdout}"
    );
    let file_impact = run(
        dir.path(),
        &["impact", "File:nettoyage.py", "--direction", "upstream"],
    );
    let files = String::from_utf8_lossy(&file_impact.stdout);
    assert!(file_impact.status.success(), "{file_impact:?}");
    assert!(
        files.contains("client.py") && files.contains("autre.py"),
        "{files}"
    );
}
