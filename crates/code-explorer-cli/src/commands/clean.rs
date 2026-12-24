//! The `clean` command: delete Code Explorer index data.

use code_explorer_core::storage::repo_manager;

pub fn run(force: bool, all: bool) -> anyhow::Result<()> {
    let layout = super::utils::session_storage()?;
    layout.check_registry()?;
    if all {
        clean_all(force, &layout)
    } else {
        clean_current(force, &layout)
    }
}

fn clean_current(force: bool, layout: &repo_manager::IndexStorage) -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    let storage_paths = layout.paths(&cwd)?;

    if !storage_paths.storage_path.exists() {
        println!("No Code Explorer index found in {}", cwd.display());
        return Ok(());
    }

    if !force {
        println!(
            "This will delete the Code Explorer index at {}",
            storage_paths.storage_path.display()
        );
        println!("Use --force to skip this confirmation.");
        // In a real CLI we'd prompt for confirmation. Since we can't
        // do interactive input easily, we require --force.
        return Ok(());
    }

    // Delete the .codeexplorer directory
    std::fs::remove_dir_all(&storage_paths.storage_path)?;
    println!(
        "Deleted Code Explorer index at {}",
        storage_paths.storage_path.display()
    );

    // Unregister from selected registry
    layout.unregister_repo(&cwd)?;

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

    let mut cleaned = 0;
    for entry in &entries {
        let storage = std::path::Path::new(&entry.storage_path);
        // An external registry is data, never authority to delete arbitrary paths.
        let repo = std::path::Path::new(&entry.path);
        if layout.is_external() && layout.paths(repo)?.storage_path != storage {
            anyhow::bail!("Unexpected index path for {}", entry.name);
        }
        if storage.exists() {
            match std::fs::remove_dir_all(storage) {
                Ok(_) => {
                    println!("Deleted: {} ({})", entry.name, entry.storage_path);
                    cleaned += 1;
                }
                Err(e) => {
                    eprintln!("Failed to delete {}: {e}", entry.storage_path);
                    continue;
                }
            }
        }
        layout.unregister_repo(repo)?;
    }

    println!();
    println!("Cleaned {cleaned}/{} repositories.", entries.len());

    Ok(())
}
