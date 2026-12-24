//! The `clean` command: delete Code Explorer index data.

use code_explorer_core::storage::repo_manager;
use std::path::Path;

pub fn run(force: bool, all: bool, storage: super::utils::StorageArgs) -> anyhow::Result<()> {
    let layout = storage.for_clean()?;
    layout.check_clean_registry()?;
    if all {
        clean_all(force, &layout)
    } else {
        clean_current(force, &layout)
    }
}

fn clean_current(force: bool, layout: &repo_manager::IndexStorage) -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?.canonicalize()?;
    let index = layout.clean_path(&cwd)?;
    for entry in repo_manager::read_registry_from(&layout.registry_path())? {
        if Path::new(&entry.path).as_os_str() == cwd.as_os_str() {
            check_record(&entry, &index)?;
        }
    }

    if !index.try_exists()? {
        println!("No Code Explorer index found in {}", cwd.display());
        return Ok(());
    }

    if !force {
        println!(
            "This will delete the Code Explorer index at {}",
            index.display()
        );
        println!("Use --force to skip this confirmation.");
        // In a real CLI we'd prompt for confirmation. Since we can't
        // do interactive input easily, we require --force.
        return Ok(());
    }

    // Delete the .codeexplorer directory
    std::fs::remove_dir_all(&index)?;
    println!("Deleted Code Explorer index at {}", index.display());

    // Unregister from selected registry
    layout.unregister_index(&cwd, &index)?;

    println!("Repository unregistered from selected registry.");
    Ok(())
}

fn clean_all(force: bool, layout: &repo_manager::IndexStorage) -> anyhow::Result<()> {
    let entries = repo_manager::read_registry_from(&layout.registry_path())?;

    if entries.is_empty() {
        println!("No repositories indexed.");
        return Ok(());
    }

    if !force {
        println!(
            "This will delete Code Explorer indexes for {} repositories:",
            entries.len()
        );
        for entry in &entries {
            println!("  {} ({})", entry.name, entry.path);
        }
        println!();
        println!("Use --force to proceed.");
        return Ok(());
    }

    let mut failed = 0;
    for entry in &entries {
        if let Err(error) = clean_entry(layout, entry) {
            eprintln!("Failed to clean {} ({}): {error}", entry.name, entry.path);
            failed += 1;
        }
    }
    println!(
        "Cleaned {}/{} repositories.",
        entries.len() - failed,
        entries.len()
    );
    anyhow::ensure!(failed == 0, "{failed} repositories could not be cleaned");
    Ok(())
}

fn check_record(entry: &repo_manager::RegistryEntry, index: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        Path::new(&entry.storage_path).as_os_str() == index.as_os_str(),
        "Unexpected index path: {} (expected {})",
        entry.storage_path,
        index.display()
    );
    Ok(())
}

fn clean_entry(
    layout: &repo_manager::IndexStorage,
    entry: &repo_manager::RegistryEntry,
) -> anyhow::Result<()> {
    let repo = Path::new(&entry.path);
    let index = layout.clean_path(repo)?;
    check_record(entry, &index)?;
    if index.try_exists()? {
        std::fs::remove_dir_all(&index)?;
        println!("Deleted: {} ({})", entry.name, index.display());
    }
    layout.unregister_index(repo, &index)?;
    Ok(())
}
