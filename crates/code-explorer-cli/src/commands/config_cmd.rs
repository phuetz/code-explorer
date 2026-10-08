//! The `config` command: validate LLM configuration.

use anyhow::Result;
use colored::Colorize;
use code_explorer_core::llm::{sanitize_llm_error_body, PROMPT_CONTEXT_SAFETY};

/// Say whether an API key is configured, without showing any of its characters.
///
/// The former `prefix(8)...suffix(4)` display printed a key of 8 characters or
/// fewer in full and let a key of up to 12 characters be reassembled from its
/// overlapping prefix and suffix; for longer keys it still handed out 12
/// characters of the secret to terminals, logs and screenshots. Presence is
/// all `config test` needs to report.
fn mask_api_key(api_key: &str) -> &'static str {
    if api_key.trim().is_empty() {
        "absent"
    } else {
        "present"
    }
}

fn sanitize_error_preview(body: &str, api_key: &str) -> String {
    sanitize_llm_error_body(body, &[api_key], 200)
}

pub fn run_test() -> Result<()> {
    let config = super::generate::load_llm_config();
    let config = match config {
        Some(c) => c,
        None => {
            println!("{} No LLM config found.", "ERROR".red());
            println!();
            println!("  Create ~/.codeexplorer/chat-config.json with:");
            println!();
            println!("  {{");
            println!("    \"provider\": \"gemini\",");
            println!("    \"api_key\": \"YOUR_API_KEY\",");
            println!(
                "    \"base_url\": \"https://generativelanguage.googleapis.com/v1beta/openai\","
            );
            println!("    \"model\": \"gemini-2.5-flash\",");
            println!("    \"max_tokens\": 8192,");
            println!("    \"reasoning_effort\": \"high\"");
            println!("  }}");
            return Ok(());
        }
    };

    println!("{} Config loaded:", "OK".green());
    println!("  Provider:  {}", config.provider);
    println!("  Model:     {}", config.model);
    println!("  Base URL:  {}", config.base_url);
    println!("  Max tokens: {}", config.max_tokens);
    println!("  API key:   {}", mask_api_key(&config.api_key));

    if config.provider.eq_ignore_ascii_case("chatgpt") {
        println!();
        println!("{} Checking ChatGPT OAuth login...", "->".cyan());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        match runtime.block_on(crate::auth::get_chatgpt_auth()) {
            Ok(Some(auth)) => {
                println!("{}", "OK ChatGPT login found.".green());
                if let Some(email) = auth.email.as_deref() {
                    println!("  Account: {}", email);
                }
                if let Some(plan) = auth.plan_type.as_deref() {
                    println!("  Plan:    {}", plan);
                }
            }
            Ok(None) => {
                println!("{}", "ERROR No ChatGPT login found.".red());
                println!("  Run `code-explorer login`, then retry `code-explorer config test`.");
            }
            Err(e) => {
                println!("{} ChatGPT auth check failed: {}", "ERROR".red(), e);
            }
        }
        return Ok(());
    }

    // Test connectivity
    println!();
    println!("{} Testing connection...", "->".cyan());

    let url = format!("{}/chat/completions", config.base_url.trim_end_matches('/'));
    let body = serde_json::json!({
        "model": config.model,
        "messages": [
            {"role": "system", "content": PROMPT_CONTEXT_SAFETY},
            {"role": "user", "content": "Say hello in one word."}
        ],
        "max_tokens": 10,
        "temperature": 0.0,
    });

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;

    let mut request = client.post(&url).json(&body);
    if !config.api_key.is_empty() {
        request = request.header("Authorization", format!("Bearer {}", config.api_key));
    }

    match request.send() {
        Ok(resp) => {
            let status = resp.status();
            if status.is_success() {
                println!("{} Connection successful (HTTP {})", "OK".green(), status);
                if let Ok(json) = resp.json::<serde_json::Value>() {
                    if let Some(content) = json
                        .get("choices")
                        .and_then(|c| c.get(0))
                        .and_then(|c| c.get("message"))
                        .and_then(|m| m.get("content"))
                        .and_then(|v| v.as_str())
                    {
                        println!("  Response: {}", content.trim());
                    }
                }
            } else {
                println!(
                    "{} HTTP {} — {}",
                    "ERROR".red(),
                    status,
                    status.canonical_reason().unwrap_or("")
                );
                if let Ok(body) = resp.text() {
                    println!("  {}", sanitize_error_preview(&body, &config.api_key));
                }
            }
        }
        Err(e) => {
            println!("{} Connection failed: {}", "ERROR".red(), e);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// I1 (audit Grok 2026-10-08): the previous `prefix(8)...suffix(4)` display
    /// printed a key of 8 characters or fewer in full, and left a key of up to
    /// 12 characters fully reconstructable (prefix and suffix overlap). The
    /// display now says whether a key is present and never shows a character.
    #[test]
    fn mask_api_key_reports_presence_only() {
        assert_eq!(mask_api_key(""), "absent");
        assert_eq!(mask_api_key("   "), "absent");
        for key in [
            "a",
            "abc",
            "sk-live",
            "12345678",
            "shortkey1",
            "twelvechars!",
            "sk-1234567890abcdef",
            "gemini-fake-key-xxxxxxxxxxxxxxxxxxxxxxx7890",
        ] {
            assert_eq!(mask_api_key(key), "present", "key of {} chars", key.len());
        }
    }

    #[test]
    fn mask_api_key_never_echoes_any_part_of_the_key() {
        for key in [
            "sk-live",
            "twelvechars!",
            "sk-1234567890abcdef",
            "abcéééé",
            "aaaa🌍bbbcccc",
            "日本語秘密キーずっと長い",
        ] {
            let shown = mask_api_key(key);
            assert!(!shown.contains(key), "{shown}");
            for piece in key.chars().collect::<Vec<_>>().windows(3) {
                let piece: String = piece.iter().collect();
                assert!(!shown.contains(&piece), "'{shown}' leaks '{piece}'");
            }
        }
    }

    #[test]
    fn sanitize_error_preview_redacts_api_key() {
        let preview = sanitize_error_preview("provider echoed sk-live-secret", "sk-live-secret");

        assert!(!preview.contains("sk-live-secret"));
        assert!(preview.contains("[redacted-secret]"));
    }
}
