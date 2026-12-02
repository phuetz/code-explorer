use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

fn cli(home: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_code-explorer"));
    command
        .current_dir(cwd)
        .env("CODE_EXPLORER_HOME", home)
        .env_remove("CODE_EXPLORER_STORAGE_DIR");
    command
}

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("index perime"));
    String::from_utf8(output.stdout).unwrap()
}

fn source(root: &Path, name: &str, symbol: &str) -> std::path::PathBuf {
    let repo = root.join(name).join("projet");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(
        repo.join("src/sample.py"),
        format!("def {symbol}():\n    return 17\n"),
    )
    .unwrap();
    repo
}

fn rpc(mut command: Command, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for (id, (method, params)) in calls.iter().enumerate() {
        writeln!(
            input,
            "{}",
            json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params,
            })
        )
        .unwrap();
    }
    drop(input);
    let replies: Vec<Value> = stdout(child.wait_with_output().unwrap())
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), calls.len());
    replies
}

#[test]
fn external_index_storage_keeps_two_checkouts_and_the_mcp_registry_separate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let storage = root.join("cache");
    let first = source(&root, "first", "checkout_alpha");
    let second = source(&root, "second", "checkout_beta");

    stdout(
        cli(&home, &first)
            .args(["analyze", "--skip-git", "--storage-dir"])
            .arg(&storage)
            .env("CODE_EXPLORER_STORAGE_DIR", root.join("ignored"))
            .output()
            .unwrap(),
    );
    assert!(!root.join("ignored").exists());
    stdout(
        cli(&home, &second)
            .args(["analyze", "--skip-git"])
            .env("CODE_EXPLORER_STORAGE_DIR", &storage)
            .output()
            .unwrap(),
    );

    let registry: Value =
        serde_json::from_slice(&std::fs::read(storage.join("registry.json")).unwrap()).unwrap();
    assert_eq!(registry.as_array().unwrap().len(), 2);
    assert_ne!(registry[0]["storagePath"], registry[1]["storagePath"]);
    for entry in registry.as_array().unwrap() {
        let bucket = Path::new(entry["storagePath"].as_str().unwrap());
        assert!(bucket.starts_with(&storage));
        for file in [
            "meta.json",
            "graph.bin",
            "parse-cache.bin",
            "local-enrichment.bin",
        ] {
            assert!(
                bucket.join(file).is_file(),
                "{}",
                bucket.join(file).display()
            );
        }
    }
    assert!(!home.join(".codeexplorer/registry.json").exists());

    for (repo, symbol, other) in [
        (&first, "checkout_alpha", "checkout_beta"),
        (&second, "checkout_beta", "checkout_alpha"),
    ] {
        let cwd = repo.join("src");
        let command = || {
            let mut command = cli(&home, &cwd);
            command.env("CODE_EXPLORER_STORAGE_DIR", &storage);
            command
        };
        let status: Value = serde_json::from_str(&stdout(
            command().args(["status", "--json"]).output().unwrap(),
        ))
        .unwrap();
        assert_eq!(status["status"], "INDEXED", "{status}");
        assert_eq!(status["changed_source_files"], 0);
        for tool in ["query", "context", "impact"] {
            let result = stdout(command().args([tool, symbol]).output().unwrap());
            assert!(result.contains(symbol), "{tool}: {result}");
            assert!(!result.contains(other), "{tool}: {result}");
        }
        assert!(!repo.join(".codeexplorer").exists());
    }

    let mut mcp = cli(&home, &first);
    mcp.args(["mcp", "--sfd-tools", "--storage-dir"])
        .arg(&storage);
    let replies = rpc(
        mcp,
        &[
            ("tools/call", json!({"name": "list_repos", "arguments": {}})),
            (
                "tools/call",
                json!({"name": "context", "arguments": {"name": "checkout_alpha"}}),
            ),
            (
                "tools/call",
                json!({"name": "query", "arguments": {"repo": second, "query": "checkout_beta"}}),
            ),
            (
                "tools/call",
                json!({"name": "write_sfd_draft", "arguments": {"page": "preuve.md", "content": "# Preuve\n"}}),
            ),
        ],
    );
    assert_eq!(
        replies[0]["result"]["_meta"]["counts"]["listed"], 2,
        "{}",
        replies[0]
    );
    for (reply, symbol) in [(1, "checkout_alpha"), (2, "checkout_beta")] {
        let result = &replies[reply]["result"];
        assert!(result.to_string().contains(symbol), "{}", replies[reply]);
        assert!(result["_meta"]["staleWarning"].is_null(), "{result}");
    }
    let draft = Path::new(replies[3]["result"]["_meta"]["path"].as_str().unwrap());
    assert!(draft.starts_with(&storage) && draft.is_file());
    assert!(!first.join(".codeexplorer").exists());

    let result = stdout(
        cli(&home, &first)
            .args(["status", "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["status"],
        "NOT INDEXED"
    );
}

#[cfg(unix)]
#[test]
fn external_storage_refuses_indices_in_the_source_or_behind_links() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let repo = source(&root, "first", "hello");
    let home = root.join("home");
    let outside = root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    let link = root.join("link");
    symlink(&outside, &link).unwrap();
    let analyze = |path: &Path| {
        cli(&home, &repo)
            .args(["analyze", "--skip-git", "--storage-dir"])
            .arg(path)
            .output()
            .unwrap()
    };
    let in_repo = repo.join("cache");
    let output = analyze(&in_repo);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("outside"));
    assert!(!in_repo.exists());

    let storage = root.join("cache");
    let paths = code_explorer_core::storage::repo_manager::IndexStorage::new(Some(&storage))
        .unwrap()
        .paths(&repo)
        .unwrap();
    std::fs::create_dir_all(paths.storage_path.parent().unwrap()).unwrap();
    symlink(&outside, &paths.storage_path).unwrap();
    for path in [&link, &storage] {
        let output = analyze(path);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("index directory is a link"));
    }
    assert_eq!(std::fs::read_dir(outside).unwrap().count(), 0);
    assert!(!storage.join("registry.json").exists());
    assert!(!repo.join(".codeexplorer").exists());
}
