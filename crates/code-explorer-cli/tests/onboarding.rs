use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

const CLI: &str = env!("CARGO_BIN_EXE_code-explorer");

fn cli(home: &Path, repo: &Path) -> Command {
    let mut cmd = Command::new(CLI);
    cmd.current_dir(repo)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", home.join("roaming"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("CODE_EXPLORER_HOME", home.join("index"))
        .env_remove("CODEX_HOME")
        .env_remove("CODE_EXPLORER_STORAGE_DIR");
    cmd
}

fn ok(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn json(out: Output) -> Value {
    serde_json::from_str(&ok(out)).unwrap()
}

#[test]
fn ten_profiles_preview_backup_and_no_second_write() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("project");
    fs::create_dir(&repo).unwrap();
    let desktop = if cfg!(windows) {
        home.join("roaming")
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    let files = [
        ("claude", home.join(".claude.json")),
        (
            "claude-desktop",
            desktop.join("Claude/claude_desktop_config.json"),
        ),
        ("codex", home.join(".codex/config.toml")),
        ("cursor", home.join(".cursor/mcp.json")),
        ("vscode", desktop.join("Code/User/mcp.json")),
        ("windsurf", home.join(".codeium/windsurf/mcp_config.json")),
        ("gemini", home.join(".gemini/settings.json")),
        ("opencode", home.join(".config/opencode/opencode.json")),
        ("antigravity", home.join(".gemini/config/mcp_config.json")),
        ("code-buddy", home.join(".codebuddy/mcp.json")),
    ];
    let run = |args: &[&str]| {
        json(
            cli(&home, &repo)
                .env("PATH", &repo)
                .arg("mcp-install")
                .args(args)
                .output()
                .unwrap(),
        )
    };
    let absent = run(&["--detect", "--dry-run", "--json"]);
    assert_eq!(absent["clients"].as_array().unwrap().len(), 10);
    assert!(absent["clients"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["detected"] == false));
    assert!(!home.exists());
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    let google = run(&["--detect", "--dry-run", "--json"]);
    let detected: Vec<_> = google["clients"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["selected"] == true)
        .map(|p| p["client"].as_str().unwrap())
        .collect();
    assert_eq!(detected, ["antigravity"]);
    fs::create_dir_all(home.join(".gemini/tmp")).unwrap();
    fs::create_dir_all(home.join(".claude")).unwrap();
    for (_, path) in &files {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    let empty_profiles = run(&["--detect", "--dry-run", "--json"]);
    assert!(empty_profiles["clients"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["detected"] == true));
    for (client, path) in &files {
        assert!(!path.exists());
        fs::write(
            path,
            if *client == "codex" {
                "# keep\nmodel = 'existing'\n"
            } else {
                "{\"keep\":42}\n"
            },
        )
        .unwrap();
    }
    let preview = run(&["--detect", "--dry-run", "--json"]);
    assert!(preview["instructions"].as_array().unwrap().is_empty());
    assert_eq!(run(&["--detect", "--json"])["clients"], preview["clients"]);
    let mut times = Vec::new();
    for (name, path) in &files {
        let p = preview["clients"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["client"] == *name)
            .unwrap();
        assert_eq!(Path::new(p["path"].as_str().unwrap()), path);
        let content = fs::read_to_string(path).unwrap();
        assert_eq!(p["content"], content);
        let backup = PathBuf::from(format!("{}.bak", path.display()));
        let original = fs::read_to_string(&backup).unwrap();
        if *name == "codex" {
            assert!(original.starts_with("# keep\n"));
            let doc: toml_edit::Document = content.parse().unwrap();
            assert_eq!(doc["model"].as_str(), Some("existing"));
            assert_eq!(
                doc["mcp_servers"]["code_explorer"]["command"].as_str(),
                Some(CLI)
            );
            assert_eq!(
                doc["mcp_servers"]["code_explorer"]["args"]
                    .as_array()
                    .unwrap()
                    .get(0)
                    .unwrap()
                    .as_str(),
                Some("mcp")
            );
        } else {
            assert_eq!(original, "{\"keep\":42}\n");
            let doc: Value = serde_json::from_str(&content).unwrap();
            assert_eq!(doc["keep"], 42);
            match *name {
                "opencode" => {
                    let entry = &doc["mcp"]["code-explorer"];
                    assert_eq!(entry["type"], "local");
                    assert_eq!(entry["command"], serde_json::json!([CLI, "mcp"]));
                }
                _ => {
                    let entry = match *name {
                        "vscode" => &doc["servers"]["code-explorer"],
                        "code-buddy" => &doc["mcpServers"]["code-explorer"]["transport"],
                        _ => &doc["mcpServers"]["code-explorer"],
                    };
                    if matches!(*name, "vscode" | "code-buddy") {
                        assert_eq!(entry["type"], "stdio");
                    }
                    assert_eq!(entry["command"], CLI);
                    assert_eq!(entry["args"], serde_json::json!(["mcp"]));
                }
            }
        }
        for f in [path, &backup] {
            times.push((f.clone(), f.metadata().unwrap().modified().unwrap()));
        }
    }
    let again = run(&["--detect", "--json"]);
    assert!(again["clients"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["changed"] == false));
    for (path, time) in times {
        assert_eq!(path.metadata().unwrap().modified().unwrap(), time);
    }
    assert_eq!(fs::read_dir(repo).unwrap().count(), 0);
}

#[test]
fn existing_jsonc_and_invalid_config_are_preserved() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("opencode.jsonc");
    fs::write(
        &path,
        "{\n // keep this comment\n \"mcp\": {\"servers\": {}},\n}\n",
    )
    .unwrap();
    let run = || {
        cli(tmp.path(), tmp.path())
            .args([
                "mcp-install",
                "--client",
                "opencode",
                "--scope",
                "project",
                "--json",
            ])
            .output()
            .unwrap()
    };
    let plan = json(run());
    let actual = fs::read_to_string(&path).unwrap();
    assert!(actual.contains("// keep this comment"));
    let doc = jsonc_parser::parse_to_serde_value(&actual, &Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(doc["mcp"]["servers"]["code-explorer"]["type"], "local");
    assert_eq!(plan["clients"][0]["content"], actual);
    assert_eq!(json(run())["clients"][0]["changed"], false);
    let original_backup = fs::read(path.with_extension("jsonc.bak")).unwrap();
    fs::write(&path, r#"{"mcp": {}, "mcp": {}}"#).unwrap();
    assert!(!run().status.success());
    fs::write(&path, "").unwrap();
    assert!(run().status.success());
    assert_eq!(
        fs::read(path.with_extension("jsonc.bak")).unwrap(),
        original_backup
    );
    assert_eq!(fs::read(path.with_extension("jsonc.bak.1")).unwrap(), b"");
    fs::write(&path, "{ broken ").unwrap();
    let previous_backup = fs::read(path.with_extension("jsonc.bak")).unwrap();
    assert!(!run().status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ broken ");
    assert_eq!(
        previous_backup,
        fs::read(path.with_extension("jsonc.bak")).unwrap()
    );
}

fn git(repo: &Path, args: &[&str]) -> String {
    ok(Command::new("git")
        .current_dir(repo)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap())
}

#[test]
fn post_commit_chains_indexes_and_restores() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let home = tmp.path().join("home");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&home).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "core.hooksPath", "local hooks"]);
    let dir = repo.join("local hooks");
    let original = dir.join("post-commit");
    let hook = |action| ok(cli(&home, &repo).args(["hook", action]).output().unwrap());
    hook("install");
    hook("uninstall");
    assert!(!dir.exists());
    fs::create_dir(&dir).unwrap();
    let bytes = b"#!/bin/sh\nprintf 'previous\\n' >> previous-ran\n";
    fs::write(&original, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&original, fs::Permissions::from_mode(0o751)).unwrap();
    }
    hook("install");
    hook("install");
    fs::write(repo.join("hello.py"), "def first_symbol(): pass\n").unwrap();
    git(&repo, &["add", "hello.py"]);
    let commit = |msg| {
        ok(Command::new("git")
            .current_dir(&repo)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("CODE_EXPLORER_HOME", home.join("index"))
            .env_remove("CODE_EXPLORER_STORAGE_DIR")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qam",
                msg,
            ])
            .output()
            .unwrap())
    };
    commit("first");
    fs::write(repo.join("hello.py"), "def second_symbol(): pass\n").unwrap();
    commit("second");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let out = cli(&home, &repo)
            .args(["status", "--json"])
            .output()
            .unwrap();
        let data: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        if data["status"] == "INDEXED" && data["changed_source_files"] == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "index did not catch up: {data}");
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        fs::read_to_string(repo.join("previous-ran"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    hook("uninstall");
    assert_eq!(fs::read(&original).unwrap(), bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            original.metadata().unwrap().permissions().mode() & 0o777,
            0o751
        );
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn commit_closes_its_pipes_while_the_analyzer_waits_and_reports_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let home = tmp.path().join("home");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&home).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "core.hooksPath", ".git/hooks"]);
    ok(cli(&home, &repo)
        .args(["hook", "install"])
        .output()
        .unwrap());
    let state = repo.join(".git/hooks/post-commit.code-explorer");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(state.join("worker.lock"))
        .unwrap();
    let mut worker = fd_lock::RwLock::new(lock);
    let hold = worker.write().unwrap();
    let invalid_storage = home.join("ordinary-file");
    fs::write(&invalid_storage, b"cannot hold an index").unwrap();
    let mut commit = Command::new("git");
    commit
        .current_dir(&repo)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("CODE_EXPLORER_STORAGE_DIR", invalid_storage)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            "held worker",
        ]);
    let (send, receive) = std::sync::mpsc::channel();
    let git_thread = thread::spawn(move || {
        let _ = send.send(commit.output());
    });
    let completed = receive.recv_timeout(Duration::from_secs(8));
    drop(hold);
    drop(worker);
    git_thread.join().unwrap();
    ok(completed
        .expect("Git waited for the background process")
        .unwrap());
    assert_eq!(git(&repo, &["rev-list", "--count", "HEAD"]).trim(), "1");
    let deadline = Instant::now() + Duration::from_secs(15);
    while !fs::read_to_string(state.join("analysis.log"))
        .unwrap_or_default()
        .contains("incremental analysis failed")
    {
        assert!(Instant::now() < deadline, "analysis failure was not logged");
        thread::sleep(Duration::from_millis(50));
    }
    ok(cli(&home, &repo)
        .args(["hook", "uninstall"])
        .output()
        .unwrap());
}
