//! The `watch` command: updates the index of a repository when its files change.
//!
//! Each update is the one `analyze --incremental --saved-options` performs, so
//! the watched index keeps the options it was built with, lives where every
//! other command looks for it, and holds the graph of a full analysis.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use colored::Colorize;
use notify_debouncer_mini::new_debouncer;

use super::analyze::{self, AnalyzeOptions};
use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::storage::repo_manager::IndexStorage;

pub async fn run(path: Option<&str>, storage: &IndexStorage) -> Result<()> {
    let repo_path = Path::new(path.unwrap_or(".")).canonicalize()?;

    println!("{}", "Code Explorer Watch Mode".green().bold());
    println!("Watching: {}", repo_path.display());
    println!("Press Ctrl+C to stop\n");

    // Listen before the first analysis: an edit made while it runs counts.
    let (tx, rx) = std::sync::mpsc::channel();
    let mut debouncer = new_debouncer(Duration::from_millis(500), tx)?;
    debouncer
        .watcher()
        .watch(&repo_path, notify::RecursiveMode::Recursive)?;

    if !storage.paths(&repo_path)?.has_index() {
        println!(
            "{}",
            "No existing index. Running initial analysis...".yellow()
        );
        update(&repo_path, storage).await?;
    }
    println!("{}", "Watching for changes...".green());

    while let Ok(first) = rx.recv() {
        // Whatever piled up during the previous update needs one more, not one each.
        let mut changed = false;
        for batch in std::iter::once(first).chain(rx.try_iter()) {
            match batch {
                Ok(events) => {
                    changed |= events
                        .iter()
                        .any(|event| is_watched_source(&repo_path, &event.path))
                }
                Err(error) => eprintln!("{} Watch error: {error}", "!".red()),
            }
        }
        if changed {
            println!("{} Change detected, updating...", ">>>".yellow().bold());
            if let Err(error) = update(&repo_path, storage).await {
                eprintln!("    {} Update failed: {error}", "!".red());
            }
        }
    }
    Ok(())
}

async fn update(repo_path: &Path, storage: &IndexStorage) -> Result<()> {
    let path = repo_path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Repository path is not valid UTF-8"))?;
    let options = AnalyzeOptions {
        incremental: true,
        saved_options: true,
        quiet: true,
        ..Default::default()
    };
    analyze::run(path, storage, options).await
}

/// Build output and the index itself change all the time; neither is a source.
fn is_watched_source(repo_path: &Path, path: &Path) -> bool {
    let relative = path
        .strip_prefix(repo_path)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let ignored = relative
        .split('/')
        .any(|part| matches!(part, ".codeexplorer" | ".git" | "target" | "node_modules"));
    !ignored
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(is_watch_extension)
}

fn is_watch_extension(ext: &str) -> bool {
    SupportedLanguage::from_extension(&format!(".{ext}")).is_some()
        || code_explorer_ingest::phases::docs::DocKind::from_path(&format!("file.{ext}")).is_some()
}

#[cfg(test)]
mod tests {
    #[test]
    fn watch_recognizes_document_extensions() {
        for ext in ["md", "markdown", "txt", "rst"] {
            assert!(super::is_watch_extension(ext), "{ext}");
        }
        assert!(super::is_watch_extension("rs"));
        assert!(!super::is_watch_extension("png"));
    }
}
