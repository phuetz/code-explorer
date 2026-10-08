//! The `config` command: validate LLM configuration.

use anyhow::Result;
#[cfg(test)]
use code_explorer_core::llm::compat;
use colored::Colorize;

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
            anyhow::bail!("LLM configuration is missing or unusable");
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
            anyhow::bail!("LLM configuration is missing or unusable");
        }
    };

    println!("{} Config loaded:", "OK".green());
    println!("  Provider:  {}", config.provider);
    println!("  Model:     {}", config.model);
    println!("  Base URL:  {}", config.base_url);
    println!("  Max tokens: {}", config.max_tokens);
    println!("  API key:   {}", api_key_status(&config.api_key));

    println!();
    println!(
        "{} Testing connection and structured enrichment...",
        "->".cyan()
    );
    match super::generate::test_enrichment(&config) {
        Ok(content) => {
            println!(
                "{} Connection successful — Enrichment successful",
                "OK".green()
            );
            println!("  Response: {}", content.trim());
            Ok(())
        }
        Err(error) => {
            println!("{} Enrichment failed: {}", "ERROR".red(), error);
            Err(error)
        }
    }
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
