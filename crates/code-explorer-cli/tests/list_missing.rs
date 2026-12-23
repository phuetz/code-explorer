//! `list` sets aside repositories whose folder is gone, without forgetting them.

use std::path::Path;
use std::process::Command;

fn run(home: &Path, cwd: &Path, arguments: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .current_dir(cwd)
        .env("CODE_EXPLORER_HOME", home)
        .env_remove("CODE_EXPLORER_STORAGE_DIR")
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn missing_repositories_are_counted_and_kept() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    for name in ["kept-repo", "gone-repo"] {
        let repo = root.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("a.py"), "def f():\n    pass\n").unwrap();
        run(&home, &repo, &["analyze", "--skip-git"]);
    }
    std::fs::rename(root.join("gone-repo"), root.join("moved-away")).unwrap();
    let registry = home.join(".codeexplorer/registry.json");
    let before = std::fs::read(&registry).unwrap();

    let shown = run(&home, &root, &["list"]);
    assert!(shown.contains("Indexed repositories (1)"), "{shown}");
    assert!(shown.contains("kept-repo"), "{shown}");
    assert!(!shown.contains("gone-repo"), "{shown}");
    assert!(shown.contains("1 registered repository"), "{shown}");
    assert!(shown.contains("--all"), "{shown}");

    let all = run(&home, &root, &["list", "--all"]);
    assert!(all.contains("Indexed repositories (2)"), "{all}");
    assert!(all.contains("gone-repo) [folder not found]"), "{all}");
    assert!(!all.contains("kept-repo) [folder not found]"), "{all}");

    let json: Vec<serde_json::Value> =
        serde_json::from_str(&run(&home, &root, &["list", "--json"])).unwrap();
    let mut states: Vec<_> = json
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap(),
                entry["missing"].as_bool().unwrap_or(false),
            )
        })
        .collect();
    states.sort_unstable();
    assert_eq!(states, [("gone-repo", true), ("kept-repo", false)]);

    assert_eq!(std::fs::read(&registry).unwrap(), before);
}
