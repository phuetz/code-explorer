//! Plan each configuration before making any changes.
mod clients;
mod config;
mod file;

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use serde::Serialize;

pub use clients::Scope;
use clients::{Client, Profiles};
use file::Edit;

#[derive(Serialize)]
struct ClientPlan {
    client: Client,
    detected: bool,
    selected: bool,
    scope: Scope,
    #[serde(flatten)]
    file: Edit,
}

pub fn run(
    scope: Option<Scope>,
    client: Option<&str>,
    detect: bool,
    dry_run: bool,
    json: bool,
    opencode_major: Option<u8>,
) -> Result<()> {
    let profiles = Profiles::current()?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .context("MCP configuration requires a UTF-8 executable path")?;
    let client = client.unwrap_or(if detect { "all" } else { "claude" });
    let clients = match client {
        "both" => vec![Client::Claude, Client::Codex],
        "all" => Client::value_variants().to_vec(),
        name => vec![Client::from_str(name, false).map_err(anyhow::Error::msg)?],
    };
    let bulk = clients.len() > 1;
    let mut plans = Vec::new();
    for client in clients {
        let detected = profiles.detected(client);
        let scope = match scope {
            Some(Scope::Project) if !bulk && client.global_only() => {
                bail!("This client uses a user profile. Use --scope global");
            }
            _ if client.global_only() => Scope::Global,
            requested => requested.unwrap_or(if detect {
                Scope::Global
            } else {
                Scope::Project
            }),
        };
        let file = Edit::plan(profiles.config_file(client, scope), |previous| {
            config::render(client, previous, exe, opencode_major)
        })?;
        plans.push(ClientPlan {
            client,
            detected,
            selected: !detect || detected,
            scope,
            file,
        });
    }
    let mut instructions = Vec::new();
    if plans
        .iter()
        .any(|p| p.selected && p.scope == Scope::Project)
    {
        for name in ["CLAUDE.md", "AGENTS.md"] {
            instructions.push(Edit::plan(
                std::env::current_dir()?.join(name),
                |previous| project_instructions(previous.unwrap_or_default()),
            )?);
        }
    }
    if !dry_run {
        for edit in plans
            .iter()
            .filter(|p| p.selected)
            .map(|p| &p.file)
            .chain(&instructions)
        {
            edit.apply()
                .with_context(|| format!("Writing {}", edit.path.display()))?;
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({"dry_run":dry_run, "clients":plans, "instructions":instructions})
            )?
        );
    } else {
        for p in &plans {
            let action = if !p.selected {
                "not detected"
            } else if !p.file.changed {
                "unchanged"
            } else if dry_run {
                "would write"
            } else {
                "configured"
            };
            println!(
                "{}: {action} ({})",
                p.client.to_possible_value().unwrap().get_name(),
                p.file.path.display()
            );
            if dry_run && p.selected {
                println!("{}", p.file.content);
            }
        }
        for file in instructions {
            println!("Project instructions: {}", file.path.display());
        }
    }
    Ok(())
}

const INSTRUCTION_START: &str = "<!-- code-explorer:start -->";
const INSTRUCTION_END: &str = "<!-- code-explorer:end -->";
const PROJECT_INSTRUCTIONS: &str = "<!-- code-explorer:start -->\n\
## Code Explorer\n\
For code location, structure, callers, inheritance or change impact, call Code Explorer before broad grep or file reads.\n\
Use `query` to locate code, `context` for a symbol, and `impact` for transitive callers (`direction: upstream`, `expand_owners: false` for call-only chains).\n\
Verify the cited source before answering or editing. An empty graph result does not prove absence: check tests and examples too.\n\
<!-- code-explorer:end -->";

