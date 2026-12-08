//! Change only the requested server, retaining adjacent settings and comments.
use anyhow::{ensure, Context, Result};
use jsonc_parser::{common::Ranged, parse_to_ast, ParseOptions};
use serde_json::{json, Value};
use toml_edit::{value, Array, Document, Item, Table};

use super::clients::Client;

pub fn render(
    client: Client,
    previous: Option<&str>,
    exe: &str,
    opencode_major: Option<u8>,
) -> Result<String> {
    let bom = previous.is_some_and(|s| s.starts_with('\u{feff}'));
    let text = previous.map(|s| s.strip_prefix('\u{feff}').unwrap_or(s));
    let content = if client == Client::Codex {
        codex(text.unwrap_or_default(), exe)?
    } else {
        json_config(client, text, exe, opencode_major)?
    };
    Ok(if bom {
        format!("\u{feff}{content}")
    } else {
        content
    })
}

fn json_config(
    client: Client,
    previous: Option<&str>,
    exe: &str,
    opencode_major: Option<u8>,
) -> Result<String> {
    let text = previous.filter(|s| !s.trim().is_empty()).unwrap_or("{}");
    let jsonc = matches!(client, Client::Vscode | Client::Opencode | Client::Gemini);
    let options = ParseOptions {
        allow_comments: jsonc,
        allow_trailing_commas: jsonc,
        allow_loose_object_property_names: false,
    };
    let parsed = parse_to_ast(text, &Default::default(), &options)?;
    let mut object = parsed
        .value
        .as_ref()
        .and_then(|v| v.as_object())
        .context("Expected a JSON object")?;
    let stdio = json!({"command": exe, "args": ["mcp"]});
    let (keys, server): (&[&str], Value) = match client {
        Client::Vscode => (
            &["servers"],
            json!({"type": "stdio", "command": exe, "args": ["mcp"]}),
        ),
        Client::Opencode => {
            // V1 stores named servers under mcp. V2 moved them under mcp.servers.
            let mcp = object.get_object("mcp");
            let nested = mcp
                .and_then(|m| m.get_object("servers"))
                .is_some_and(|s| s.get("type").is_none());
            let major = opencode_major.unwrap_or(if nested { 2 } else { 1 });
            let path: &[&str] = if major == 2 {
                &["mcp", "servers"]
            } else {
                &["mcp"]
            };
            (path, json!({"type": "local", "command": [exe, "mcp"]}))
        }
        Client::CodeBuddy => {
            let keys: &[&str] =
                if object.get("mcpServers").is_none() && object.get("servers").is_some() {
                    &["servers"]
                } else {
                    &["mcpServers"]
                };
            (
                keys,
                json!({"name":"code-explorer","transport":{"type":"stdio","command":exe,"args":["mcp"]}}),
            )
        }
        _ => (&["mcpServers"], stdio),
    };

    let path: Vec<_> = keys.iter().copied().chain(["code-explorer"]).collect();
    let mut output = text.to_string();
    for (depth, key) in path.iter().enumerate() {
        let indent = "  ".repeat(depth + 1);
        if let Some(prop) = object.get(key) {
            ensure!(
                object
                    .properties
                    .iter()
                    .filter(|p| p.name.as_str() == *key)
                    .count()
                    == 1,
                "Duplicate configuration key {key}"
            );
            if depth == path.len() - 1 {
                if Value::from(prop.value.clone()) == server {
                    return Ok(output);
                }
                let replacement =
                    serde_json::to_string_pretty(&server)?.replace('\n', &format!("\n{indent}"));
                output.replace_range(prop.value.start()..prop.value.end(), &replacement);
                break;
            }
            object = prop
                .value
                .as_object()
                .with_context(|| format!("Expected an object at {key}"))?;
        } else {
            // Insert a single property at the opening brace. Everything following
            // it, including any comments and trailing comma, keeps its exact bytes.
            let mut child = server;
            for parent in path[depth + 1..].iter().rev() {
                child = json!({(parent.to_string()): child});
            }
            let child = serde_json::to_string_pretty(&child)?.replace('\n', &format!("\n{indent}"));
            let at = object.start() + 1;
            let separator = if object.properties.is_empty() {
                ""
            } else {
                ","
            };
            let closing_indent = if text[at..].starts_with(['\n', '\r']) {
                String::new()
            } else {
                format!("\n{}", "  ".repeat(depth))
            };
            output.insert_str(
                at,
                &format!("\n{indent}\"{key}\": {child}{separator}{closing_indent}"),
            );
            break;
        }
    }
    if previous.is_none() {
        output.push('\n');
    }
    Ok(output)
}

fn codex(text: &str, exe: &str) -> Result<String> {
    let mut doc: Document = text.parse()?;
    let mut parent = Table::new();
    parent.set_implicit(true);
    let servers = doc
        .entry("mcp_servers")
        .or_insert(Item::Table(parent))
        .as_table_like_mut()
        .context("Expected a TOML table at mcp_servers")?;
    let mut args = Array::new();
    args.push("mcp");
    let mut entry = Table::new();
    entry["command"] = value(exe);
    entry["args"] = value(args);
    entry["enabled"] = value(true);
    entry["startup_timeout_sec"] = value(30);

    if let Some(existing) = servers.get("code_explorer") {
        ensure!(
            existing.is_table_like(),
            "Expected a TOML table at mcp_servers.code_explorer"
        );
        if existing.get("command").and_then(Item::as_str) == Some(exe)
            && existing
                .get("args")
                .and_then(Item::as_array)
                .is_some_and(|args| {
                    args.len() == 1 && args.get(0).and_then(|v| v.as_str()) == Some("mcp")
                })
            && existing.get("enabled").and_then(Item::as_bool) != Some(false)
            && existing.get("url").is_none()
        {
            return Ok(text.to_owned());
        }
    }
    servers.insert("code_explorer", Item::Table(entry));
    Ok(doc.to_string())
}
