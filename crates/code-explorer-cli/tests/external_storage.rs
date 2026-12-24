use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

fn cli(home: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_code-explorer"));
    command
        .current_dir(cwd)
        .env("HOME", home)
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
fn context_refuses_stale_source_ranges_in_external_storage() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let storage = root.join("cache");
    let repo = source(&root, "checkout", "unchanged");
    let fixtures = [
        (
            "config.rs",
            "Config",
            "pub struct Config {\n    pub port: u16,\n}\n",
        ),
        (
            "widget.ts",
            "Widget",
            "export class Widget {\n    size = 1;\n}\n",
        ),
        (
            "utils.js",
            "add",
            "export function add(x, y) {\n    return x + y;\n}\n",
        ),
    ];
    for (path, _, text) in fixtures {
        std::fs::write(repo.join(path), text).unwrap();
    }
    let command = || {
        let mut command = cli(&home, &repo);
        command.env("CODE_EXPLORER_STORAGE_DIR", &storage);
        command
    };
    stdout(command().args(["analyze", "--skip-git"]).output().unwrap());

    let context = |name| {
        let mut mcp = command();
        mcp.arg("mcp");
        let replies = rpc(
            mcp,
            &[(
                "tools/call",
                json!({"name": "context", "arguments": {"name": name, "include_source": true}}),
            )],
        );
        let rows: Value =
            serde_json::from_str(replies[0]["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        rows[0]["n"].clone()
    };

    for (path, name, text) in fixtures {
        assert_eq!(context(name)["source"], text.trim_end());
        std::fs::write(
            repo.join(path),
            format!("// unrelated lines\n// inserted after indexing\n{text}"),
        )
        .unwrap();
    }
    for (_, name, _) in fixtures {
        let node = context(name);
        assert!(node.get("source").is_none(), "{name}: {node}");
        assert!(
            node["source_unavailable"]
                .as_str()
                .is_some_and(|reason| reason.contains("changed since indexing")),
            "{node}"
        );
    }
    assert_eq!(
        context("unchanged")["source"],
        "def unchanged():\n    return 17"
    );
    let output = command()
        .args(["context", "Config", "--with-source"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(output.contains("changed since indexing"), "{output}");
    assert!(!output.contains("unrelated lines"), "{output}");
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

fn indexed_graph(storage: &Path) -> Option<String> {
    let bucket = std::fs::read_dir(storage)
        .ok()?
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir())?;
    std::fs::read_to_string(bucket.join(".codeexplorer/graph.bin")).ok()
}

#[test]
fn watch_updates_the_index_in_the_external_storage() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (home, storage) = (root.join("home"), root.join("cache"));
    let repo = source(&root, "first", "before_watch");
    let mut watch = cli(&home, &repo)
        .arg("watch")
        .env("CODE_EXPLORER_STORAGE_DIR", &storage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let wait_for = |symbol: &str| {
        for _ in 0..300 {
            if indexed_graph(&storage).is_some_and(|graph| graph.contains(symbol)) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    };
    let first = wait_for("before_watch");
    std::fs::write(
        repo.join("src/sample.py"),
        "def after_watch():\n    return 18\n",
    )
    .unwrap();
    let second = wait_for("after_watch");
    let _ = watch.kill();
    let _ = watch.wait();
    assert!(first, "the first index is not in the external storage");
    assert!(second, "the edit did not reach the external storage");
    assert!(!repo.join(".codeexplorer").exists());
}

#[test]
fn the_commit_hook_remembers_the_storage_and_the_options_of_the_index() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (home, storage) = (root.join("home"), root.join("cache"));
    let repo = source(&root, "first", "kept");
    std::fs::create_dir(repo.join("lib")).unwrap();
    std::fs::write(repo.join("lib/x.py"), "def left_out():\n    pass\n").unwrap();
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(git.success());
    let with_storage = |arguments: &[&str]| {
        stdout(
            cli(&home, &repo)
                .args(arguments)
                .env("CODE_EXPLORER_STORAGE_DIR", &storage)
                .output()
                .unwrap(),
        )
    };
    with_storage(&["analyze", "--exclude", "lib"]);
    with_storage(&["hook", "install"]);
    std::fs::write(
        repo.join("src/sample.py"),
        "def committed():\n    return 18\n",
    )
    .unwrap();
    // The program that commits does not have the variable.
    stdout(cli(&home, &repo).args(["hook", "run"]).output().unwrap());
    let graph = indexed_graph(&storage).unwrap();
    assert!(graph.contains("committed"));
    assert!(!graph.contains("left_out"));
    assert!(!repo.join(".codeexplorer").exists());
}

#[test]
fn the_summary_tells_what_was_parsed_and_what_changed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let repo = source(&root, "first", "one");
    std::fs::write(repo.join("src/other.py"), "def other():\n    pass\n").unwrap();
    let analyze = |arguments: &[&str]| {
        stdout(
            cli(&home, &repo)
                .args(["analyze", "--incremental"])
                .args(arguments)
                .output()
                .unwrap(),
        )
    };
    let first = analyze(&[]);
    assert!(first.contains("Parsed:      2 of 2 files"), "{first}");
    assert!(first.contains("not only the changed files"), "{first}");
    std::fs::write(repo.join("src/other.py"), "def changed():\n    pass\n").unwrap();
    std::fs::write(repo.join("src/new.py"), "def new():\n    pass\n").unwrap();
    let second = analyze(&[]);
    assert!(second.contains("Parsed:      2 of 3 files"), "{second}");
    assert!(
        second.contains("Changes:     1 added, 1 modified, 0 removed"),
        "{second}"
    );
    assert!(!second.contains("not only the changed files"), "{second}");
}

#[test]
fn read_commands_find_the_index_in_external_storage() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let storage = root.join("cache");
    let repo = source(&root, "checkout", "external_symbol");
    let command = || cli(&home, &repo);
    stdout(
        command()
            .args(["analyze", "--skip-git", "--storage-dir"])
            .arg(&storage)
            .output()
            .unwrap(),
    );

    let checks: [&[&str]; 6] = [
        &["doctor"],
        &["list"],
        &["cypher", "MATCH (f:Function) RETURN f.name"],
        &["path", "external_symbol", "external_symbol"],
        &["coverage"],
        &["diagram", "external_symbol"],
    ];
    let expected = [
        "registered as 'projet'",
        "projet (",
        "external_symbol",
        "path",
        "Static Instrumentation",
        "external_symbol",
    ];
    for (arguments, expected) in checks.iter().zip(expected) {
        let from_environment = command()
            .env("CODE_EXPLORER_STORAGE_DIR", &storage)
            .args(*arguments)
            .output()
            .unwrap();
        let from_option = command()
            .args(*arguments)
            .arg("--storage-dir")
            .arg(&storage)
            .output()
            .unwrap();
        for output in [from_environment, from_option] {
            let text = stdout(output);
            assert!(text.contains(expected), "{arguments:?}: {text}");
            assert!(!text.contains("No index"), "{arguments:?}: {text}");
        }
    }
    assert!(!repo.join(".codeexplorer").exists());
}

fn storage_of(storage: &Path) -> std::path::PathBuf {
    std::fs::read_dir(storage)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir())
        .unwrap()
        .join(".codeexplorer")
}

fn edit_report(storage: &Path, edit: impl FnOnce(&mut Value)) {
    let path = storage_of(storage).join("analyze.json");
    let mut report: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    edit(&mut report);
    std::fs::write(path, serde_json::to_vec(&report).unwrap()).unwrap();
}

/// Version 0.2.3 recorded the exclusions in effect, not the command line.
#[test]
fn the_options_of_an_older_index_survive_every_update() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (home, storage) = (root.join("home"), root.join("cache"));
    let repo = source(&root, "first", "kept");
    for (path, symbol) in [("vendored/x.py", "left_out"), ("build/y.py", "put_back")] {
        std::fs::create_dir_all(repo.join(path).parent().unwrap()).unwrap();
        std::fs::write(repo.join(path), format!("def {symbol}():\n    pass\n")).unwrap();
    }
    let analyze = |arguments: &[&str]| {
        let output = cli(&home, &repo)
            .arg("analyze")
            .args(arguments)
            .arg("--storage-dir")
            .arg(&storage)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    analyze(&[
        "--exclude",
        "vendored",
        "--include",
        "build",
        "--include-third-party",
        "--max-files",
        "0",
    ]);
    edit_report(&storage, |report| {
        let report = report.as_object_mut().unwrap();
        for added_since in [
            "max_files",
            "changes",
            "llm_annotated",
            "llm_annotations_dropped",
        ] {
            report.remove(added_since);
        }
        let options = report["source_options"].as_object_mut().unwrap();
        options.remove("arguments");
    });
    for pass in 1..=3 {
        std::fs::write(
            repo.join("src/sample.py"),
            format!("def pass_{pass}():\n    return {pass}\n"),
        )
        .unwrap();
        analyze(&["--incremental", "--saved-options"]);
        let graph = indexed_graph(&storage).unwrap();
        assert!(graph.contains(&format!("pass_{pass}")), "pass {pass}");
        assert!(!graph.contains("left_out"), "pass {pass}: exclusion lost");
        assert!(graph.contains("put_back"), "pass {pass}: inclusion lost");
        edit_report(&storage, |report| {
            let options = report["source_options"]["third_party"].as_str().unwrap();
            assert!(
                options.contains("include_third_party: true"),
                "pass {pass}: {options}"
            );
        });
    }
}

#[test]
fn a_limit_given_with_the_saved_options_is_obeyed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let repo = source(&root, "first", "one");
    std::fs::write(repo.join("src/two.py"), "def two():\n    pass\n").unwrap();
    let analyze = |arguments: &[&str]| {
        cli(&home, &repo)
            .arg("analyze")
            .args(arguments)
            .output()
            .unwrap()
    };
    assert!(analyze(&[]).status.success());
    let saved = ["--incremental", "--saved-options"];
    let refused = analyze(&[&saved[..], &["--max-files", "1"]].concat());
    assert!(!refused.status.success(), "{refused:?}");
    assert!(analyze(&saved).status.success());
}

