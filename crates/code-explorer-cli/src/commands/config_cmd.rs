//! The `config` command: validate LLM configuration.

use anyhow::Result;
use colored::Colorize;
use code_explorer_core::llm::compat;
use code_explorer_core::llm::PROMPT_CONTEXT_SAFETY;

/// Describe an API key without revealing any character of it: only whether a
/// key is configured and how long it is. (The previous helper printed the
/// first 8 and last 4 characters, which ended up in session logs.)
fn api_key_status(api_key: &str) -> String {
    let chars = api_key.chars().count();
    if chars == 0 {
        "absent (none configured)".to_string()
    } else {
        format!("present ({chars} characters)")
    }
}

pub fn run_test() -> Result<()> {
    let config = match super::generate::load_llm_config_checked() {
        Ok(Some(c)) => c,
        Err(message) => {
            // The file exists but is unusable: say why, do not pretend it is missing.
            println!("{} LLM config unusable: {}", "ERROR".red(), message);
            println!();
            println!("  Fix ~/.codeexplorer/chat-config.json (valid JSON with at least");
            println!("  base_url and model; max_tokens is optional).");
            return Ok(());
        }
        Ok(None) => {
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
            println!();
            println!("  Anthropic: \"base_url\": \"https://api.anthropic.com/v1\" and a model id");
            println!("  from GET https://api.anthropic.com/v1/models (e.g. claude-sonnet-5-5);");
            println!("  no temperature is sent unless you set \"temperature\" yourself.");
            return Ok(());
        }
    };

    println!("{} Config loaded:", "OK".green());
    println!("  Provider:  {}", config.provider);
    println!("  Model:     {}", config.model);
    println!("  Base URL:  {}", config.base_url);
    println!("  Max tokens: {}", config.max_tokens);
    println!("  API key:   {}", api_key_status(&config.api_key));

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
    // Claude spends part of the budget on adaptive thinking: a tiny budget
    // would return an empty answer, so it gets a floor.
    let max_tokens = compat::effective_max_tokens(&config.base_url, &config.model, 10);
    let mut body = serde_json::json!({
        "model": config.model,
        "messages": [
            {"role": "system", "content": PROMPT_CONTEXT_SAFETY},
            {"role": "user", "content": "Say hello in one word."}
        ],
        "max_tokens": max_tokens,
    });
    config.apply_temperature(&mut body, 0.0);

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
                match resp.json::<serde_json::Value>() {
                    Ok(json) => {
                        match compat::chat_completion_text(&json, &config.model, Some(max_tokens)) {
                            Ok(content) => {
                                println!("{} Connection successful (HTTP {})", "OK".green(), status);
                                println!("  Response: {}", content.trim());
                            }
                            // HTTP 200 without any text is not a working setup.
                            Err(message) => println!("{} {}", "ERROR".red(), message),
                        }
                    }
                    Err(e) => println!("{} Invalid JSON in the response: {}", "ERROR".red(), e),
                }
            } else {
                let body = resp.text().unwrap_or_default();
                println!(
                    "{} {}",
                    "ERROR".red(),
                    compat::format_api_error(
                        status.as_u16(),
                        status.canonical_reason().unwrap_or(""),
                        &body,
                        &config.model,
                        &[&config.api_key],
                        300,
                    )
                );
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

    #[test]
    fn api_key_status_never_contains_a_key_character() {
        let key = "fake-ABCDEFGHIJKLMNOPQRS-wxyz";
        let status = api_key_status(key);
        assert_eq!(status, "present (29 characters)");
        assert!(!status.contains("fake"));
        assert!(!status.contains("wxyz"));
    }

    #[test]
    fn api_key_status_handles_empty_and_unicode() {
        assert_eq!(api_key_status(""), "absent (none configured)");
        // Counts chars, not bytes, and does not panic on multi-byte input.
        assert_eq!(api_key_status("日本語秘密キー"), "present (7 characters)");
    }

    #[test]
    fn sanitize_error_preview_redacts_api_key() {
        let preview = compat::format_api_error(
            401,
            "Unauthorized",
            "provider echoed sk-live-secret",
            "m",
            &["sk-live-secret"],
            200,
        );

        assert!(!preview.contains("sk-live-secret"));
        assert!(preview.contains("[redacted-secret]"));
    }
}
