//! Regressions for wiki destination, repository naming and enrichment dispatch.
use code_explorer_core::graph::{
    types::{GraphNode, NodeLabel, NodeProperties},
    KnowledgeGraph,
};
use std::{fs, process::Command};

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("mini-boutique");
    fs::create_dir_all(repo.join(".codeexplorer")).unwrap();
    let mut graph = KnowledgeGraph::new();
    graph.add_node(GraphNode {
        id: "community:0".into(),
        label: NodeLabel::Community,
        properties: NodeProperties {
            name: "unnamed".into(),
            heuristic_label: None,
            ..Default::default()
        },
    });
    code_explorer_db::snapshot::save_snapshot(&graph, &repo.join(".codeexplorer/graph.bin"))
        .unwrap();
    root
}

fn generate(root: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(["generate", "wiki", "--path"])
        .arg(root.join("mini-boutique"))
        .args(extra)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env_remove("CODE_EXPLORER_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .output()
        .unwrap()
}

#[test]
fn wiki_requested_destination_and_repository_name() {
    let root = fixture();
    let out = root.path().join("requested");
    let result = generate(root.path(), &["--output-dir", out.to_str().unwrap()]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        out.join("mini-boutique.md").is_file(),
        "wiki missing from requested directory"
    );
    assert!(!root.path().join("mini-boutique/wiki").exists());
}

#[test]
fn wiki_default_repository_name() {
    let root = fixture();
    assert!(generate(root.path(), &[]).status.success());
    assert!(root
        .path()
        .join("mini-boutique/wiki/mini-boutique.md")
        .is_file());
}

#[test]
fn wiki_enrich_requires_provider_like_docs() {
    let root = fixture();
    let result = generate(root.path(), &["--enrich", "--enrich-profile", "fast"]);
    assert!(
        !result.status.success(),
        "--enrich silently ignored without provider"
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("fournisseur LLM"));
}

#[test]
fn wiki_enrich_calls_provider_and_applies_lead() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{self, TryRecvError};
    use std::time::Duration;
    let root = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let home = root.path().join("home/.codeexplorer");
    fs::create_dir_all(&home).unwrap();
    fs::write(
        home.join("chat-config.json"),
        serde_json::json!({
            "provider":"ollama", "base_url":base, "model":"claude-haiku-5-5",
            "max_tokens":4096, "enrichment":{"monolithic_max_tokens_floor":4096,
            "profiles":{"fast":{"max_retries":0}}}
        })
        .to_string(),
    )
    .unwrap();
    let (stop, stopped) = mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Accepted sockets inherit nonblocking mode on Windows.
                    // Read the request with the bounded blocking timeout below.
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut bytes = Vec::new();
                    let mut buffer = [0; 4096];
                    loop {
                        let n = stream.read(&mut buffer).unwrap();
                        assert!(n > 0);
                        bytes.extend_from_slice(&buffer[..n]);
                        if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                            let header = String::from_utf8_lossy(&bytes[..pos]).to_lowercase();
                            let len: usize = header
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .unwrap()
                                .trim()
                                .parse()
                                .unwrap();
                            if bytes.len() >= pos + 4 + len {
                                break;
                            }
                        }
                    }
                    let body = serde_json::json!({"choices":[{"message":{"content":[
                        {"type":"thinking", "thinking":"Ignored reasoning"},
                        {"type":"text", "text":"{\"lead\":\"Enrichissement témoin du wiki.\",\"section_augments\":[],\"related_pages\":[]}"}
                    ]}, "finish_reason":"stop"}]}).to_string();
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
                    return true;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => match stopped.try_recv() {
                    Err(TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Ok(()) | Err(TryRecvError::Disconnected) => return false,
                },
                Err(e) => panic!("{e}"),
            }
        }
    });
    let out = root.path().join("enriched");
    let result = generate(
        root.path(),
        &[
            "--output-dir",
            out.to_str().unwrap(),
            "--enrich",
            "--enrich-profile",
            "fast",
        ],
    );
    // Keep accepting while the CLI runs, including a slow first startup.
    // Dropping the sender also stops the server if the client path unwinds.
    drop(stop);
    let called = server.join().unwrap();
    assert!(
        called,
        "wiki never called the provider\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let page = fs::read_to_string(out.join("mini-boutique.md")).unwrap();
    assert!(page.contains("Enrichissement témoin du wiki."));
    assert!(!page.contains("Ignored reasoning"));
}
