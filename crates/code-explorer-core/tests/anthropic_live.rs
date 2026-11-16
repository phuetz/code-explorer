//! Live checks against the real Anthropic API (OpenAI-compatible endpoint).
//!
//! Ignored by default: they cost a few cents and need `ANTHROPIC_API_KEY`.
//!
//! ```text
//! ANTHROPIC_TEST_MODEL=claude-haiku-5-5 \
//!   cargo test -p code-explorer-core --test anthropic_live -- --ignored --test-threads=1
//! ```
//!
//! The key is read from the environment and never printed.

use code_explorer_core::llm::openai::OpenAILlmProvider;
use code_explorer_core::llm::{
    FunctionDefinition, LlmProvider, LlmResponseChunk, Message, Role, ToolDefinition,
};
use futures_util::StreamExt;

const BASE_URL: &str = "https://api.anthropic.com/v1";

fn model() -> String {
    std::env::var("ANTHROPIC_TEST_MODEL").unwrap_or_else(|_| "claude-haiku-5-5".to_string())
}

fn key() -> String {
    std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be set for live tests")
}

fn user(text: &str) -> Vec<Message> {
    vec![Message {
        role: Role::User,
        content: Some(text.to_string()),
        tool_calls: None,
        tool_call_id: None,
        name: None,
    }]
}

fn provider(model: &str, key: String) -> OpenAILlmProvider {
    OpenAILlmProvider::new(BASE_URL.into(), key, model.into(), 4096, "medium".into()).unwrap()
}

#[tokio::test]
#[ignore = "live API call"]
async fn live_stream_returns_text() {
    let mut stream = provider(&model(), key())
        .stream_completion(&user("Say hello in one word."), &[])
        .await
        .expect("stream must start");
    let mut text = String::new();
    while let Some(chunk) = stream.next().await {
        if let LlmResponseChunk::Text(t) = chunk.expect("chunk") {
            text.push_str(&t);
        }
    }
    println!("live stream text: {text:?}");
    assert!(!text.trim().is_empty());
}

#[tokio::test]
#[ignore = "live API call"]
async fn live_stream_tool_call() {
    let tools = vec![ToolDefinition {
        type_: "function".into(),
        function: FunctionDefinition {
            name: "get_symbol".into(),
            description: "Returns the definition of a code symbol".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"]
            }),
        },
    }];
    let mut stream = provider(&model(), key())
        .stream_completion(
            &user("Use the get_symbol tool to look up the symbol OpenAILlmProvider."),
            &tools,
        )
        .await
        .expect("stream must start");
    let mut calls = Vec::new();
    while let Some(chunk) = stream.next().await {
        if let LlmResponseChunk::ToolCall(c) = chunk.expect("chunk") {
            calls.push(c);
        }
    }
    println!("live tool calls: {calls:?}");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "get_symbol");
}

#[tokio::test]
#[ignore = "live API call"]
async fn live_unknown_model_is_named_in_a_404() {
    let err = match provider("claude-sonnet-4-20250514", key())
        .stream_completion(&user("hi"), &[])
        .await
    {
        Ok(_) => panic!("a retired model must not answer"),
        Err(e) => e,
    };
    println!("live 404: {err}");
    assert!(err.contains("404") && err.contains("claude-sonnet-4-20250514"));
}

#[tokio::test]
#[ignore = "live API call"]
async fn live_refused_key_is_a_401_not_retried() {
    let started = std::time::Instant::now();
    let err = match provider(&model(), "invalid-test-key-0000000000".into())
        .stream_completion(&user("hi"), &[])
        .await
    {
        Ok(_) => panic!("an invalid key must not answer"),
        Err(e) => e,
    };
    println!("live 401: {err} ({:?})", started.elapsed());
    assert!(err.contains("401") && err.to_lowercase().contains("clé"));
    // No 1s + 2s backoff: a refused key is not transient.
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}