/// The options must be those of the index as it is once the wait is over.
#[test]
fn an_update_that_waited_uses_the_options_of_the_analysis_it_waited_for() {
    use std::io::BufRead;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (home, storage) = (root.join("home"), root.join("cache"));
    let repo = source(&root, "first", "kept");
    std::fs::create_dir(repo.join("vendored")).unwrap();
    std::fs::write(repo.join("vendored/x.py"), "def left_out():\n    pass\n").unwrap();
    let analyze = |arguments: &[&str]| {
        let mut command = cli(&home, &repo);
        command
            .arg("analyze")
            .args(arguments)
            .env("CODE_EXPLORER_STORAGE_DIR", &storage);
        command
    };
    stdout(analyze(&["--exclude", "vendored"]).output().unwrap());
    let excluding = std::fs::read(storage_of(&storage).join("analyze.json")).unwrap();
    stdout(analyze(&["--force"]).output().unwrap());
    assert!(indexed_graph(&storage).unwrap().contains("left_out"));

    // This test plays the first analysis: it holds the lock, then publishes.
    let file = std::fs::File::options()
        .write(true)
        .open(storage_of(&storage).join("index.lock"))
        .unwrap();
    let mut lock = fd_lock::RwLock::new(file);
    let guard = lock.write().unwrap();
    let mut update = analyze(&["--incremental", "--saved-options"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    std::io::BufReader::new(update.stderr.take().unwrap())
        .read_line(&mut said)
        .unwrap();
    assert!(said.contains("waiting for it to finish"), "{said}");
    std::fs::write(storage_of(&storage).join("analyze.json"), excluding).unwrap();
    drop(guard);
    assert!(update.wait().unwrap().success());
    assert!(!indexed_graph(&storage).unwrap().contains("left_out"));
}

#[cfg(unix)]
#[test]
fn installing_the_hook_again_replaces_its_record_at_once() {
    use std::os::unix::fs::MetadataExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let repo = source(&root, "first", "one");
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(git.success());
    let install = |storage: &str| {
        stdout(
            cli(&home, &repo)
                .args(["hook", "install"])
                .env("CODE_EXPLORER_STORAGE_DIR", root.join(storage))
                .output()
                .unwrap(),
        );
        let record = repo.join(".git/hooks/post-commit.code-explorer/install.json");
        let text = std::fs::read_to_string(&record).unwrap();
        assert!(text.contains(storage), "{text}");
        // A reader that opened the old record keeps it whole.
        std::fs::metadata(record).unwrap().ino()
    };
    assert_ne!(install("cache-one"), install("cache-two"));
}

#[test]
fn legacy_readers_use_the_external_index() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let repo = source(&root, "checkout", "external_symbol");
    let run = |args: &[&str]| {
        stdout(
            cli(&root.join("home"), &repo)
                .env("CODE_EXPLORER_STORAGE_DIR", root.join("cache"))
                .args(args)
                .output()
                .unwrap(),
        )
    };
    run(&["analyze", "--skip-git"]);
    assert!(!run(&["report", "--json"]).is_empty());
    assert!(run(&["trace-files", "external_symbol"]).contains("sample.py"));
    assert!(run(&["trace-import", "missing"]).contains("Log file not found"));
    assert!(run(&["rag-import", "missing"]).contains("Documentation directory not found"));
    assert!(run(&["clean"]).contains("cache"));
    assert!(run(&["clean", "--all"]).contains("projet"));
    assert!(!run(&["demo", "--symbol", "external_symbol"]).contains("No index"));
    let docs = root.join("docs");
    run(&["generate", "docs", "--output-dir", docs.to_str().unwrap()]);
    assert!(docs.is_dir());
    let index = registered_indexes(&root.join("cache/registry.json"))[0].clone();
    assert!(index.is_dir());
    run(&["clean", "--force"]);
    assert!(!index.exists());
    assert!(run(&["clean", "--all"]).contains("No repositories indexed"));
    assert!(!repo.join(".codeexplorer").exists());
}

fn registered_indexes(registry: &Path) -> Vec<std::path::PathBuf> {
    let entries: Vec<Value> = serde_json::from_slice(&std::fs::read(registry).unwrap()).unwrap();
    entries
        .iter()
        .map(|e| e["storagePath"].as_str().unwrap().into())
        .collect()
}

fn clean_batch(external: bool, case: &str) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let cache = root.join("cache");
    let registry = if external {
        cache.clone()
    } else {
        home.join(".codeexplorer")
    }
    .join("registry.json");
    let command = |cwd: &Path| {
        let mut cmd = cli(&home, cwd);
        if external {
            cmd.env("CODE_EXPLORER_STORAGE_DIR", &cache);
        }
        cmd
    };
    let first = source(&root, "one", "first");
    let second = source(&root, "two", "second");
    for repo in [&first, &second] {
        stdout(
            command(repo)
                .args(["analyze", "--skip-git"])
                .output()
                .unwrap(),
        );
    }
    let indexes = registered_indexes(&registry);
    assert!(indexes.iter().all(|p| p.is_dir()));
    let witness = root.join("witness");
    std::fs::create_dir(&witness).unwrap();
    let mut entries: Vec<Value> =
        serde_json::from_slice(&std::fs::read(&registry).unwrap()).unwrap();
    match case {
        "gone" => std::fs::remove_dir_all(&first).unwrap(),
        "forged" => entries[0]["storagePath"] = json!(witness),
        "relative" => entries[0]["storagePath"] = json!("witness"),
        "parent" => entries[0]["storagePath"] = json!(first.join("../..").join("witness")),
        #[cfg(unix)]
        "link" | "current" => {
            std::fs::rename(&indexes[0], root.join("saved")).unwrap();
            std::os::unix::fs::symlink(&witness, &indexes[0]).unwrap();
        }
        _ => unreachable!(),
    }
    std::fs::write(&registry, serde_json::to_vec(&entries).unwrap()).unwrap();
    let out = if case == "current" {
        command(&first).args(["clean", "--force"]).output().unwrap()
    } else {
        command(&root)
            .args(["clean", "--all", "--force"])
            .output()
            .unwrap()
    };
    assert!(witness.is_dir(), "{case}: witness deleted");
    assert_eq!(indexes[1].exists(), case == "current", "{case}: next entry");
    if case == "gone" {
        stdout(out);
        assert!(!indexes[0].exists());
        assert!(registered_indexes(&registry).is_empty());
    } else {
        assert!(!out.status.success() && !out.stderr.is_empty());
        assert!(indexes[0].exists());
        if matches!(case, "current" | "link") {
            assert!(indexes[0].is_symlink());
        }
        assert_eq!(
            registered_indexes(&registry)[0],
            Path::new(entries[0]["storagePath"].as_str().unwrap())
        );
    }
}

