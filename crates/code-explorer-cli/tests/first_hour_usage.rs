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

#[test]
fn status_in_a_plain_directory_explains_how_to_index_it() {
    let work = workspace();
    fs::create_dir(work.path().join(".git")).unwrap();
    let dir = work.path().join("hors-git");
    fs::create_dir(&dir).unwrap();
    let output = run(work.path(), &dir, &["status"]);
    let report = stdout(&output);
    let canonical = dir.canonicalize().unwrap();
    assert!(
        report.contains(&format!("Directory: {}", canonical.display()))
            && report.contains("No index found here")
            && report.contains("code-explorer analyze ."),
        "expected the requested directory and an indexing command, got:\n{report}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&stdout(&run(work.path(), &dir, &["status", "--json"]))).unwrap();
    assert_eq!(json["directory"].as_str(), canonical.to_str());
    assert_eq!(json["status"], "NOT INDEXED");
    let help = stdout(&run(work.path(), &dir, &["status", "--help"]));
    assert!(help.contains("Exit code 0"), "{help}");
}

#[cfg(unix)]
#[test]
fn read_only_index_remains_readable_and_analyze_explains_write_failure() {
    use std::os::unix::fs::PermissionsExt;

    // Root can create files even when the directory has no write bits.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let work = workspace();
    let dir = indexed_project(work.path(), "def ouvrir():\n    return 1\n");
    let storage = dir.join(".codeexplorer").canonicalize().unwrap();
    let graph = storage.join("graph.bin");
    let before = fs::read(&graph).unwrap();
    let permissions = fs::metadata(&storage).unwrap().permissions();
    fs::set_permissions(
        &storage,
        fs::Permissions::from_mode(permissions.mode() & !0o222),
    )
    .unwrap();
    let analyze = run(
        work.path(),
        &dir,
        &["analyze", ".", "--skip-git", "--force"],
    );
    let query = run(work.path(), &dir, &["query", "ouvrir"]);
    let status = run(work.path(), &dir, &["status"]);
    let doctor = run(work.path(), &dir, &["doctor", "."]);
    fs::set_permissions(&storage, permissions).unwrap();
    assert_eq!(fs::read(graph).unwrap(), before);
    assert!(stdout(&query).contains("[Function  ] ouvrir"));
    assert!(stdout(&status).contains("Status: INDEXED"));
    assert!(stdout(&doctor).contains("Verdict: healthy"));
    assert_eq!(analyze.status.code(), Some(1), "{analyze:?}");
    let error = String::from_utf8_lossy(&analyze.stderr);
    assert!(
        error.contains(storage.to_str().unwrap())
            && error.contains("write access")
            && error.contains("--storage-dir"),
        "expected the read-only index path and recovery steps, got:\n{error}"
    );
}

#[test]
fn empty_symbol_search_points_to_literal_search() {
    let work = workspace();
    let dir = indexed_project(
        work.path(),
        "# luciole violette du comptoir\ndef ouvrir():\n    return 1\n",
    );
    let output = run(
        work.path(),
        &dir,
        &["query", "luciole violette du comptoir"],
    );
    let result = stdout(&output);
    assert_eq!(
        result.trim(),
        "No results for 'luciole violette du comptoir'."
    );
    let hint = String::from_utf8_lossy(&output.stderr);
    assert!(
        hint.contains("search_code"),
        "expected a literal search hint, got:\n{hint}"
    );
}

#[test]
fn plain_words_keep_the_compound_symbol_first() {
    let work = workspace();
    let dir = indexed_project(
        work.path(),
        "def load():\n    return 1\n\ndef config():\n    return 2\n\ndef load_config():\n    return 3\n",
    );
    let result = stdout(&run(
        work.path(),
        &dir,
        &["query", "load config", "--limit", "1"],
    ));
    assert!(
        result.contains("[Function  ] load_config"),
        "expected the compound symbol to stay first for two plain words, got:\n{result}"
    );
}

#[test]
fn compound_symbols_stay_first_with_capitalized_terms() {
    for (source, query, name) in [
        (
            "def été():\n    return 1\n\ndef forêt():\n    return 2\n\ndef été_forêt():\n    return 3\n",
            "ÉTÉ FORÊT",
            "été_forêt",
        ),
        (
            "def load():\n    return 1\n\ndef config():\n    return 2\n\ndef load_config():\n    return 3\n",
            "LOAD CONFIG",
            "load_config",
        ),
        (
            "def load():\n    return 1\n\ndef config():\n    return 2\n\ndef load_llm_config():\n    return 3\n",
            "LOAD CONFIG",
            "load_llm_config",
        ),
        (
            "def HTTP():\n    return 1\n\ndef URL():\n    return 2\n\ndef http_url():\n    return 3\n",
            "HTTP URL",
            "http_url",
        ),
    ] {
        let work = workspace();
        let dir = indexed_project(work.path(), source);
        let result = stdout(&run(work.path(), &dir, &["query", query, "--limit", "1"]));
        assert!(
            result.contains(&format!("[Function  ] {name} ")),
            "expected {name} first for {query}, got:\n{result}"
        );
    }
}

#[test]
fn declared_names_stay_above_a_file_named_for_both() {
    let work = workspace();
    let dir = work.path().join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    for (name, source) in [
        ("Config.py", "def Config():\n    return 1\n"),
        ("Schema.py", "def Schema():\n    return 2\n"),
        ("Config_Schema.py", "# An empty example.\n"),
    ] {
        fs::write(dir.join(name), source).unwrap();
    }
    stdout(&run(work.path(), &dir, &["analyze", ".", "--skip-git"]));
    let result = stdout(&run(
        work.path(),
        &dir,
        &["query", "Config Schema", "--limit", "2"],
    ));
    assert!(
        result.contains("[Function  ] Config ") && result.contains("[Function  ] Schema "),
        "expected the two named declarations above the file, got:\n{result}"
    );
}

#[test]
fn a_compound_symbol_survives_a_file_ranked_first() {
    let work = workspace();
    let dir = work.path().join("operateurfictif");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("load_config.py"), "# An empty example.\n").unwrap();
    for i in 0..3 {
        fs::write(dir.join(format!("l{i}.py")), "def load():\n    return 1\n").unwrap();
        fs::write(
            dir.join(format!("c{i}.py")),
            "def config():\n    return 2\n",
        )
        .unwrap();
    }
    let compound = "load_user_profile_config_from_disk_cache";
    fs::write(
        dir.join("main.py"),
        format!("def {compound}():\n    return 3\n"),
    )
    .unwrap();
    stdout(&run(work.path(), &dir, &["analyze", ".", "--skip-git"]));
    for query in ["load config", "LOAD CONFIG", "LoAd CoNfIg"] {
        let result = stdout(&run(work.path(), &dir, &["query", query, "--limit", "5"]));
        assert!(
            result.contains(compound),
            "expected the compound symbol in the first five results for {query}, got:\n{result}"
        );
    }
}
