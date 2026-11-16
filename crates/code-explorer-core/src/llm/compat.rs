//! Shared rules for talking to OpenAI-compatible `/chat/completions` endpoints,
//! in particular Anthropic's (`https://api.anthropic.com/v1`, Claude 5.x range).
//!
//! What was learned from the real API on 2026-10-08:
//! - `temperature` (and `top_p`/`top_k`) is refused with a 400 on Claude 5.x:
//!   it must be omitted, including when explicitly configured;
//! - adaptive thinking is on by default and spends `max_tokens`: a small
//!   budget yields `content: ""` + `finish_reason: "length"` with HTTP 200;
//! - errors are JSON bodies that name the cause (`Invalid Anthropic API Key`,
//!   `model: <unknown id>`): they must reach the user, and a 4xx other than
//!   408/429 is not a transient failure;
//! - `GET /v1/models` answers 400 without an `anthropic-version` header.

use serde_json::Value;

use super::sanitize_llm_error_body;

/// Value of the `anthropic-version` header required by Anthropic's REST API.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Floor for `max_tokens` when the target is a Claude model: with adaptive
/// thinking the visible answer has to fit in what is left of the budget.
pub const CLAUDE_MIN_MAX_TOKENS: u32 = 4096;

/// True when `base_url` points at Anthropic (any `*.anthropic.com` host).
pub fn is_anthropic_endpoint(base_url: &str) -> bool {
    let rest = base_url
        .trim()
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(base_url.trim());
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host == "anthropic.com" || host.ends_with(".anthropic.com")
}

/// True when the request will reach a Claude model: Anthropic's own endpoint,
/// or a model id that names the Claude family (`claude-…`, `anthropic/claude-…`)
/// behind a proxy such as OpenRouter or LiteLLM.
pub fn is_claude_target(base_url: &str, model: &str) -> bool {
    if is_anthropic_endpoint(base_url) {
        return true;
    }
    let m = model.trim().to_ascii_lowercase();
    m.starts_with("claude-") || m.starts_with("anthropic/") || m.contains("/claude-")
}

/// The sampling temperature to send, if any.
///
/// Claude targets get no `temperature`, including when explicitly configured:
/// the 5.x range rejects the parameter. Other providers keep the explicit
/// value or the historical per-call default.
pub fn effective_temperature(
    base_url: &str,
    model: &str,
    explicit: Option<f64>,
    legacy_default: f64,
) -> Option<f64> {
    match explicit {
        _ if is_claude_target(base_url, model) => None,
        Some(t) => Some(t),
        None => Some(legacy_default),
    }
}

/// Inserts `temperature` in `body` according to [`effective_temperature`].
pub fn apply_temperature(
    body: &mut Value,
    base_url: &str,
    model: &str,
    explicit: Option<f64>,
    legacy_default: f64,
) {
    if let Some(t) = effective_temperature(base_url, model, explicit, legacy_default) {
        body["temperature"] = serde_json::json!(t);
    } else if let Some(object) = body.as_object_mut() {
        object.remove("temperature");
    }
}

/// `max_tokens` to send: the configured budget, raised to
/// [`CLAUDE_MIN_MAX_TOKENS`] on Claude targets so adaptive thinking cannot
/// consume everything.
pub fn effective_max_tokens(base_url: &str, model: &str, configured: u32) -> u32 {
    if is_claude_target(base_url, model) {
        configured.max(CLAUDE_MIN_MAX_TOKENS)
    } else {
        configured
    }
}

/// `finish_reason` of the first choice, if present.
pub fn finish_reason(resp: &Value) -> Option<&str> {
    resp["choices"][0]["finish_reason"].as_str()
}

/// Error for an answer that carries no text at all.
pub fn empty_response_error(
    model: &str,
    finish_reason: Option<&str>,
    max_tokens: Option<u32>,
) -> String {
    let reason = finish_reason.unwrap_or("absent");
    let mut msg = format!("Réponse vide du modèle {model} (finish_reason={reason})");
    if reason == "length" {
        msg.push_str(": le budget max_tokens");
        if let Some(n) = max_tokens {
            msg.push_str(&format!(" ({n})"));
        }
        msg.push_str(
            " a été consommé avant tout texte visible (réflexion adaptative) — augmenter max_tokens",
        );
    }
    msg
}

/// Visible text of a non-streaming `chat.completion` answer.
///
/// `choices[0].message.content` may be a string or an array of typed parts;
/// only `type == "text"` parts count. An answer without any text is an
/// ERROR, never an empty success.
pub fn chat_completion_text(
    resp: &Value,
    model: &str,
    max_tokens: Option<u32>,
) -> Result<String, String> {
    let content = &resp["choices"][0]["message"]["content"];
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"].as_str().unwrap_or("text") == "text")
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    if text.trim().is_empty() {
        return Err(empty_response_error(model, finish_reason(resp), max_tokens));
    }
    Ok(text)
}

/// Whether an HTTP failure may be worth retrying.
pub fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 425 | 429) || status >= 500
}

/// One-line explanation of what an HTTP error status means for the user,
/// to be shown next to the provider's own error body.
pub fn status_hint(status: u16, model: &str) -> Option<String> {
    match status {
        401 | 403 => Some(
            "clé API refusée par le fournisseur (erreur d'authentification, inutile de réessayer)"
                .to_string(),
        ),
        404 => Some(format!(
            "modèle ou route inconnu pour ce fournisseur — modèle demandé : {model}"
        )),
        400 => Some("requête refusée par le fournisseur (paramètre invalide)".to_string()),
        _ => None,
    }
}