#[test]
fn clean_local_forgery() {
    clean_batch(false, "forged");
}
#[test]
fn clean_external_forgery() {
    clean_batch(true, "forged");
}
#[test]
fn clean_relative() {
    clean_batch(false, "relative");
}
#[test]
fn clean_parent() {
    clean_batch(false, "parent");
}
#[test]
fn clean_orphan() {
    clean_batch(true, "gone");
}
#[cfg(unix)]
#[test]
fn clean_links() {
    for external in [false, true] {
        clean_batch(external, "link");
    }
}
#[cfg(unix)]
#[test]
fn clean_current_link() {
    for external in [false, true] {
        clean_batch(external, "current");
    }
}

#[test]
fn clean_explicit_storage() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let repo = source(&root, "checkout", "hello");
    let cache = root.join("cache");
    let run = |args: &[&str]| {
        stdout(
            cli(&root.join("home"), &repo)
                .args(args)
                .arg("--storage-dir")
                .arg(&cache)
                .output()
                .unwrap(),
        )
    };
    run(&["analyze", "--skip-git"]);
    let index = registered_indexes(&cache.join("registry.json"))[0].clone();
    assert!(index.is_dir());
    run(&["clean", "--force"]);
    assert!(!index.exists());
}

#[cfg(unix)]
#[test]
fn replacing_a_vault_or_uninstalling_a_hook_refuses_links() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let repo = source(&root, "checkout", "hello");
    let run = |args: &[&str]| cli(&root.join("home"), &repo).args(args).output().unwrap();
    stdout(run(&["analyze", "--skip-git"]));
    let docs = root.join("docs");
    let outside = root.join("outside");
    let vault = outside.join("obsidian_vault");
    std::fs::create_dir_all(&vault).unwrap();
    let witness = vault.join("witness");
    std::fs::write(&witness, "keep").unwrap();
    std::fs::create_dir(&docs).unwrap();
    symlink(&vault, docs.join("obsidian_vault")).unwrap();
    let alias = root.join("alias");
    symlink(&outside, &alias).unwrap();
    for dir in [docs, alias] {
        assert!(!run(&[
            "generate",
            "obsidian",
            "--output-dir",
            dir.to_str().unwrap()
        ])
        .status
        .success());
        assert!(witness.is_file());
    }
    assert!(Command::new("git")
        .current_dir(&repo)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    stdout(run(&["hook", "install"]));
    let state = repo.join(".git/hooks/post-commit.code-explorer");
    let saved = root.join("saved");
    std::fs::rename(&state, &saved).unwrap();
    symlink(&saved, &state).unwrap();
    assert!(!run(&["hook", "uninstall"]).status.success());
    assert!(saved.join("install.json").is_file());
    assert!(state.is_symlink());
}

