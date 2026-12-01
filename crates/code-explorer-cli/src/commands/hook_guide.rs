//! A bounded, advisory hook. No subprocess, graph load, network or permission decision.
use serde_json::{json, Value};
use std::io::{Read, Write};

pub fn run() {
    let mut raw = Vec::new();
    if std::io::stdin().take(65_537).read_to_end(&mut raw).is_err() || raw.len() > 65_536 {
        return;
    }
    let Ok(event) = serde_json::from_slice::<Value>(&raw) else {
        return;
    };
    let Some(hint) = hint(&event) else {
        return;
    };
    let event_name = if event["hook_event_name"] == "AfterTool" {
        "AfterTool"
    } else {
        "PreToolUse"
    };
    let output =
        json!({"hookSpecificOutput": {"hookEventName": event_name, "additionalContext": hint}});
    // Broken pipes and malformed input are deliberately silent, successful no-ops.
    let _ = writeln!(std::io::stdout().lock(), "{output}");
}

fn words(command: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    for c in command.chars() {
        if escaped {
            word.push(c);
            escaped = false;
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else if c.is_whitespace() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if quote.is_some() || escaped {
        return None;
    }
    if !word.is_empty() {
        words.push(word);
    }
    Some(words)
}

fn symbol(pattern: &str) -> Option<&str> {
    let p = pattern
        .trim()
        .trim_start_matches('^')
        .trim_start_matches("\\b");
    let p = [
        "class ",
        "interface ",
        "struct ",
        "func ",
        "function ",
        "def ",
    ]
    .iter()
    .find_map(|prefix| p.strip_prefix(prefix))
    .unwrap_or(p);
    let end = p
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
        .unwrap_or(p.len());
    let name = &p[..end];
    let tail = &p[end..];
    let bare = tail.is_empty() || tail == "$" || tail == "\\b";
    let call = ["(", "\\(", "\\s*\\(", "\\s*\\(", "["]
        .iter()
        .any(|v| tail.starts_with(v));
    if !(bare || call)
        || name.len() < 3
        || name.len() > 120
        || !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
    {
        return None;
    }
    if bare
        && !(name.contains('_')
            || name.chars().any(|c| c.is_ascii_lowercase())
                && name.chars().any(|c| c.is_ascii_uppercase()))
    {
        return None;
    }
    Some(name)
}

pub(super) fn hint(event: &Value) -> Option<String> {
    let tool = event["tool_name"].as_str()?;
    let input = &event["tool_input"];
    let pattern;
    let query = match tool {
        "Grep" | "grep_search" | "search_file_content" => input["pattern"].as_str()?,
        "Glob" | "glob" => {
            pattern = input["pattern"]
                .as_str()?
                .rsplit('/')
                .next()?
                .split('.')
                .next()?
                .trim_matches('*')
                .to_string();
            &pattern
        }
        "Bash" | "run_shell_command" => {
            let args = words(input["command"].as_str()?)?;
            let executable = args.first()?.rsplit('/').next()?;
            if !matches!(executable, "rg" | "grep" | "find") {
                return None;
            }
            if executable == "find" {
                let position = args.iter().position(|a| a == "-name" || a == "-iname")?;
                pattern = args
                    .get(position + 1)?
                    .split('.')
                    .next()?
                    .trim_matches('*')
                    .to_string();
                return symbol(&pattern).map(|name| format!("Symbol lookup: use code-explorer query '{name}' (or MCP query), then verify the cited source."));
            }
            let mut selected = None;
            let mut skip_value = false;
            for arg in &args[1..] {
                if skip_value {
                    skip_value = false;
                    continue;
                }
                if [
                    "-g",
                    "--glob",
                    "-t",
                    "--type",
                    "--type-add",
                    "-A",
                    "-B",
                    "-C",
                    "--include",
                    "--exclude",
                ]
                .contains(&arg.as_str())
                {
                    skip_value = true;
                    continue;
                }
                if arg.starts_with('-') {
                    continue;
                }
                selected = Some(arg.clone());
                break;
            }
            pattern = selected?;
            &pattern
        }
        _ => return None,
    };
    let name = symbol(query)?;
    let intent = input["description"].as_str().unwrap_or("").to_lowercase();
    let command = if ["impact", "caller", "appelant"]
        .iter()
        .any(|s| intent.contains(s))
    {
        format!("impact '{name}' --direction upstream --no-owner-expansion")
    } else {
        format!("context '{name}'")
    };
    Some(format!("Symbol lookup: use code-explorer {command} (or the matching MCP tool), then verify the cited source."))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advisory_only_for_symbol_searches() {
        for pattern in [
            "createProgram",
            "\\bParseBinary\\(",
            "^class ReferenceEmitter",
            "stripExtension(",
        ] {
            assert!(
                hint(&json!({"tool_name":"Grep","tool_input":{"pattern":pattern}})).is_some(),
                "{pattern}"
            );
        }
        for pattern in [
            "TODO",
            "error connecting to server",
            "hello world",
            "https://example.org",
            "*.ts",
            "version",
            "404",
        ] {
            assert!(
                hint(&json!({"tool_name":"Grep","tool_input":{"pattern":pattern}})).is_none(),
                "{pattern}"
            );
        }
        assert!(hint(&json!({"tool_name":"Bash","tool_input":{"command":"rg -n -g '*.ts' 'createProgram' packages"}})).is_some());
        assert!(
            hint(&json!({"tool_name":"Bash","tool_input":{"command":"echo createProgram"}}))
                .is_none()
        );
        assert!(hint(&json!({"tool_name":"Glob","tool_input":{"pattern":"**/*.ts"}})).is_none());
    }
}
