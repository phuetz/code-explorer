//! Project-level configuration from code-explorer.toml

use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    #[serde(default)]
    pub ingestion: IngestionConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestionConfig {
    #[serde(default = "default_max_file_size")]
    pub max_file_size_mb: u64,
    #[serde(default)]
    pub ignored_dirs: Vec<String>,
}

impl Default for IngestionConfig {
    fn default() -> Self {
        Self {
            max_file_size_mb: default_max_file_size(),
            ignored_dirs: Vec::new(),
        }
    }
}

impl IngestionConfig {
    /// Saturate instead of wrapping an untrusted TOML integer.
    pub fn max_file_size_bytes(&self) -> u64 {
        self.max_file_size_mb.saturating_mul(1024 * 1024)
    }
}

fn default_max_file_size() -> u64 {
    2
}

impl ProjectConfig {
    /// Load from code-explorer.toml in the given directory.
    /// Returns Default if file doesn't exist.
    pub fn load(project_dir: &Path) -> Self {
        let config_path = project_dir.join("code-explorer.toml");
        if !config_path.exists() {
            return Self::default();
        }

        match std::fs::read_to_string(&config_path) {
            Ok(content) => match toml::from_str(&content) {
                Ok(config) => {
                    tracing::debug!("Loaded project config from {}", config_path.display());
                    config
                }
                Err(e) => {
                    tracing::warn!("Failed to parse {}: {}", config_path.display(), e);
                    Self::default()
                }
            },
            Err(e) => {
                tracing::warn!("Failed to read {}: {}", config_path.display(), e);
                Self::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_ingestion_config() {
        assert_eq!(
            ProjectConfig::default().ingestion.max_file_size_bytes(),
            2 * 1024 * 1024
        );
        let config: ProjectConfig =
            toml::from_str("[ingestion]\nmax_file_size_mb=4\nignored_dirs=['generated']").unwrap();
        assert_eq!(config.ingestion.max_file_size_bytes(), 4 * 1024 * 1024);
        assert_eq!(config.ingestion.ignored_dirs, ["generated"]);
    }

    #[test]
    fn unsupported_options_are_not_silently_accepted() {
        for text in [
            "[project]\nname='ignored'",
            "[generate]\ndefault_lang='fr'",
            "[ingestion]\nmax_file_siz_mb=4",
        ] {
            assert!(toml::from_str::<ProjectConfig>(text).is_err());
        }
    }

    #[test]
    fn size_limit_does_not_overflow() {
        let config = IngestionConfig {
            max_file_size_mb: u64::MAX,
            ..Default::default()
        };
        assert_eq!(config.max_file_size_bytes(), u64::MAX);
    }
}