fn relative_export(target: &str, dir: &str) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = source(root, "checkout", "hello");
    if target == "all" {
        // DOCX generation needs at least one documented community.
        let mut code = String::from("def hello(): return 17\n");
        for i in 0..12 {
            code.push_str(&format!(
                "def step{i}(): return hello() + step{}()\n",
                (i + 1) % 12
            ));
        }
        std::fs::write(repo.join("src/sample.py"), code).unwrap();
    }
    let run = |args: &[&str]| cli(&root.join("home"), &repo).args(args).output().unwrap();
    stdout(run(&["analyze", "--skip-git"]));
    #[cfg(unix)]
    if dir.starts_with("alias/") {
        std::os::unix::fs::symlink(root, repo.join("alias")).unwrap();
    }
    let mut generate = cli(&root.join("home"), &repo);
    generate.args(["generate", target, "--path", ".", "--output-dir", dir]);
    if target == "all" {
        // Stop at the PDF stage, after Obsidian, without requiring a browser.
        // An empty PATH does not hide Node on Windows, where it is also found
        // in Program Files, so make the renderer runtime incomplete as well.
        let output = generate
            .env("CODE_EXPLORER_MERMAID_PLACEHOLDER", "1")
            .env_remove("CODE_EXPLORER_KROKI_URL")
            .env("PATH", "")
            .env("CODE_EXPLORER_EXPORT_RUNTIME", root.join("no-runtime"))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{output:?}");
        assert!(
            stderr.contains("Node.js not found") || stderr.contains("Runtime d'export incomplet"),
            "{output:?}"
        );
    } else {
        stdout(generate.output().unwrap());
    }
    assert!(repo.join(dir).join("obsidian_vault/Symboles").is_dir());
}

