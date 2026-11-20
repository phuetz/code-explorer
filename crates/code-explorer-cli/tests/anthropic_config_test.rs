//! Black-box tests of `code-explorer config test` against a local server that
//! replays RECORDED Anthropic 5.5 responses (see
//! `crates/code-explorer-core/tests/fixtures/anthropic-5-5/`).
//!
//! The binary runs with an isolated HOME; the API key is a fake one.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

const FAKE_KEY: &str = "fake-key-QRSTUVWXYZ0123456789-FAKEKEY-wxyz";

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../code-explorer-core/tests/fixtures/anthropic-5-5")
        .join(name);
    let raw =
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()));
    if name == "b-plain.json" {
        // config test now exercises an enrichment, not a greeting.
        let mut response: serde_json::Value = serde_json::from_str(&raw).unwrap();
        response["choices"][0]["message"]["content"] = serde_json::json!(
            "{\"lead\":\"Hello. Documentation synthétique enrichie.\",\"section_augments\":[],\"related_pages\":[],\"relevant_source_ids\":[]}"
        );
        response.to_string()
    } else {
        raw
    }
}

struct Mock {
    base_url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

fn serve(status: u16, body: String) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = requests.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let (header_end, content_length) = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break (buf.len(), 0);
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    break (pos + 4, len);
                }
            };
            while buf.len() < header_end + content_length {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            recorded
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[header_end.min(buf.len())..]).to_string());
            let response = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    Mock {
        base_url: format!("http://127.0.0.1:{port}/v1"),
        requests,
    }
}

/// Runs `code-explorer config test` with `config_json` as chat-config.json.
/// Returns (stdout, stderr).
fn config_test(name: &str, config_json: &str) -> (String, String) {
    let home = std::env::temp_dir().join(format!("ce-anthropic-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(home.join(".codeexplorer")).unwrap();
    fs::write(home.join(".codeexplorer/chat-config.json"), config_json).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(["config", "test"])
        .env("HOME", &home)
        .env_remove("USERPROFILE")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("CODE_EXPLORER_API_KEY")
        .env("NO_COLOR", "1")
        .output()
        .expect("run code-explorer");
    let _ = fs::remove_dir_all(&home);
    (
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

fn config(mock: &Mock, model: &str, with_max_tokens: bool) -> String {
    let max_tokens = if with_max_tokens {
        ",\"max_tokens\":8192"
    } else {
        ""
    };
    format!(
        "{{\"provider\":\"anthropic\",\"api_key\":\"{FAKE_KEY}\",\"base_url\":\"{}\",\"model\":\"{model}\"{max_tokens}}}",
        mock.base_url
    )
}

fn assert_key_not_leaked(out: &str) {
    assert!(
        !out.contains(&FAKE_KEY[..12]) && !out.contains(&FAKE_KEY[FAKE_KEY.len() - 4..]),
        "the output must not show any part of the key beyond the provider prefix:\n{out}"
    );
}

/// D11: the request must not carry `temperature` (400 on Claude 5.x).
#[test]
fn config_test_sends_no_temperature_to_claude() {
    let mock = serve(200, fixture("b-plain.json"));
    let (out, _) = config_test("notemp", &config(&mock, "claude-haiku-5-5", true));
    let requests = mock.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1, "stdout:\n{out}");
    assert!(
        !requests[0].contains("temperature"),
        "temperature imposed: {}",
        requests[0]
    );
    assert!(out.contains("Hello"), "{out}");
}

/// D12: no part of the key beyond a presence indicator may be printed.
#[test]
fn config_test_does_not_print_the_key() {
    let mock = serve(200, fixture("b-plain.json"));
    let (out, err) = config_test("nokey", &config(&mock, "claude-haiku-5-5", true));
    assert!(out.contains("API key"), "{out}");
    assert_key_not_leaked(&out);
    assert_key_not_leaked(&err);
}

/// H5: `max_tokens` is optional in chat-config.json (as in the MCP crate).
#[test]
fn config_test_accepts_a_config_without_max_tokens() {
    let mock = serve(200, fixture("b-plain.json"));
    let (out, _) = config_test("nomax", &config(&mock, "claude-haiku-5-5", false));
    assert!(!out.contains("No LLM config found"), "{out}");
    assert!(out.contains("Connection successful"), "{out}");
}

/// H5: an unreadable config must say why, not "No LLM config found".
#[test]
fn config_test_reports_an_unreadable_config_instead_of_a_missing_one() {
    let (out, _) = config_test("broken", "{\"provider\":\"anthropic\",\"model\": }");
    assert!(!out.contains("No LLM config found"), "{out}");
    assert!(out.contains("chat-config.json"), "{out}");
}

/// Recorded: adaptive thinking spent the whole `max_tokens` budget, answer is
/// `content: ""` + `finish_reason: "length"` (fixture e2-length-haiku.json).
/// That is not a successful connection test.
#[test]
fn config_test_empty_answer_is_an_error_naming_finish_reason() {
    let mock = serve(200, fixture("e2-length-haiku.json"));
    let (out, _) = config_test("empty", &config(&mock, "claude-haiku-5-5", true));
    assert!(!out.contains("Connection successful"), "{out}");
    assert!(out.contains("ERROR"), "{out}");
    assert!(out.contains("finish_reason=length"), "{out}");
}

/// Recorded 401: authentication is refused without relaying provider-controlled traces.
#[test]
fn config_test_401_says_the_key_was_refused() {
    let mock = serve(401, fixture("f-401.json"));
    let (out, _) = config_test("401", &config(&mock, "claude-haiku-5-5", true));
    assert!(out.contains("401"), "{out}");
    assert!(out.contains("Authentification refusée"), "{out}");
    assert!(out.to_lowercase().contains("clé"), "{out}");
}

/// Recorded 404: the unknown model is named.
#[test]
fn config_test_404_names_the_unknown_model() {
    let mock = serve(404, fixture("g-404.json"));
    let (out, _) = config_test("404", &config(&mock, "claude-sonnet-4-20250514", true));
    assert!(out.contains("404"), "{out}");
    assert!(out.contains("claude-sonnet-4-20250514"), "{out}");
}
