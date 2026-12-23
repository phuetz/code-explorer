//! `update_index` over a real stdio session, against real indexes.
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

struct Bench {
    _temp: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
}

impl Bench {
    /// A repository indexed outside its folder, as `CODE_EXPLORER_STORAGE_DIR` asks.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let bench = Self {
            repo: root.join("projet"),
            root,
            _temp: temp,
        };
        bench.write("src/value.ts", "export function value() { return 1; }\n");
        bench.write(
            "src/client.ts",
            "import { value } from './value';\nexport function run() { return value(); }\n",
        );
        bench.write("vendored/skip.ts", "export function skipped() {}\n");
        bench
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.repo.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_code-explorer"));
        command
            .current_dir(&self.repo)
            .env("CODE_EXPLORER_HOME", self.root.join("home"))
            .env("CODE_EXPLORER_STORAGE_DIR", self.root.join("cache"))
            .env("GIT_CEILING_DIRECTORIES", &self.root);
        command
    }

    fn analyze(&self, arguments: &[&str]) {
        let output = self
            .command()
            .arg("analyze")
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    fn server(&self, arguments: &[&str]) -> Server {
        let mut child = self
            .command()
            .arg("mcp")
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Server {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }

    fn graph(&self) -> Vec<u8> {
        let bucket = std::fs::read_dir(self.root.join("cache"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.is_dir())
            .unwrap();
        std::fs::read(bucket.join(".codeexplorer/graph.bin")).unwrap()
    }
}

struct Server {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Server {
    fn send(&mut self, id: u64, tool: &str, arguments: Value) {
        let request = json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments},
        });
        writeln!(self.input.as_mut().unwrap(), "{request}").unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line:?}"))
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.send(1, tool, arguments);
        self.receive()
    }

    fn update(&mut self, arguments: Value) -> Value {
        answer(&self.call("update_index", arguments))
    }

    fn tools(&mut self) -> Vec<String> {
        let request = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list"});
        writeln!(self.input.as_mut().unwrap(), "{request}").unwrap();
        self.receive()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

fn answer(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{response}"));
    serde_json::from_str(text).unwrap()
}

fn counts(update: &Value) -> [u64; 4] {
    ["added", "modified", "removed", "filesParsed"].map(|name| update[name].as_u64().unwrap())
}

#[test]
fn an_edit_is_served_after_update_index_without_a_restart() {
    let bench = Bench::new();
    bench.analyze(&["--exclude", "vendored"]);
    let mut server = bench.server(&["--allow-update"]);
    let before = server.call("context", json!({"name": "value"}));
    assert!(before.to_string().contains("run"), "{before}");

    bench.write(
        "src/value.ts",
        "export function value() { return fresh(); }\nfunction fresh() { return 2; }\n",
    );
    bench.write("src/new.ts", "export function added() {}\n");
    for (tool, arguments) in [
        ("query", json!({"query": "value"})),
        ("context", json!({"name": "value"})),
        ("impact", json!({"target": "value"})),
    ] {
        let stale = server.call(tool, arguments);
        let notice = stale["result"]["content"][1]["text"].as_str();
        assert!(
            notice.is_some_and(|text| text.contains("Call update_index")),
            "{stale}"
        );
    }
    let update = server.update(json!({}));
    assert_eq!(update["status"], "up_to_date", "{update}");
    assert_eq!(counts(&update), [1, 1, 0, 2], "{update}");
    assert_eq!(update["filesTotal"], 3, "{update}");
    assert!(update["fullParseReason"].is_null(), "{update}");

    let fresh = server.call("context", json!({"name": "fresh"}));
    assert!(fresh.to_string().contains("value"), "{fresh}");
    assert!(
        fresh["result"]["_meta"]["staleWarning"].is_null(),
        "{fresh}"
    );
    assert_eq!(fresh["result"]["content"].as_array().unwrap().len(), 1);
    // The caller, never edited, still reaches the edited function.
    let impact = server.call(
        "impact",
        json!({"target": "value", "direction": "upstream"}),
    );
    assert!(impact.to_string().contains("run"), "{impact}");
    // The exclusion asked at the first analysis still holds.
    let skipped = server.call("context", json!({"name": "skipped"}));
    assert!(!skipped.to_string().contains("vendored/"), "{skipped}");

    std::fs::remove_file(bench.repo.join("src/new.ts")).unwrap();
    std::fs::rename(
        bench.repo.join("src/value.ts"),
        bench.repo.join("src/moved.ts"),
    )
    .unwrap();
    let update = server.update(json!({"repo": "projet"}));
    assert_eq!(counts(&update), [1, 0, 2, 1], "{update}");
    drop(server);

    let updated = bench.graph();
    bench.analyze(&["--exclude", "vendored", "--force"]);
    assert!(updated == bench.graph(), "the graphs differ");
    assert!(!bench.repo.join(".codeexplorer").exists());
}

#[test]
fn update_index_is_offered_and_accepted_only_on_request() {
    let bench = Bench::new();
    bench.analyze(&[]);
    for (arguments, published) in [
        (&[][..], 8),
        (&["--all-tools"], 28),
        (&["--all-tools", "--sfd-tools"], 31),
    ] {
        let mut server = bench.server(arguments);
        let tools = server.tools();
        assert_eq!(tools.len(), published);
        assert!(!tools.iter().any(|name| name == "update_index"));
        let refused = server.call("update_index", json!({}));
        assert_eq!(refused["error"]["message"], "Unknown tool: update_index");
    }
    let mut server = bench.server(&["--allow-update"]);
    let tools = server.tools();
    assert_eq!(tools.len(), 9);
    assert!(tools.iter().any(|name| name == "update_index"));
}

#[test]
fn update_index_refuses_what_is_not_a_registered_repository() {
    let bench = Bench::new();
    bench.analyze(&[]);
    let mut server = bench.server(&["--allow-update"]);
    let other = bench.root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("a.ts"), "export function a() {}\n").unwrap();
    let refused = server.call("update_index", json!({"repo": other}));
    assert_eq!(
        refused["error"]["data"]["code"], "REPO_NOT_FOUND",
        "{refused}"
    );
    // An index lying on disk does not make its folder a registered repository.
    let registry = bench.root.join("cache/registry.json");
    std::fs::write(&registry, "[]").unwrap();
    let read = server.call("context", json!({"name": "value", "repo": bench.repo}));
    assert!(read["result"].is_object(), "{read}");
    let refused = server.call("update_index", json!({"repo": bench.repo}));
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not a registered repository"),
        "{refused}"
    );
    for wrong in [
        json!({"repo": 3}),
        json!({"wait_seconds": -1}),
        json!({"wait_seconds": 601}),
    ] {
        let refused = server.call("update_index", wrong);
        assert_eq!(refused["error"]["data"]["code"], "INVALID_ARGUMENTS");
    }
}