#[test]
fn obsidian_accepts_relative_output() {
    relative_export("obsidian", "deliverables");
}
#[test]
fn all_accepts_relative_output() {
    relative_export("all", "./exports");
}
#[cfg(unix)]
#[test]
fn output_allows_link_above_root() {
    relative_export("obsidian", "alias/docs");
}

fn relative_storage(env: bool, cache: &str) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = source(root, "checkout", "hello");
    #[cfg(unix)]
    if cache.starts_with("alias/") {
        std::os::unix::fs::symlink(root, root.join("alias")).unwrap();
    }
    let run = |args: &[&str]| {
        let mut cmd = cli(&root.join("home"), root);
        cmd.args(args);
        if env {
            cmd.env("CODE_EXPLORER_STORAGE_DIR", cache);
        } else {
            cmd.args(["--storage-dir", cache]);
        }
        stdout(cmd.output().unwrap())
    };
    run(&["analyze", repo.to_str().unwrap(), "--skip-git"]);
    let registry = root.join(cache).join("registry.json");
    let index = registered_indexes(&registry)[0].clone();
    assert!(index.is_dir());
    run(&["clean", "--all", "--force"]);
    assert!(!index.exists());
    assert!(registered_indexes(&registry).is_empty());
}
#[test]
fn clean_relative_storage_env() {
    relative_storage(true, "./cache");
}
#[test]
fn clean_relative_storage_option() {
    relative_storage(false, "cache");
}
#[cfg(unix)]
#[test]
fn storage_allows_link_above_root() {
    relative_storage(false, "alias/cache");
}

