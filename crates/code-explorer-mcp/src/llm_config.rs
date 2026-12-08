//! LLM config loader mirrored from `code-explorer-cli/src/commands/generate/enrichment.rs`.
//!
//! Kept minimal (file read + deserialize) to avoid pulling CLI-specific code
//! into the MCP crate. If a third caller needs the same format, promote this
//! to `code-explorer-core::llm::config` and deduplicate.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LlmConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(default, alias = "apiKey")]
    pub api_key: String,
    #[serde(alias = "baseUrl")]
    pub base_url: String,
    pub model: String,
    #[serde(
        default,
        alias = "reasoningEffort",
        skip_serializing_if = "Option::is_none"
    )]
    pub reasoning_effort: Option<String>,
    #[serde(default, alias = "maxTokens", skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Sampling temperature, sent only when set (Claude 5.x refuses the
    /// parameter, so there is no imposed default for it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,

    // Optional big-context fallback fields. Not consumed by the MCP reranker
    // today (rerank prompts are always small) but accepted here so a single
    // chat-config.json edited for the CLI enrichment pipeline doesn't fail
    // to deserialize when MCP loads the same file.
    #[serde(
        default,
        alias = "bigContextModel",
        skip_serializing_if = "Option::is_none"
    )]
    pub big_context_model: Option<String>,
    #[serde(
        default,
        alias = "bigContextThresholdBytes",
        skip_serializing_if = "Option::is_none"
    )]
    pub big_context_threshold_bytes: Option<usize>,
    #[serde(
        default,
        alias = "bigContextMaxTokens",
        skip_serializing_if = "Option::is_none"
    )]
    pub big_context_max_tokens: Option<u32>,
}

/// Resolve `~/.codeexplorer/chat-config.json` across OS home-dir env variations.
pub fn load_llm_config() -> Option<LlmConfig> {
    load_llm_config_raw().map(hydrate_api_key_from_env)
}

/// Load the persisted config without hydrating an API key from environment.
///
/// This is used when editing the local config so a blank API key field in the
/// UI does not accidentally persist an environment variable value back to disk.
pub fn load_llm_config_raw() -> Option<LlmConfig> {
    stored_configs().find_map(Result::ok)
}

// A validated form can repair malformed JSON. An I/O error still stops the write.
pub(crate) fn load_llm_config_raw_checked() -> io::Result<Option<LlmConfig>> {
    match stored_configs().next().transpose() {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            Ok(None)
        }
        result => result,
    }
}

fn stored_configs() -> impl Iterator<Item = io::Result<LlmConfig>> {
    config_path_candidates().into_iter().filter_map(|p| {
        match code_explorer_core::secret_store::chat_config::read(&p) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            result => Some(result),
        }
    })
}

pub fn save_llm_config(config: &LlmConfig) -> io::Result<PathBuf> {
    save_llm_config_update(config, false)
}

pub(crate) fn save_llm_config_update(
    config: &LlmConfig,
    preserve_key: bool,
) -> io::Result<PathBuf> {
    let path = default_config_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Impossible de trouver le dossier utilisateur pour ~/.codeexplorer/chat-config.json",
        )
    })?;
    write_llm_config(&path, config, preserve_key)?;
    Ok(path)
}

pub fn save_llm_config_at(path: &Path, config: &LlmConfig) -> io::Result<()> {
    write_llm_config(path, config, false)
}

fn write_llm_config(path: &Path, config: &LlmConfig, preserve_key: bool) -> io::Result<()> {
    use code_explorer_core::secret_store::chat_config;
    let raw = serde_json::to_string_pretty(config)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let write = if preserve_key {
        chat_config::write_preserving_key
    } else {
        chat_config::write
    };
    write(path, format!("{raw}\n").as_bytes())
}

fn config_path_candidates() -> Vec<PathBuf> {
    home_dir_candidates()
        .into_iter()
        .map(|home| home.join(".codeexplorer").join("chat-config.json"))
        .collect()
}

fn default_config_path() -> Option<PathBuf> {
    config_path_candidates().into_iter().next()
}

fn home_dir_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for home in [
        std::env::var("USERPROFILE").ok(),
        std::env::var("HOME").ok(),
        std::env::var("HOMEDRIVE").ok().and_then(|d| {
            std::env::var("HOMEPATH")
                .ok()
                .map(|p| format!("{}{}", d, p))
        }),
    ]
    .into_iter()
    .flatten()
    {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    }
    candidates
}