/// Replace only our delimited section; preserve the project's own guidance.
fn project_instructions(existing: &str) -> anyhow::Result<String> {
    if existing.matches(INSTRUCTION_START).count() > 1
        || existing.matches(INSTRUCTION_END).count() > 1
    {
        anyhow::bail!("Duplicate Code Explorer instruction markers; repair them before installing");
    }
    let newline = if existing.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let instructions = PROJECT_INSTRUCTIONS.replace('\n', newline);
    match (
        existing.find(INSTRUCTION_START),
        existing.find(INSTRUCTION_END),
    ) {
        (Some(start), Some(end)) if end >= start => Ok(format!(
            "{}{}{}",
            &existing[..start],
            instructions,
            &existing[end + INSTRUCTION_END.len()..]
        )),
        (None, None) => {
            let separator = if existing.is_empty() {
                String::new()
            } else if existing.ends_with('\n') {
                newline.to_string()
            } else {
                newline.repeat(2)
            };
            Ok(format!("{existing}{separator}{instructions}{newline}"))
        }
        _ => anyhow::bail!(
            "Incomplete Code Explorer instruction markers; repair them before installing"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preserved_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("code-explorer-install-audit-")
            .disable_cleanup(true)
            .tempdir()
            .unwrap()
    }

    #[test]
    fn install_rejects_nested_duplicate_markers_without_losing_text() {
        let dir = preserved_dir();
        let path = dir.path().join("AGENTS.md");
        let original = format!(
            "user before\n{INSTRUCTION_START}\nuser between markers\n{INSTRUCTION_START}\nold\n{INSTRUCTION_END}\nuser after\n{INSTRUCTION_END}\n"
        );
        std::fs::write(&path, &original).unwrap();
        let plan = Edit::plan(path.clone(), |previous| {
            project_instructions(previous.unwrap_or_default())
        });
        assert!(
            plan.is_err(),
            "duplicate markers must be refused without deleting user text"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    #[test]
    fn install_preserves_crlf_in_replaced_instructions() {
        let dir = preserved_dir();
        let path = dir.path().join("AGENTS.md");
        let original =
            format!("intro\r\n{INSTRUCTION_START}\r\nold\r\n{INSTRUCTION_END}\r\noutro\r\n");
        std::fs::write(&path, &original).unwrap();
        let plan = Edit::plan(path, |previous| {
            project_instructions(previous.unwrap_or_default())
        })
        .unwrap();
        assert!(
            !plan.content.replace("\r\n", "").contains('\n'),
            "a CRLF file must not acquire standalone LF characters"
        );
    }

    #[test]
    fn install_keeps_preexisting_backups() {
        let dir = preserved_dir();
        let path = dir.path().join(".mcp.json");
        let backup = dir.path().join(".mcp.json.bak");
        let backup_one = dir.path().join(".mcp.json.bak.1");
        std::fs::write(&path, "original configuration").unwrap();
        std::fs::write(&backup, "personal backup").unwrap();
        std::fs::write(&backup_one, "another backup").unwrap();
        // Hard links retain the original inodes even on the defective path.
        std::fs::hard_link(&path, dir.path().join("original-preserved")).unwrap();
        std::fs::hard_link(&backup, dir.path().join("backup-preserved")).unwrap();
        let edit = Edit::plan(path.clone(), |_| Ok("new configuration".into())).unwrap();
        edit.apply().unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "personal backup");
        assert_eq!(
            std::fs::read_to_string(backup_one).unwrap(),
            "another backup"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".mcp.json.bak.2")).unwrap(),
            "original configuration"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new configuration");
    }

    #[test]
    fn install_refuses_read_only_configuration() {
        let dir = preserved_dir();
        let path = dir.path().join(".mcp.json");
        std::fs::write(&path, "original configuration").unwrap();
        std::fs::hard_link(&path, dir.path().join("original-preserved")).unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).unwrap();
        let edit = Edit::plan(path.clone(), |_| Ok("new configuration".into())).unwrap();
        assert!(
            edit.apply().is_err(),
            "read-only configuration must not be changed"
        );
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "original configuration"
        );
    }

    #[test]
    fn install_keeps_other_servers_and_escapes_executable_path() {
        let dir = preserved_dir();
        let path = dir.path().join(".mcp.json");
        let original = r#"{"mcpServers":{"other":{"command":"other"}},"userSetting":42}"#;
        let executable = "C:\\Program Files\\Été\\tool\".exe";
        std::fs::write(&path, original).unwrap();
        let plan = Edit::plan(path, |previous| {
            config::render(Client::Claude, previous, executable, None)
        })
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&plan.content).unwrap();
        assert_eq!(value["mcpServers"]["other"]["command"], "other");
        assert_eq!(value["mcpServers"]["code-explorer"]["command"], executable);
        assert_eq!(value["userSetting"], 42);
    }

    #[test]
    fn install_preserves_jsonc_and_refuses_invalid_json() {
        let dir = preserved_dir();
        let path = dir.path().join(".mcp.json");
        let commented =
            "{\n  // personal comment\n  \"servers\": {\"other\": {\"command\": \"keep\"}}\n}";
        std::fs::write(&path, commented).unwrap();
        let vscode = Edit::plan(path.clone(), |previous| {
            config::render(Client::Vscode, previous, "/tmp/a b/é", None)
        })
        .unwrap();
        assert!(vscode.content.contains("// personal comment"));
        assert!(vscode.content.contains("\"other\""));
        assert!(vscode.content.contains("/tmp/a b/é"));
        let invalid = Edit::plan(path.clone(), |previous| {
            config::render(Client::Claude, previous, "exe", None)
        });
        assert!(invalid.is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), commented);
    }

    #[test]
    fn install_preserves_no_final_newline_and_refuses_stray_end_marker() {
        let dir = preserved_dir();
        let path = dir.path().join("AGENTS.md");
        std::fs::write(&path, "user text").unwrap();
        let plan = Edit::plan(path.clone(), |previous| {
            project_instructions(previous.unwrap_or_default())
        })
        .unwrap();
        assert!(plan.content.starts_with("user text\n\n"));
        assert_eq!(project_instructions(&plan.content).unwrap(), plan.content);

        let original =
            format!("example: `{INSTRUCTION_END}`\n{INSTRUCTION_START}\nold\n{INSTRUCTION_END}\n");
        std::fs::write(&path, &original).unwrap();
        let ambiguous = Edit::plan(path.clone(), |previous| {
            project_instructions(previous.unwrap_or_default())
        });
        assert!(ambiguous.is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    #[test]
    fn instructions_preserve_user_text_and_are_idempotent() {
        let original = "# Project\nKeep this instruction.\n";
        let once = project_instructions(original).unwrap();
        assert!(once.starts_with(original));
        assert_eq!(once, project_instructions(&once).unwrap());
        let with_tail = format!("{once}\n## User section\nAlso keep this.\n");
        assert_eq!(with_tail, project_instructions(&with_tail).unwrap());
        assert!(project_instructions(INSTRUCTION_START).is_err());
    }
}
