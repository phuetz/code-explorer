//! Replays RECORDED responses of Anthropic's OpenAI-compatible endpoint
//! (`https://api.anthropic.com/v1/chat/completions`, Claude 5.5 range) against
//! `OpenAILlmProvider`, through a local HTTP server.
//!
//! The fixtures in `tests/fixtures/anthropic-5-5/` are the raw bodies returned
//! by the real API on 2026-10-08 (`i-models.json` is slimmed down to the
//! fields the product reads). Nothing here is hand-written API behaviour.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use code_explorer_core::llm::openai::OpenAILlmProvider;
use code_explorer_core::llm::{LlmProvider, LlmResponseChunk, Message, Role};
use futures_util::StreamExt;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/anthropic-5-5")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
}

struct MockServer {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl MockServer {
    fn request_bodies(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

/// Serves `(status, content_type, body)` to every request and records the JSON
/// bodies it receives.
async fn serve(status: u16, content_type: &'static str, body: String) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let recorded = recorded.clone();
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (header_end, content_length) = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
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
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                if let Ok(json) = serde_json::from_slice::<Value>(&buf[header_end..]) {
                    recorded.lock().unwrap().push(json);
                }
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    MockServer {
        base_url: format!("http://127.0.0.1:{port}/v1"),
        requests,
    }
}

fn user_message(text: &str) -> Vec<Message> {
    vec![Message {
        role: Role::User,
        content: Some(text.to_string()),
        tool_calls: None,
        tool_call_id: None,
        name: None,
    }]
}

fn provider(server: &MockServer, model: &str) -> OpenAILlmProvider {
    OpenAILlmProvider::new(
        server.base_url.clone(),
        "sk-ant-api03-FAKE-KEY-FOR-TESTS".to_string(),
        model.to_string(),
        4096,
        "medium".to_string(),
    )
    .unwrap()
}

async fn collect_text(provider: &OpenAILlmProvider) -> Result<String, String> {
    let mut stream = provider
        .stream_completion(&user_message("Say hello in one word."), &[])
        .await?;
    let mut text = String::new();
    while let Some(chunk) = stream.next().await {
        if let LlmResponseChunk::Text(t) = chunk? {
            text.push_str(&t);
        }
    }
    Ok(text)
}

#[tokio::test]
async fn recorded_stream_is_replayed_as_text() {
    let server = serve(200, "text/event-stream", fixture("j-stream-ok.sse")).await;
    let text = collect_text(&provider(&server, "claude-haiku-5-5"))
        .await
        .unwrap();
    assert_eq!(text, "Hello");
}

#[tokio::test]
async fn recorded_tool_call_stream_is_reassembled() {
    let server = serve(200, "text/event-stream", fixture("m-tool-stream.sse")).await;
    let provider = provider(&server, "claude-haiku-5-5");
    let mut stream = provider
        .stream_completion(&user_message("cherche OpenAILlmProvider"), &[])
        .await
        .unwrap();
    let mut calls = Vec::new();
    while let Some(chunk) = stream.next().await {
        if let LlmResponseChunk::ToolCall(call) = chunk.unwrap() {
            calls.push(call);
        }
    }
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "get_symbol");
    let args: Value = serde_json::from_str(&calls[0].arguments).unwrap();
    assert_eq!(args["name"], "OpenAILlmProvider");
}

/// D11: Claude 5.x answers 400 "`temperature` is deprecated for this model"
/// (fixture a-temperature.json) as soon as the key is present in the body.
#[tokio::test]
async fn anthropic_request_carries_no_default_temperature() {
    let server = serve(200, "text/event-stream", fixture("j-stream-ok.sse")).await;
    collect_text(&provider(&server, "claude-haiku-5-5"))
        .await
        .unwrap();
    let bodies = server.request_bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        bodies[0].get("temperature").is_none(),
        "temperature must not be imposed on Claude: {}",
        bodies[0]
    );
    for key in ["top_p", "top_k"] {
        assert!(bodies[0].get(key).is_none(), "{key} must not be imposed");
    }
}

/// Recorded: Haiku 5.5 with adaptive thinking spent the whole `max_tokens`
/// budget and streamed no text, only `finish_reason: "length"`
/// (fixture k-stream-length.sse). It must be an explicit, named error.
#[tokio::test]
async fn stream_truncated_before_any_text_is_a_named_error() {
    let server = serve(200, "text/event-stream", fixture("k-stream-length.sse")).await;
    let err = collect_text(&provider(&server, "claude-haiku-5-5"))
        .await
        .unwrap_err();
    assert!(
        err.contains("finish_reason=length") && err.contains("max_tokens"),
        "error must name finish_reason=length and max_tokens, got: {err}"
    );
}

/// Recorded 401 (f-401.json): the key was refused, retrying cannot help.
#[tokio::test]
async fn http_401_is_not_retried_and_says_the_key_was_refused() {
    let server = serve(401, "application/json", fixture("f-401.json")).await;
    let err = collect_text(&provider(&server, "claude-haiku-5-5"))
        .await
        .unwrap_err();
    assert_eq!(
        server.request_bodies().len(),
        1,
        "a 401 is not a transient failure, it must not be retried"
    );
    assert!(err.contains("401"), "{err}");
    assert!(err.contains("Invalid Anthropic API Key"), "{err}");
    assert!(
        err.to_lowercase().contains("clé"),
        "the error must say the API key was refused: {err}"
    );
}

/// Recorded 404 (g-404.json): unknown model, named in the error, not retried.
#[tokio::test]
async fn http_404_names_the_unknown_model_and_is_not_retried() {
    let server = serve(404, "application/json", fixture("g-404.json")).await;
    let err = collect_text(&provider(&server, "claude-sonnet-4-20250514"))
        .await
        .unwrap_err();
    assert_eq!(
        server.request_bodies().len(),
        1,
        "a 404 must not be retried"
    );
    assert!(err.contains("404"), "{err}");
    assert!(err.contains("claude-sonnet-4-20250514"), "{err}");
}