/// `LLM API error (<status>): <hint> — <provider body>`; the provider's own
/// error body is always relayed (sanitized of secrets).
pub fn format_api_error(
    status: u16,
    status_text: &str,
    body: &str,
    model: &str,
    secrets: &[&str],
    max_chars: usize,
) -> String {
    let body = sanitize_llm_error_body(body, secrets, max_chars);
    let status_label = if status_text.is_empty() {
        status.to_string()
    } else {
        format!("{status} {status_text}")
    };
    match status_hint(status, model) {
        Some(hint) => format!("LLM API error ({status_label}): {hint} — {body}"),
        None => format!("LLM API error ({status_label}): {body}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fx(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/anthropic-5-5")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn anthropic_endpoint_detection() {
        assert!(is_anthropic_endpoint("https://api.anthropic.com/v1"));
        assert!(is_anthropic_endpoint("https://API.Anthropic.com:443/v1/"));
        assert!(!is_anthropic_endpoint(
            "https://evil.example/anthropic.com/v1"
        ));
        assert!(!is_anthropic_endpoint("https://notanthropic.com/v1"));
        assert!(!is_anthropic_endpoint("http://localhost:11434/v1"));
    }

    #[test]
    fn claude_target_covers_proxies() {
        assert!(is_claude_target(
            "https://openrouter.ai/api/v1",
            "anthropic/claude-sonnet-5-5"
        ));
        assert!(is_claude_target(
            "http://litellm.local/v1",
            "claude-haiku-5-5"
        ));
        assert!(!is_claude_target(
            "https://api.openai.com/v1",
            "gpt-4o-mini"
        ));
    }

    #[test]
    fn temperature_is_never_defaulted_for_claude() {
        let url = "https://api.anthropic.com/v1";
        assert_eq!(
            effective_temperature(url, "claude-haiku-5-5", None, 0.3),
            None
        );
        assert_eq!(
            effective_temperature(url, "claude-haiku-5-5", Some(1.0), 0.3),
            None
        );
        assert_eq!(
            effective_temperature("https://api.openai.com/v1", "gpt-4o", None, 0.3),
            Some(0.3)
        );
        let mut body = json!({"model": "claude-haiku-5-5"});
        apply_temperature(&mut body, url, "claude-haiku-5-5", None, 0.3);
        assert!(body.get("temperature").is_none());
        apply_temperature(&mut body, url, "claude-haiku-5-5", Some(0.5), 0.3);
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn claude_max_tokens_has_a_floor() {
        let url = "https://api.anthropic.com/v1";
        assert_eq!(
            effective_max_tokens(url, "claude-haiku-5-5", 10),
            CLAUDE_MIN_MAX_TOKENS
        );
        assert_eq!(effective_max_tokens(url, "claude-haiku-5-5", 8192), 8192);
        assert_eq!(
            effective_max_tokens("http://localhost:1/v1", "llama3", 10),
            10
        );
    }

    #[test]
    fn recorded_plain_answer_has_text() {
        let text = chat_completion_text(&fx("b-plain.json"), "claude-haiku-5-5", Some(64)).unwrap();
        assert_eq!(text, "Hello!");
    }

    #[test]
    fn recorded_empty_length_answers_are_errors() {
        for name in ["e-length-sonnet.json", "e2-length-haiku.json"] {
            let err = chat_completion_text(&fx(name), "claude-haiku-5-5", Some(40)).unwrap_err();
            assert!(err.contains("finish_reason=length"), "{err}");
            assert!(err.contains("max_tokens"), "{err}");
        }
    }

    #[test]
    fn typed_parts_are_concatenated_and_non_text_ignored() {
        let resp = json!({"choices": [{"finish_reason": "stop", "message": {"content": [
            {"type": "thinking", "thinking": "hmm"},
            {"type": "text", "text": "Bon"},
            {"type": "text", "text": "jour"}
        ]}}]});
        assert_eq!(chat_completion_text(&resp, "m", None).unwrap(), "Bonjour");
        let only_thinking = json!({"choices": [{"finish_reason": "stop", "message": {"content": [
            {"type": "thinking", "thinking": "hmm"}
        ]}}]});
        assert!(chat_completion_text(&only_thinking, "m", None).is_err());
    }

    #[test]
    fn null_or_missing_content_is_an_error() {
        let resp = json!({"choices": [{"finish_reason": "stop", "message": {"content": null}}]});
        let err = chat_completion_text(&resp, "m", None).unwrap_err();
        assert!(err.contains("finish_reason=stop"), "{err}");
        assert!(chat_completion_text(&json!({}), "m", None).is_err());
    }

    #[test]
    fn recorded_http_errors_are_relayed_with_a_hint() {
        let e401 = format_api_error(
            401,
            "Unauthorized",
            &fx("f-401.json").to_string(),
            "claude-haiku-5-5",
            &[],
            300,
        );
        assert!(e401.contains("Invalid Anthropic API Key"), "{e401}");
        assert!(e401.contains("clé API refusée"), "{e401}");
        let e404 = format_api_error(
            404,
            "Not Found",
            &fx("g-404.json").to_string(),
            "claude-sonnet-4-20250514",
            &[],
            300,
        );
        assert!(e404.contains("model: claude-sonnet-4-20250514"), "{e404}");
        let e400 = format_api_error(
            400,
            "Bad Request",
            &fx("a-temperature.json").to_string(),
            "claude-haiku-5-5",
            &[],
            300,
        );
        assert!(e400.contains("`temperature` is deprecated"), "{e400}");
    }

    #[test]
    fn only_transient_statuses_are_retryable() {
        for s in [408, 429, 500, 502, 503, 529] {
            assert!(is_retryable_status(s), "{s}");
        }
        for s in [400, 401, 403, 404, 422] {
            assert!(!is_retryable_status(s), "{s}");
        }
    }
}
