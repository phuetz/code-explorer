use std::path::Path;
use std::process::{Command, Output};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .current_dir(dir)
        .env("CODE_EXPLORER_HOME", dir.join("home"))
        .args(args)
        .output()
        .expect("launch CLI")
}

#[test]
fn analyze_missing_directory_explains_how_to_retry_without_creating_it() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing project");
    let output = run(dir.path(), &["analyze", missing.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stderr.contains("Cannot open repository directory"),
        "{stderr}"
    );
    assert!(stderr.contains("missing project"), "{stderr}");
    assert!(stderr.contains("path exists"), "{stderr}");
    assert!(
        stderr.contains("code-explorer analyze <directory>"),
        "{stderr}"
    );
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(!missing.exists());
    assert!(!dir.path().join("home").exists());
}

#[test]
fn analyze_file_names_the_expected_directory_and_preserves_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("source.py");
    let source = "def normalize_name(name):\n    return name.strip()\n";
    std::fs::write(&file, source).unwrap();
    let output = run(dir.path(), &["analyze", file.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains("source.py"), "{stderr}");
    assert!(stderr.contains("not a directory"), "{stderr}");
    assert!(
        stderr.contains("folder containing your source files"),
        "{stderr}"
    );
    assert!(stderr.contains("code-explorer analyze ."), "{stderr}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(std::fs::read_to_string(file).unwrap(), source);
    assert!(!dir.path().join("home").exists());
}

fn assert_blank_query_error(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains("Search query cannot be empty"), "{stderr}");
    assert!(stderr.contains("symbol or search terms"), "{stderr}");
    assert!(stderr.contains("code-explorer query"), "{stderr}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn query_rejects_blank_input_before_loading_an_index() {
    let dir = tempfile::tempdir().unwrap();
    for query in ["", "   ", "\t\n", "\u{2003}"] {
        assert_blank_query_error(&run(dir.path(), &["query", query]));
    }
    assert!(!dir.path().join("home").exists());
}

#[test]
fn query_rejects_blank_input_in_an_indexed_project() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("names.py"),
        "def normalize_name():\n    pass\n",
    )
    .unwrap();
    let analyze = run(dir.path(), &["analyze", ".", "--skip-git"]);
    assert!(analyze.status.success(), "{analyze:?}");
    for query in ["", "   ", "\t\n", "\u{2003}"] {
        assert_blank_query_error(&run(dir.path(), &["query", query]));
    }
    let query = run(dir.path(), &["query", "normalize_name"]);
    assert!(query.status.success(), "{query:?}");
    assert!(String::from_utf8_lossy(&query.stdout).contains("normalize_name"));
}

#[test]
fn impact_rejects_blank_input_before_loading_an_index() {
    let dir = tempfile::tempdir().unwrap();
    for target in ["", "   ", "\t\n", "\u{2003}"] {
        let output = run(dir.path(), &["impact", target]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(stderr.contains("Impact target cannot be empty"), "{stderr}");
        assert!(stderr.contains("code-explorer impact"), "{stderr}");
        assert!(output.stdout.is_empty(), "{output:?}");
    }
    assert!(!dir.path().join("home").exists());
}
