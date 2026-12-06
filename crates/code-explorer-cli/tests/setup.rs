use std::{fs, process::Command};

#[test]
fn setup_help_announces_the_deprecation() {
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let line = stdout
        .lines()
        .find(|line| line.trim_start().starts_with("setup "))
        .unwrap_or_default();
    assert!(line.to_lowercase().contains("deprecated"), "{stdout}");
    assert!(!line.contains("Configure MCP"), "{line}");
}

#[test]
fn setup_redirects_to_the_supported_installer_even_if_editors_are_detected() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    for editor in ["Code", "Cursor"] {
        fs::create_dir_all(home.join(".config").join(editor).join("User")).unwrap();
        fs::create_dir_all(home.join(editor).join("User")).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .arg("setup")
        .current_dir(temp.path())
        .env("HOME", &home)
        .env("APPDATA", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("deprecated"), "{stdout}");
    for client in ["vscode", "cursor"] {
        assert!(
            stdout.contains(&format!("mcp-install --scope project --client {client}")),
            "{stdout}"
        );
    }
    assert!(!stdout.contains("settings.json"), "{stdout}");
    assert!(!stdout.contains("mcpServers"), "{stdout}");
    assert!(!temp.path().join(".vscode").exists());
    assert!(!temp.path().join(".cursor").exists());
}
