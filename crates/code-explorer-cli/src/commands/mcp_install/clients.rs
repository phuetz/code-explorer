use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::ValueEnum;
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Project,
    Global,
}

#[derive(Clone, Copy, PartialEq, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Client {
    #[value(alias = "claude-code")]
    Claude,
    ClaudeDesktop,
    Codex,
    Cursor,
    #[value(alias = "vs-code")]
    Vscode,
    Windsurf,
    #[value(alias = "gemini-cli")]
    Gemini,
    Opencode,
    Antigravity,
    #[value(alias = "codebuddy")]
    CodeBuddy,
}

pub struct Profiles {
    home: PathBuf,
    config: PathBuf,
    desktop: PathBuf,
    project: PathBuf,
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

const ANTIGRAVITY_DIRS: &[&str] = &[
    "config",
    "antigravity",
    "antigravity-cli",
    "antigravity-ide",
];

fn gemini_profile(base: &Path) -> bool {
    let dir = base.join(".gemini");
    if !dir.is_dir() {
        return false;
    }
    // Antigravity creates this parent too. Look for an independent Gemini CLI
    // profile marker if the directory already contains Antigravity's files.
    !ANTIGRAVITY_DIRS.iter().any(|name| dir.join(name).is_dir())
        || ["settings.json", "tmp", "extensions", "GEMINI.md"]
            .iter()
            .any(|name| dir.join(name).exists())
}

impl Profiles {
    pub fn current() -> Result<Self> {
        let home = env::home_dir().context("Cannot locate the user profile")?;
        let config = env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let desktop = if cfg!(windows) {
            env_path("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"))
        } else if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else {
            config.clone()
        };
        Ok(Self {
            home,
            config,
            desktop,
            project: env::current_dir()?,
        })
    }

    fn codex(&self) -> PathBuf {
        env_path("CODEX_HOME").unwrap_or_else(|| self.home.join(".codex"))
    }

    pub fn config_file(&self, client: Client, scope: Scope) -> PathBuf {
        use Client::*;
        let base = if scope == Scope::Project {
            &self.project
        } else {
            &self.home
        };
        match client {
            Claude if scope == Scope::Project => base.join(".mcp.json"),
            Claude => base.join(".claude.json"),
            ClaudeDesktop => self.desktop.join("Claude/claude_desktop_config.json"),
            Codex => self.codex().join("config.toml"),
            Cursor => base.join(".cursor/mcp.json"),
            Vscode if scope == Scope::Project => base.join(".vscode/mcp.json"),
            Vscode => self.desktop.join("Code/User/mcp.json"),
            Windsurf => self.home.join(".codeium/windsurf/mcp_config.json"),
            Gemini => base.join(".gemini/settings.json"),
            Opencode => {
                let dir = if scope == Scope::Project {
                    self.project.clone()
                } else {
                    self.config.join("opencode")
                };
                let jsonc = dir.join("opencode.jsonc");
                if jsonc.is_file() {
                    jsonc
                } else {
                    dir.join("opencode.json")
                }
            }
            Antigravity if scope == Scope::Project => base.join(".agents/mcp_config.json"),
            Antigravity => base.join(".gemini/config/mcp_config.json"),
            CodeBuddy => base.join(".codebuddy/mcp.json"),
        }
    }

    pub fn detected(&self, client: Client) -> bool {
        use Client::*;
        let profile = match client {
            Claude => self.home.join(".claude").is_dir() || self.project.join(".claude").is_dir(),
            ClaudeDesktop => self.desktop.join("Claude").is_dir(),
            Codex => self.codex().is_dir(),
            Cursor => self.home.join(".cursor").is_dir() || self.project.join(".cursor").is_dir(),
            Vscode => {
                self.desktop.join("Code").is_dir()
                    || self.home.join(".vscode").is_dir()
                    || self.project.join(".vscode").is_dir()
            }
            Windsurf => self.home.join(".codeium/windsurf").is_dir(),
            Gemini => gemini_profile(&self.home) || gemini_profile(&self.project),
            Opencode => {
                self.config.join("opencode").is_dir() || self.project.join(".opencode").is_dir()
            }
            Antigravity => {
                ANTIGRAVITY_DIRS
                    .iter()
                    .any(|d| self.home.join(".gemini").join(d).is_dir())
                    || self.home.join(".antigravity").is_dir()
                    || self.home.join(".antigravity-ide").is_dir()
                    || self.desktop.join("Antigravity").is_dir()
            }
            CodeBuddy => {
                self.home.join(".codebuddy").is_dir() || self.project.join(".codebuddy").is_dir()
            }
        };
        profile
            || self.config_file(client, Scope::Global).is_file()
            || self.config_file(client, Scope::Project).is_file()
            || client.commands().iter().any(|name| on_path(name))
    }
}

fn on_path(name: &str) -> bool {
    let Some(path) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|dir| {
        if cfg!(windows) {
            ["exe", "cmd", "bat"]
                .iter()
                .any(|ext| dir.join(name).with_extension(ext).is_file())
        } else {
            executable(&dir.join(name))
        }
    })
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

impl Client {
    pub fn global_only(self) -> bool {
        matches!(self, Self::Windsurf | Self::ClaudeDesktop | Self::Codex)
    }

    fn commands(self) -> &'static [&'static str] {
        use Client::*;
        match self {
            Claude => &["claude"],
            ClaudeDesktop => &["claude-desktop"],
            Codex => &["codex"],
            Cursor => &["cursor"],
            Vscode => &["code"],
            Windsurf => &["windsurf"],
            Gemini => &["gemini"],
            Opencode => &["opencode"],
            Antigravity => &["antigravity", "agy"],
            CodeBuddy => &["buddy"],
        }
    }
}
