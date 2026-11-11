//! The `config` command: validate LLM configuration.

use anyhow::Result;
#[cfg(test)]
use code_explorer_core::llm::compat;
use colored::Colorize;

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
    println!("  API key:   {}", mask_api_key(&config.api_key));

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
