//! The `impact` command: blast radius analysis via in-memory snapshot.

use std::path::Path;

use code_explorer_core::impact::{
    analyze_impact_with_options, ImpactDirectionResult, ImpactOptions,
};
use code_explorer_core::storage::repo_manager;

pub(super) const DEPENDENCIES_HEADING: &str = "Downstream (calls / dependencies)";
pub(super) const DEPENDENTS_HEADING: &str =
    "Upstream (called by / potentially impacted if modified)";

pub async fn run(
    target: &str,
    repo: Option<&str>,
    direction: &str,
    max_depth: usize,
    options: ImpactOptions,
    no_owner_expansion: bool,
) -> anyhow::Result<()> {
    if target.trim().is_empty() {
        anyhow::bail!("Impact target cannot be empty. Provide a symbol, for example: code-explorer impact normalize_name.");
    }
    let repo_path = resolve_repo_path(repo)?;
    crate::commands::utils::check_and_warn_stale_index(&repo_path);
    let storage = repo_manager::get_storage_paths(&repo_path);
    let snap = code_explorer_db::snapshot::snapshot_path(&storage.storage_path);

    if !snap.exists() {
        return Err(anyhow::anyhow!(
            "No graph snapshot found. Run 'code-explorer analyze' here, or use --repo PATH / cd to an indexed repository."
        ));
    }

    let graph = code_explorer_db::snapshot::load_snapshot(&snap)?;
    code_explorer_core::symbol::selection::select_symbol_with_test_filter(
        &graph,
        target,
        None,
        options.exclude_tests,
    )?;
    let Some(impact) = analyze_impact_with_options(&graph, target, max_depth, options) else {
        println!("Symbol '{}' not found.", target);
        return Ok(());
    };

    let use_downstream = direction == "downstream" || direction == "both";
    let use_upstream = direction == "upstream" || direction == "both";

    println!(
        "Impact Analysis for '{}' (direction: {})",
        impact.target.name, direction
    );
    println!("ID: {}", impact.target.id);
    if no_owner_expansion {
        println!("Owner expansion: disabled");
    }
    println!("{}", "-".repeat(50));

    if use_downstream {
        println!("\n{DEPENDENCIES_HEADING}:");
        bfs_print(&graph, &impact.downstream, "dependencies");
    }

    if use_upstream {
        println!("\n{DEPENDENTS_HEADING}:");
        bfs_print(&graph, &impact.upstream, "potentially impacted");
    }

    Ok(())
}

fn bfs_print(
    graph: &code_explorer_core::graph::KnowledgeGraph,
    result: &ImpactDirectionResult,
    total_label: &str,
) {
    for (index, count) in result.depth_counts.iter().enumerate() {
        if *count == 0 {
            continue;
        }
        let depth = index + 1;
        println!("  Depth {} ({} nodes):", depth, count);
        // Never hide a requested caller behind a per-depth preview. Stable
        // ordering also makes a large answer easy to compare or pipe to grep.
        let mut nodes: Vec<_> = result
            .node_ids_at_depth(depth)
            .filter_map(|id| graph.get_node(id))
            .collect();
        nodes.sort_by(|a, b| {
            (&a.properties.name, &a.properties.file_path, &a.id).cmp(&(
                &b.properties.name,
                &b.properties.file_path,
                &b.id,
            ))
        });
        for node in nodes {
            let loc = match node.properties.start_line {
                Some(l) => format!("{}:{}", node.properties.file_path, l),
                None => node.properties.file_path.clone(),
            };
            println!(
                "    {} {} ({})",
                node.label.as_str(),
                node.properties.name,
                loc
            );
        }
    }

    println!("  Total {total_label}: {} symbols", result.total());
}

fn resolve_repo_path(repo: Option<&str>) -> anyhow::Result<std::path::PathBuf> {
    match repo {
        Some(r) => {
            let p = Path::new(r);
            Ok(p.canonicalize().unwrap_or_else(|_| p.to_path_buf()))
        }
        None => Ok(std::env::current_dir()?),
    }
}
