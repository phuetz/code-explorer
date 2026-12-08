//! The `context` command: 360-degree symbol view via in-memory snapshot.

use std::collections::HashMap;

use code_explorer_core::graph::types::{NodeLabel, RelationshipType};
use code_explorer_core::storage::repo_manager::IndexStorage;
use code_explorer_core::symbol::selection::select_symbol_with_test_filter;
use code_explorer_core::test_paths::is_test_symbol;
use code_explorer_ingest::phases::parsing::context_source;

pub async fn run(
    name: &str,
    repo: Option<&str>,
    exclude_tests: bool,
    with_source: bool,
    index_storage: &IndexStorage,
) -> anyhow::Result<()> {
    let repo_path = crate::commands::query_cmd::resolve_repo_path_with(repo, index_storage)?;
    let storage = index_storage.paths(&repo_path)?;
    crate::commands::utils::check_and_warn_stale_index(&repo_path, &storage.storage_path);
    let snap = code_explorer_db::snapshot::snapshot_path(&storage.storage_path);

    if !snap.exists() {
        return Err(anyhow::anyhow!(
            "No graph snapshot found. Run 'code-explorer analyze' here, or use --repo PATH / cd to an indexed repository."
        ));
    }

    let graph = code_explorer_db::snapshot::load_snapshot(&snap)?;
    let Some(node) = select_symbol_with_test_filter(&graph, name, None, exclude_tests)? else {
        anyhow::bail!("Symbol '{}' not found.", name);
    };
    let node_id = &node.id;

    println!("Symbol: {} ({})", node.properties.name, node.label.as_str());
    println!("ID:     {}", node.id);
    println!("File:   {}", node.properties.file_path);
    if let (Some(s), Some(e)) = (node.properties.start_line, node.properties.end_line) {
        println!("Lines:  {}-{}", s, e);
    }
    let details = context_source::for_node(&repo_path, &graph, node, with_source, || true);
    if let Some(signature) = details.signature {
        println!("Signature: {signature}");
    }
    if let Some(source) = details.source {
        match source {
            Ok(excerpt) => {
                let status = if excerpt.truncated {
                    " (truncated)"
                } else {
                    ""
                };
                println!("\nSource{status}:\n{}\n", excerpt.text);
            }
            Err(reason) => println!("Source unavailable for this symbol. {reason}"),
        }
    }
    println!(
        "Usage: {} ({})",
        node.properties
            .liveness_status
            .as_deref()
            .unwrap_or("unknown"),
        if exclude_tests {
            "full-graph provenance omitted with --exclude-tests"
        } else {
            node.properties.liveness_reason.as_deref().unwrap_or(
                if matches!(node.label, NodeLabel::Function | NodeLabel::Method) {
                    "no liveness provenance recorded; reindex to assess static references"
                } else {
                    "liveness is not assessed for this symbol kind"
                },
            )
        }
    );
    if let Some(notes) = node
        .properties
        .ambiguous_calls
        .as_ref()
        .filter(|_| !exclude_tests)
    {
        println!("\nAmbiguous calls ({}):", notes.len());
        for note in notes {
            println!("  {note}");
        }
    }

    // Collect incoming and outgoing
    let mut callers = Vec::new();
    let mut callees = Vec::new();
    let mut other_in = Vec::new();
    let mut other_out = Vec::new();
    let mut caller_evidence = HashMap::new();
    let mut callee_evidence = HashMap::new();

    for rel in graph.iter_relationships() {
        if exclude_tests
            && [&rel.source_id, &rel.target_id].iter().any(|id| {
                graph
                    .get_node(id)
                    .is_some_and(|n| is_test_symbol(&n.properties))
            })
        {
            continue;
        }
        if rel.target_id == *node_id {
            match rel.rel_type {
                RelationshipType::Calls => {
                    callers.push(rel.source_id.clone());
                    caller_evidence
                        .insert(rel.source_id.clone(), (rel.confidence, rel.reason.as_str()));
                }
                _ => other_in.push((rel.source_id.clone(), rel.rel_type)),
            }
        }
        if rel.source_id == *node_id {
            match rel.rel_type {
                RelationshipType::Calls => {
                    callees.push(rel.target_id.clone());
                    callee_evidence
                        .insert(rel.target_id.clone(), (rel.confidence, rel.reason.as_str()));
                }
                _ => other_out.push((rel.target_id.clone(), rel.rel_type)),
            }
        }
    }

    if !callers.is_empty() {
        println!("\nCallers ({}):", callers.len());
        for caller_id in &callers {
            if let Some(c) = graph.get_node(caller_id) {
                let (confidence, reason) =
                    caller_evidence.get(caller_id).copied().unwrap_or((0.0, ""));
                println!(
                    "  <- {} {} [confidence {:.2}; {}]",
                    c.label.as_str(),
                    c.properties.name,
                    confidence,
                    reason
                );
            }
        }
        let mut paths = Vec::new();
        for caller_id in &callers {
            let Some(caller) = graph.get_node(caller_id) else {
                continue;
            };
            for rel in graph
                .iter_relationships()
                .filter(|r| r.target_id == *caller_id && r.rel_type == RelationshipType::Calls)
            {
                if let Some(source) = graph.get_node(&rel.source_id) {
                    if exclude_tests && is_test_symbol(&source.properties) {
                        continue;
                    }
                    paths.push(format!(
                        "  <- {} <- {}",
                        caller.properties.name, source.properties.name
                    ));
                }
                if paths.len() >= 12 {
                    break;
                }
            }
            if paths.len() >= 12 {
                break;
            }
        }
        if !paths.is_empty() {
            println!("\nCaller paths (2 hops):");
            for path in paths {
                println!("{path}");
            }
        }
    }

    if !callees.is_empty() {
        println!("\nCallees ({}):", callees.len());
        for callee_id in &callees {
            if let Some(c) = graph.get_node(callee_id) {
                let (confidence, reason) =
                    callee_evidence.get(callee_id).copied().unwrap_or((0.0, ""));
                println!(
                    "  -> {} {} ({}:{}) [confidence {:.2}; {}]",
                    c.label.as_str(),
                    c.properties.name,
                    c.properties.file_path,
                    c.properties.start_line.unwrap_or(0),
                    confidence,
                    reason
                );
            }
        }

        let mut paths = Vec::new();
        for callee_id in &callees {
            let Some(callee) = graph.get_node(callee_id) else {
                continue;
            };
            for rel in graph
                .iter_relationships()
                .filter(|r| r.source_id == *callee_id && r.rel_type == RelationshipType::Calls)
            {
                if let Some(next) = graph.get_node(&rel.target_id) {
                    if exclude_tests && is_test_symbol(&next.properties) {
                        continue;
                    }
                    paths.push(format!(
                        "  -> {} -> {}",
                        callee.properties.name, next.properties.name
                    ));
                }
                if paths.len() >= 12 {
                    break;
                }
            }
            if paths.len() >= 12 {
                break;
            }
        }
        if !paths.is_empty() {
            println!("\nCallee paths (2 hops):");
            for path in paths {
                println!("{path}");
            }
        }
    }

    if !other_in.is_empty() {
        println!("\nIncoming relationships:");
        for (sid, rtype) in &other_in {
            if let Some(s) = graph.get_node(sid) {
                println!(
                    "  <--[{}]-- {} {}",
                    rtype.as_str(),
                    s.label.as_str(),
                    s.properties.name
                );
            }
        }
        let mut paths = Vec::new();
        for (sid, _) in &other_in {
            let Some(intermediate) = graph.get_node(sid) else {
                continue;
            };
            for rel in graph
                .iter_relationships()
                .filter(|r| r.target_id == *sid && r.rel_type == RelationshipType::DependsOn)
            {
                if let Some(source) = graph.get_node(&rel.source_id) {
                    if exclude_tests && is_test_symbol(&source.properties) {
                        continue;
                    }
                    paths.push(format!(
                        "  <-- {} <-- {}",
                        intermediate.properties.name, source.properties.name
                    ));
                }
                if paths.len() >= 12 {
                    break;
                }
            }
            if paths.len() >= 12 {
                break;
            }
        }
        if !paths.is_empty() {
            println!("\nIncoming dependency paths (2 hops):");
            for path in paths {
                println!("{path}");
            }
        }
    }

    if !other_out.is_empty() {
        println!("\nOutgoing relationships:");
        for (tid, rtype) in &other_out {
            if let Some(t) = graph.get_node(tid) {
                let location = t
                    .properties
                    .start_line
                    .map(|line| format!(" ({}:{line})", t.properties.file_path))
                    .unwrap_or_default();
                println!(
                    "  --[{}]--> {} {}{}",
                    rtype.as_str(),
                    t.label.as_str(),
                    t.properties.name,
                    location
                );
            }
        }
    }

    Ok(())
}