#[test]
fn an_unfinished_update_answers_in_time_and_gives_its_result_later() {
    let bench = Bench::new();
    bench.analyze(&[]);
    let mut server = bench.server(&["--allow-update"]);
    bench.write("src/late.ts", "export function late() {}\n");
    let started = server.update(json!({"wait_seconds": 0}));
    assert_eq!(started["status"], "running", "{started}");
    // Other questions are answered in the meantime.
    let other = server.call("list_repos", json!({}));
    assert!(other["result"].is_object(), "{other}");
    std::thread::sleep(std::time::Duration::from_secs(4));
    let finished = server.update(json!({}));
    assert_eq!(finished["status"], "up_to_date", "{finished}");
    assert_eq!(counts(&finished), [1, 0, 0, 1], "{finished}");
}

#[test]
fn simultaneous_updates_from_two_servers_leave_one_sound_index() {
    let bench = Bench::new();
    bench.analyze(&[]);
    let mut servers = [
        bench.server(&["--allow-update"]),
        bench.server(&["--allow-update"]),
    ];
    for round in 0..3 {
        for file in 0..4 {
            bench.write(
                &format!("src/m{file}.ts"),
                &format!("export function f{file}_{round}() {{}}\n"),
            );
        }
        for server in &mut servers {
            server.send(1, "update_index", json!({}));
            server.send(2, "update_index", json!({}));
        }
        for server in &mut servers {
            for _ in 0..2 {
                let update = answer(&server.receive());
                assert_eq!(update["status"], "up_to_date", "{update}");
            }
            let found = server.call("context", json!({"name": format!("f3_{round}")}));
            assert!(found.to_string().contains("src/m3.ts"), "{found}");
            assert!(found["result"]["_meta"]["staleWarning"].is_null());
        }
    }
    drop(servers);
    let updated = bench.graph();
    bench.analyze(&["--force"]);
    assert!(updated == bench.graph(), "the graphs differ");
}

#[test]
fn a_network_server_never_offers_update_index() {
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(["serve", "--allow-update"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let mut backend = code_explorer_mcp::backend::local::LocalBackend::new()
        .with_all_tools(true)
        .with_sfd_tools(true);
    assert!(!backend.mcp_tool_allowed("update_index"));
    let refused = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(backend.call_tool("update_index", &json!({})))
        .unwrap_err();
    assert_eq!(refused.to_string(), "Unknown tool: update_index");
}
