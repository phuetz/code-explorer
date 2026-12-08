use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn workspace() -> tempfile::TempDir {
    tempfile::Builder::new()
        .disable_cleanup(std::env::var_os("CODE_EXPLORER_KEEP_TEST_FIXTURES").is_some())
        .tempdir()
        .unwrap()
}

fn run(work: &Path, dir: &Path, args: &[&str]) -> Output {
    let profile = work.join("home");
    Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .current_dir(dir)
        .env("HOME", &profile)
        .env("USERPROFILE", &profile)
        .env("CODE_EXPLORER_HOME", profile.join(".codeexplorer"))
        .env_remove("CODE_EXPLORER_STORAGE_DIR")
        .args(args)
        .output()
        .expect("launch CLI")
}

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn indexed_project(work: &Path, source: &str) -> PathBuf {
    let dir = work.join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("exemple.py"), source).unwrap();
    stdout(&run(work, &dir, &["analyze", ".", "--skip-git"]));
    dir
}

#[test]
fn multiple_symbol_names_rank_above_source_files() {
    let work = workspace();
    let dir = indexed_project(
        work.path(),
        "def symbole_a():\n    return 1\n\ndef symbole_b():\n    return 2\n",
    );
    let result = stdout(&run(
        work.path(),
        &dir,
        &["query", "symbole_a symbole_b", "--limit", "2"],
    ));
    assert!(
        result.contains("[Function  ] symbole_a") && result.contains("[Function  ] symbole_b"),
        "expected both function declarations in the first two results, got:\n{result}"
    );
}
