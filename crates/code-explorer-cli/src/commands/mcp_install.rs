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
    match (
        existing.find(INSTRUCTION_START),
        existing.find(INSTRUCTION_END),
    ) {
        (Some(start), Some(end)) if end >= start => Ok(format!(
            "{}{}{}",
            &existing[..start],
            PROJECT_INSTRUCTIONS,
            &existing[end + INSTRUCTION_END.len()..]
        )),
        (None, None) => Ok(format!(
            "{}{}{}\n",
            existing,
            if existing.is_empty() {
                ""
            } else if existing.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            },
            PROJECT_INSTRUCTIONS
        )),
        _ => anyhow::bail!(
            "Incomplete Code Explorer instruction markers; repair them before installing"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