#[test]
fn registry_rejects_empty_relative_parent_and_root_repositories() {
    use code_explorer_core::storage::repo_manager::{read_registry_from, IndexStorage};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let repo = source(&root, "checkout", "hello");
    let home = root.join("home");
    stdout(
        cli(&home, &repo)
            .args(["analyze", "--skip-git"])
            .output()
            .unwrap(),
    );
    let registry = home.join(".codeexplorer/registry.json");
    let mut entries: Vec<Value> =
        serde_json::from_slice(&std::fs::read(&registry).unwrap()).unwrap();
    // Written as text: joining onto a canonical Windows path resolves "..".
    let parent = format!(
        "{}{sep}..{sep}checkout{sep}projet",
        root.join("checkout").display(),
        sep = std::path::MAIN_SEPARATOR
    );
    // Exercise validation alone. Never pass a system root to a deletion command.
    for path in [
        Path::new(""),
        Path::new("relative"),
        Path::new(&parent),
        root.ancestors().last().unwrap(),
    ] {
        entries[0]["path"] = json!(path);
        std::fs::write(&registry, serde_json::to_vec(&entries).unwrap()).unwrap();
        let entry = &read_registry_from(&registry).unwrap()[0];
        assert!(
            IndexStorage::default()
                .clean_path(Path::new(&entry.path))
                .is_err(),
            "{path:?}"
        );
    }
}

