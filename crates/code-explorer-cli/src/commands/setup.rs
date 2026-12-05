//! Guide users to the supported MCP installer.

pub fn run() -> anyhow::Result<()> {
    println!("The setup command is deprecated. Use mcp-install instead.");
    println!("From your project directory, choose your editor:");
    println!("  code-explorer mcp-install --scope project --client vscode");
    println!("  code-explorer mcp-install --scope project --client cursor");
    println!("Add --dry-run to preview changes, or use mcp-install --help for other clients.");
    Ok(())
}