pub fn display_provider(config: &LlmConfig) -> String {
    let provider = config.provider.trim();
    if provider.is_empty() {
        infer_provider_from_base_url(&config.base_url)
    } else {
        provider.to_string()
    }
}

fn env_api_key_candidates(config: &LlmConfig) -> &'static [&'static str] {
    let provider = if config.provider.trim().is_empty() {
        infer_provider_from_base_url(&config.base_url)
    } else {
        config.provider.trim().to_ascii_lowercase()
    };
    match provider.as_str() {
        "openai" => &["OPENAI_API_KEY", "CODE_EXPLORER_API_KEY"],
        "anthropic" => &["ANTHROPIC_API_KEY", "CODE_EXPLORER_API_KEY"],
        "openrouter" => &["OPENROUTER_API_KEY", "CODE_EXPLORER_API_KEY"],
        "gemini" | "google" => &["GEMINI_API_KEY", "GOOGLE_API_KEY", "CODE_EXPLORER_API_KEY"],
        provider if provider.contains("ollama") || provider.contains("local") => &[],
        _ => &["CODE_EXPLORER_API_KEY"],
    }
}

fn infer_provider_from_base_url(base_url: &str) -> String {
    let lower = base_url.to_ascii_lowercase();
    if lower.contains("generativelanguage.googleapis.com") || lower.contains("googleapis.com") {
        "gemini".to_string()
    } else if lower.contains("openrouter.ai") {
        "openrouter".to_string()
    } else if lower.contains("anthropic.com") {
        "anthropic".to_string()
    } else if lower.contains("localhost") || lower.contains("127.0.0.1") {
        "local".to_string()
    } else {
        "openai".to_string()
    }
}

fn hydrate_api_key_from_env(config: LlmConfig) -> LlmConfig {
    hydrate_api_key_from_sources(config, |name| std::env::var(name).ok())
}