#[test]
fn clean_current_rejects_mismatched_index() {
    for external in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let repo = source(root, "checkout", "hello");
        let home = root.join("home");
        let cache = root.join("cache");
        let run = |args: &[&str]| {
            let mut cmd = cli(&home, &repo);
            if external {
                cmd.env("CODE_EXPLORER_STORAGE_DIR", &cache);
            }
            cmd.args(args).output().unwrap()
        };
        stdout(run(&["analyze", "--skip-git"]));
        let registry = if external {
            cache.clone()
        } else {
            home.join(".codeexplorer")
        }
        .join("registry.json");
        let index = registered_indexes(&registry)[0].clone();
        let witness = root.join("witness");
        std::fs::create_dir(&witness).unwrap();
        let mut entries: Vec<Value> =
            serde_json::from_slice(&std::fs::read(&registry).unwrap()).unwrap();
        entries[0]["storagePath"] = json!(witness);
        let bytes = serde_json::to_vec(&entries).unwrap();
        std::fs::write(&registry, &bytes).unwrap();
        let output = run(&["clean", "--force"]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Unexpected index path"));
        assert!(index.is_dir() && witness.is_dir());
        assert_eq!(std::fs::read(&registry).unwrap(), bytes);
    }
}

#[cfg(unix)]
#[test]
fn shared_export_refuses_linked_vault() {
    let temp = tempfile::tempdir().unwrap();
    let docs = temp.path().join(".codeexplorer/docs");
    std::fs::create_dir_all(&docs).unwrap();
    let vault = docs.join("obsidian_vault");
    let outside = temp.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, &vault).unwrap();
    let result = code_explorer_output::obsidian::generate_obsidian_vault(
        &Default::default(),
        &docs,
        &Default::default(),
    );
    assert!(result.is_err() && vault.is_symlink());
}

#[test]
fn clean_storage_from_parent_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = source(root, "checkout", "hello");
    let run = |args: &[&str]| {
        stdout(
            cli(&root.join("home"), &repo)
                .args(args)
                .args(["--storage-dir", "../cache"])
                .output()
                .unwrap(),
        )
    };
    run(&["analyze", ".", "--skip-git"]);
    let registry = root.join("checkout/cache/registry.json");
    let index = registered_indexes(&registry)[0].clone();
    assert!(index.is_absolute() && index.is_dir());
    run(&["clean", "--all", "--force"]);
    assert!(!index.exists());
}

#[test]
fn user_storage_rejects_empty_and_filesystem_root() {
    use code_explorer_core::storage::repo_manager::user_root;
    let cwd = std::env::current_dir().unwrap();
    let root = cwd.ancestors().last().unwrap();
    assert!(user_root(Path::new("")).is_err());
    assert!(user_root(root).is_err());
    assert!(user_root(&root.join("cache/..")).is_err());
}

fn check_local_clean(home: &Path, repo: &Path) {
    stdout(
        cli(home, repo)
            .args(["analyze", "--skip-git"])
            .output()
            .unwrap(),
    );
    assert!(repo.join(".codeexplorer").is_dir());
    stdout(cli(home, repo).args(["clean", "--force"]).output().unwrap());
    assert!(!repo.join(".codeexplorer").exists());
}

#[test]
fn clean_local_relative_home() {
    let temp = tempfile::tempdir().unwrap();
    let repo = source(temp.path(), "checkout", "hello");
    check_local_clean(Path::new("../home"), &repo);
}

#[cfg(unix)]
#[test]
fn clean_local_linked_ancestor() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = source(root, "checkout", "hello");
    std::os::unix::fs::symlink(root, root.join("alias")).unwrap();
    check_local_clean(&root.join("alias/home"), &repo);
}

#[cfg(unix)]
#[test]
fn clean_local_protects_registry_and_refuses_linked_registry_dir() {
    let temp = tempfile::tempdir().unwrap();
    let repo = source(temp.path(), "checkout", "hello");
    let index = repo.join(".codeexplorer");
    std::fs::create_dir(&index).unwrap();
    let clean = |home: &Path| {
        cli(home, &repo)
            .args(["clean", "--force"])
            .output()
            .unwrap()
    };
    let output = clean(Path::new("."));
    assert!(String::from_utf8_lossy(&output.stderr).contains("registry directory"));
    let home = temp.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::os::unix::fs::symlink(&index, home.join(".codeexplorer")).unwrap();
    let output = clean(&home);
    assert!(String::from_utf8_lossy(&output.stderr).contains("link"));
    assert!(index.is_dir());
}