fn hydrate_api_key_from_sources(
    mut config: LlmConfig,
    get_var: impl Fn(&str) -> Option<String>,
) -> LlmConfig {
    if !config.api_key.is_empty() {
        return config;
    }
    for key in env_api_key_candidates(&config) {
        if let Some(value) = get_var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                config.api_key = trimmed.to_string();
                break;
            }
        }
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_config(json: &str) -> LlmConfig {
        serde_json::from_str(json).expect("LlmConfig parse failed")
    }

    #[test]
    fn config_parses_without_persisted_api_key() {
        let cfg = parse_config(
            r#"{
                "provider": "ollama",
                "baseUrl": "http://localhost:11434/v1",
                "model": "llama3.2"
            }"#,
        );
        assert_eq!(cfg.api_key, "");
        assert_eq!(cfg.provider, "ollama");
    }

    #[test]
    fn config_hydrates_provider_specific_api_key() {
        let cfg = parse_config(
            r#"{
                "provider": "gemini",
                "baseUrl": "https://generativelanguage.googleapis.com/v1beta/openai",
                "model": "gemini-2.5-flash"
            }"#,
        );
        let hydrated = hydrate_api_key_from_sources(cfg, |name| match name {
            "GEMINI_API_KEY" => Some(" gem-key ".to_string()),
            _ => None,
        });
        assert_eq!(hydrated.api_key, "gem-key");
    }

    #[test]
    fn config_infers_provider_when_missing() {
        let cfg = parse_config(
            r#"{
                "baseUrl": "https://openrouter.ai/api/v1",
                "model": "openai/gpt-4o-mini",
                "reasoning_effort": "high",
                "max_tokens": 4096
            }"#,
        );
        let hydrated = hydrate_api_key_from_sources(cfg, |name| match name {
            "OPENROUTER_API_KEY" => Some("router-key".to_string()),
            _ => None,
        });
        assert_eq!(hydrated.api_key, "router-key");
        assert_eq!(display_provider(&hydrated), "openrouter");
        assert_eq!(hydrated.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(hydrated.max_tokens, Some(4096));
    }

    #[test]
    fn save_config_writes_pretty_json_without_hydrating_env_key() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let root = std::env::temp_dir().join(format!(
            "code-explorer-llm-config-test-{}-{}",
            std::process::id(),
            nanos
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&root).expect("private test directory");
        let path = root.join("config.json");
        let cfg = LlmConfig {
            provider: "ollama".to_string(),
            api_key: String::new(),
            base_url: "http://localhost:11434/v1".to_string(),
            model: "llama3.2".to_string(),
            reasoning_effort: Some("medium".to_string()),
            max_tokens: Some(4096),
            temperature: None,
            big_context_model: None,
            big_context_threshold_bytes: None,
            big_context_max_tokens: None,
        };

        save_llm_config_at(&path, &cfg).expect("save config");
        let raw = std::fs::read_to_string(&path).expect("read config");
        std::fs::remove_dir_all(root).expect("remove private test directory");

        assert!(raw.contains("\"provider\": \"ollama\""));
        assert!(raw.contains("\"api_key\": \"\""));
        assert!(raw.contains("\"base_url\": \"http://localhost:11434/v1\""));
    }

    #[cfg(unix)]
    fn secret_config() -> LlmConfig {
        LlmConfig {
            provider: "openai".to_string(),
            api_key: "example-test-credential".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-test".to_string(),
            temperature: None,
            reasoning_effort: None,
            max_tokens: None,
            big_context_model: None,
            big_context_threshold_bytes: None,
            big_context_max_tokens: None,
        }
    }

    #[cfg(unix)]
    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        std::env::temp_dir().join(format!(
            "code-explorer-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[cfg(unix)]
    #[test]
    fn argon_config_save_replaces_the_inode_atomically() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root = unique_temp_dir("argon-atomic-config");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("chat-config.json");
        let old = root.join("old-inode.json");
        std::fs::write(&path, "OLD-CONFIG").unwrap();
        std::fs::hard_link(&path, &old).unwrap();
        save_llm_config_at(&path, &secret_config()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&old).unwrap(),
            "OLD-CONFIG",
            "a secret save must replace, not truncate, the existing inode"
        );
        assert_ne!(
            std::fs::metadata(&old).unwrap().ino(),
            std::fs::metadata(&path).unwrap().ino()
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["provider"], "openai");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// B3 (audit Grok 2026-10-08): the API key must never be readable by other
    /// local accounts, whatever the process umask is.
    #[cfg(unix)]
    #[test]
    fn save_config_is_private_to_the_owner() {
        use std::os::unix::fs::PermissionsExt;

        let root = unique_temp_dir("llm-config-private");
        let path = root.join(".codeexplorer").join("chat-config.json");
        save_llm_config_at(&path, &secret_config()).expect("save config");

        let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(file_mode, 0o600, "chat-config.json doit être en 0600");
        assert_eq!(dir_mode, 0o700, "~/.codeexplorer créé doit être en 0700");
    }

    /// A config file written by an older version (0644) must be tightened on
    /// the next save, not keep its permissive mode.
    #[cfg(unix)]
    #[test]
    fn save_config_tightens_an_existing_world_readable_file() {
        use std::os::unix::fs::PermissionsExt;

        let root = unique_temp_dir("llm-config-legacy");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("chat-config.json");
        std::fs::write(&path, "{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        save_llm_config_at(&path, &secret_config()).expect("save config");

        let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let body = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(file_mode, 0o600);
        assert!(
            body.contains("example-test-credential"),
            "la clé doit être écrite"
        );
    }

    /// Review 2026-10-08 (reprise 2): a directory that others can write to lets
    /// them replace the file (the 0600 mode does not protect against a rename).
    #[cfg(unix)]
    #[test]
    fn save_config_closes_an_open_config_directory() {
        use std::os::unix::fs::PermissionsExt;

        let root = unique_temp_dir("llm-config-open-dir");
        let dir = root.join(".codeexplorer");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        let path = dir.join("chat-config.json");

        save_llm_config_at(&path, &secret_config()).expect("save config");

        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            dir_mode & 0o022,
            0,
            "répertoire encore inscriptible: {dir_mode:o}"
        );
        assert_eq!(file_mode, 0o600);
    }

    /// The config file is written where the program says, never through a link
    /// that someone else may have put in its place.
    #[cfg(unix)]
    #[test]
    fn save_config_refuses_to_write_through_a_symlink() {
        use std::os::unix::fs::PermissionsExt;

        let root = unique_temp_dir("llm-config-symlink");
        std::fs::create_dir_all(&root).unwrap();
        let victim = root.join("victim.txt");
        std::fs::write(&victim, "BEFORE").unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o666)).unwrap();
        let path = root.join("chat-config.json");
        std::os::unix::fs::symlink(&victim, &path).unwrap();

        let result = save_llm_config_at(&path, &secret_config());

        let body = std::fs::read_to_string(&victim).unwrap();
        let mode = std::fs::metadata(&victim).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&root);
        assert!(result.is_err(), "écriture à travers un lien acceptée");
        assert_eq!(body, "BEFORE");
        assert_eq!(mode, 0o666, "le mode de la cible ne doit pas être touché");
    }
}
