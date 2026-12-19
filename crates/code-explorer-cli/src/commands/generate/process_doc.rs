//! Process documentation generator v2: produces markdown for each detected Process.
//!
//! Combines three evidence sources with explicit priority:
//! 1. Code (highest) — source code from the knowledge graph
//! 2. Traces (high) — runtime behavior, including raw trace parameters if --traces-dir provided
//! 3. RAG docs (informative) — external documentation via Mentions edges + FTS search

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use colored::Colorize;
use serde_json::Value;
use tracing::info;

use code_explorer_core::graph::types::*;
use code_explorer_core::graph::KnowledgeGraph;
use code_explorer_core::process_doc::{
    self, collect_full_evidence, ComponentInfo, Evidence, EvidenceSource, ProcessEvidence,
    ProcessStep, TraceParam,
};
use code_explorer_core::trace;

use super::utils::{
    community_display, count_noun, escape_mermaid_label, node_label_display, sanitize_filename,
    sanitize_mermaid_id,
};
use crate::commands::doc_lang::tr;
use crate::trf;

/// Generate process documentation pages.
/// Returns (id, title, filename) tuples for `_index.json` integration.
pub(super) fn generate_process_docs(
    graph: &KnowledgeGraph,
    repo_path: &Path,
    docs_dir: &Path,
    traces_dir: Option<&Path>,
) -> Result<Vec<(String, String, String)>> {
    let mut processes: Vec<(String, String, Option<u32>)> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::Process)
        .map(|n| {
            (
                n.id.clone(),
                n.properties.name.clone(),
                n.properties.step_count,
            )
        })
        .collect();

    if processes.is_empty() {
        info!("No processes found in graph, skipping process-doc generation");
        return Ok(Vec::new());
    }

    processes.sort_by(|a, b| {
        b.2.unwrap_or(0)
            .cmp(&a.2.unwrap_or(0))
            .then_with(|| a.0.cmp(&b.0))
    });

    let processes_dir = docs_dir.join("processes");
    std::fs::create_dir_all(&processes_dir)?;

    println!(
        "{} Generating process documentation ({} processes)...",
        "->".cyan(),
        processes.len()
    );

    // Load raw trace data if --traces-dir provided
    let trace_params = if let Some(dir) = traces_dir {
        println!("  Loading raw traces from {}...", dir.display());
        load_all_trace_params(dir, graph)
    } else {
        HashMap::new()
    };

    // Trace coverage only means something when the code is instrumented
    // (TraceLogger detected) or runtime traces were supplied; otherwise every
    // page would grade an absent convention as "0% — Faible".
    let measures_tracing = traces_dir.is_some()
        || graph
            .iter_nodes()
            .any(|n| n.properties.is_traced == Some(true));

    // Search for relevant RAG doc chunks via FTS
    let fts_rag_evidence = search_rag_chunks_for_processes(graph, &processes);

    let mut page_entries = Vec::new();
    let mut all_evidence: Vec<(String, ProcessEvidence)> = Vec::new();
    // Track filename slugs already written so two processes with the same
    // sanitized name (e.g. flows entering at a shared method) don't have one
    // silently clobber the other on disk. The overview at the bottom of this
    // function depends on the same slug, so we have to remember which slug
    // each evidence ended up with.
    let mut used_slugs: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (process_id, process_name, _) in &processes {
        let mut evidence = collect_full_evidence(graph, process_id, repo_path);
        // Equal-size components originate in a hash map. Stabilize their display order.
        evidence.components.sort_by(|a, b| {
            b.step_count
                .cmp(&a.step_count)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.file_path.cmp(&b.file_path))
        });
        for component in &mut evidence.components {
            component.dependencies.sort();
        }
        evidence.entities.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        evidence.global_rag_evidence.sort_by(|a, b| a.id.cmp(&b.id));

        // Enrich with FTS RAG evidence
        if let Some(extra_rag) = fts_rag_evidence.get(process_id.as_str()) {
            for rag_ev in extra_rag {
                // Deduplicate: skip if already present via Mentions edges
                if !evidence
                    .global_rag_evidence
                    .iter()
                    .any(|e| e.id == rag_ev.id)
                {
                    evidence.global_rag_evidence.push(rag_ev.clone());
                }
            }
        }

        let base_slug = sanitize_filename(process_name);
        let mut slug = base_slug.clone();
        let mut n = 2u32;
        while !used_slugs.insert(slug.clone()) {
            slug = format!("{}-{}", base_slug, n);
            n += 1;
        }
        let filename = format!("processes/process-{}.md", slug);
        let filepath = docs_dir.join(&filename);

        let content = render_process_page(&evidence, &trace_params, measures_tracing);
        std::fs::write(&filepath, &content)?;

        page_entries.push((
            format!("process-{}", slug),
            trf!("Processus : {}", "Process: {}", process_name),
            filename,
        ));
        all_evidence.push((slug, evidence));
    }

    // Generate overview page (pass the disambiguated slugs alongside each
    // evidence so the overview links resolve to the same files written above)
    let overview_content = render_process_overview(&all_evidence, measures_tracing);
    std::fs::write(docs_dir.join("process-overview.md"), &overview_content)?;
    page_entries.insert(
        0,
        (
            "process-overview".to_string(),
            tr("Vue des processus", "Process overview").to_string(),
            "process-overview.md".to_string(),
        ),
    );

    println!(
        "{} Generated {} process documentation pages",
        "OK".green(),
        page_entries.len()
    );

    let index_path = docs_dir.join("_index.json");
    if index_path.exists() {
        let mut index: serde_json::Value = serde_json::from_slice(&std::fs::read(&index_path)?)?;
        if let Some(pages) = index.get_mut("pages").and_then(|p| p.as_array_mut()) {
            pages.retain(|p| p["id"] != "processes");
            let children = page_entries
                .iter()
                .map(|(id, title, path)| serde_json::json!({"id":id,"title":title,"path":path}))
                .collect::<Vec<_>>();
            pages.push(serde_json::json!({"id":"processes","title":tr("Processus observés", "Observed processes"),"children":children}));
        }
        std::fs::write(index_path, serde_json::to_vec_pretty(&index)?)?;
    }
    Ok(page_entries)
}

// ─── Raw trace loading (Axe 1) ─────────────────────────────────────────

/// Load all trace files from a directory and extract parameters per method.
/// Returns method_name → Vec<TraceParam>.
fn load_all_trace_params(
    traces_dir: &Path,
    graph: &KnowledgeGraph,
) -> HashMap<String, Vec<TraceParam>> {
    let mut result: HashMap<String, Vec<TraceParam>> = HashMap::new();
    let name_index = trace::build_name_index(graph);

    let entries = match std::fs::read_dir(traces_dir) {
        Ok(e) => e,
        Err(_) => return result,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "json" | "ndjson" | "log" | "txt") {
            continue;
        }

        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => continue,
        };

        let steps = match trace::parse_trace(&content) {
            Ok(s) => s,
            Err(_) => continue,
        };

        for step in &steps {
            let method_name = step
                .get("method")
                .or(step.get("name"))
                .and_then(|v| v.as_str());

            if let Some(full_name) = method_name {
                // Try to resolve to a graph node
                if let Some(_node_id) = trace::resolve_method_node(graph, &name_index, full_name) {
                    let parts: Vec<&str> = full_name.split('.').collect();
                    let short_name = parts.last().copied().unwrap_or(full_name);

                    // Extract params from trace step
                    if let Some(params) = step.get("params").and_then(|v| v.as_object()) {
                        let trace_params: Vec<TraceParam> = params
                            .iter()
                            .map(|(k, v)| TraceParam {
                                name: k.clone(),
                                value: match v {
                                    Value::String(s) => s.clone(),
                                    other => other.to_string(),
                                },
                                param_type: None,
                            })
                            .collect();

                        if !trace_params.is_empty() {
                            result
                                .entry(short_name.to_string())
                                .or_default()
                                .extend(trace_params);
                        }
                    }
                }
            }
        }
    }

    if !result.is_empty() {
        println!("  Loaded trace parameters for {} methods", result.len());
    }

    result
}

// ─── FTS RAG search (Axe 2) ────────────────────────────────────────────

/// Search for relevant DocChunk nodes using FTS, keyed by process_id.
fn search_rag_chunks_for_processes(
    graph: &KnowledgeGraph,
    processes: &[(String, String, Option<u32>)],
) -> HashMap<String, Vec<Evidence>> {
    let mut result: HashMap<String, Vec<Evidence>> = HashMap::new();

    for (process_id, process_name, _) in processes {
        // Build search query from process name + collect step class names
        let steps = process_doc::collect_process_steps(graph, process_id);
        let mut query_parts: Vec<&str> = vec![process_name.as_str()];
        for step in &steps {
            if let Some(class) = &step.class_name {
                if !query_parts.contains(&class.as_str()) {
                    query_parts.push(class.as_str());
                }
            }
        }
        let query = query_parts.join(" ");

        // Search DocChunk nodes by content matching
        let mut matches = Vec::new();
        let query_lower = query.to_lowercase();
        let query_terms: Vec<&str> = query_lower.split_whitespace().collect();

        for node in graph.iter_nodes() {
            if node.label != NodeLabel::DocChunk {
                continue;
            }
            if let Some(content) = &node.properties.content {
                let content_lower = content.to_lowercase();
                let match_count = query_terms
                    .iter()
                    .filter(|term| content_lower.contains(*term))
                    .count();

                if match_count >= 2 || (query_terms.len() == 1 && match_count == 1) {
                    let score = match_count as f64 / query_terms.len() as f64;
                    matches.push((node, score));
                }
            }
        }

        // Sort by score desc, take top 3
        matches.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let evidence: Vec<Evidence> = matches
            .into_iter()
            .take(3)
            .map(|(node, score)| Evidence {
                id: format!("RAG:{}", node.id),
                source: EvidenceSource::Rag,
                content: node.properties.content.clone().unwrap_or_default(),
                file_path: node.properties.file_path.clone(),
                start_line: None,
                end_line: None,
                confidence: (score * 0.7).min(0.8),
                staleness_warning: true,
            })
            .collect();

        if !evidence.is_empty() {
            result.insert(process_id.clone(), evidence);
        }
    }

    result
}

// ─── Page rendering (Axes 3+4) ─────────────────────────────────────────

/// "Intra-module" / "Cross-module" label of a process type.
fn process_type_label(process_type: Option<ProcessType>) -> &'static str {
    match process_type {
        Some(ProcessType::IntraCommunity) => tr("Intra-module", "Intra-module"),
        Some(ProcessType::CrossCommunity) => tr("Inter-modules", "Cross-module"),
        None => tr("Inconnu", "Unknown"),
    }
}

/// Trace coverage reading, as in the glossary: low / medium / high.
fn trace_assessment(coverage_pct: f64) -> &'static str {
    if coverage_pct >= 80.0 {
        tr("Élevée", "High")
    } else if coverage_pct >= 40.0 {
        tr("Moyenne", "Medium")
    } else {
        tr("Faible", "Low")
    }
}

/// Participant shown for a step that has no enclosing class.
const NO_CLASS_PARTICIPANT: &str = "System";

/// Mermaid sequence diagram of the process steps. Same structure as
/// `code_explorer_core::process_doc::generate_sequence_diagram`, whose labels
/// ("System", "Traced (N calls)", "No steps detected") are English only.
fn sequence_diagram(steps: &[ProcessStep]) -> String {
    let system_label = tr("Système", "System");
    if steps.is_empty() {
        return format!(
            "sequenceDiagram\n    participant {} as {}\n    Note over {}: {}",
            NO_CLASS_PARTICIPANT,
            system_label,
            NO_CLASS_PARTICIPANT,
            tr("Aucune étape détectée", "No steps detected")
        );
    }

    let mut lines = vec![String::from("sequenceDiagram")];

    // Declare participants in order of first appearance
    let mut seen_participants: Vec<&str> = Vec::new();
    for step in steps {
        let participant = step.class_name.as_deref().unwrap_or(NO_CLASS_PARTICIPANT);
        if !seen_participants.contains(&participant) {
            seen_participants.push(participant);
            let label = if step.class_name.is_some() {
                escape_mermaid_label(participant)
            } else {
                system_label.to_string()
            };
            lines.push(format!(
                "    participant {} as {}",
                sanitize_mermaid_id(participant),
                label
            ));
        }
    }

    // Arrows between consecutive steps
    for window in steps.windows(2) {
        let from = window[0]
            .class_name
            .as_deref()
            .unwrap_or(NO_CLASS_PARTICIPANT);
        let to = window[1]
            .class_name
            .as_deref()
            .unwrap_or(NO_CLASS_PARTICIPANT);
        let label = escape_mermaid_label(&window[1].name);
        let separator = if from == to { ":  " } else { ": " };
        lines.push(format!(
            "    {}->>{}{}{}()",
            sanitize_mermaid_id(from),
            sanitize_mermaid_id(to),
            separator,
            label
        ));

        if window[1].is_traced {
            lines.push(format!(
                "    Note right of {}: {}",
                sanitize_mermaid_id(to),
                trf!(
                    "Tracé ({} appels)",
                    "Traced ({} calls)",
                    window[1].trace_call_count
                )
            ));
        }
    }

    // A single step calls itself
    if let [step] = steps {
        let participant =
            sanitize_mermaid_id(step.class_name.as_deref().unwrap_or(NO_CLASS_PARTICIPANT));
        lines.push(format!(
            "    {}->>{}:  {}()",
            participant,
            participant,
            escape_mermaid_label(&step.name)
        ));
    }

    lines.join("\n")
}

/// Mermaid component diagram. Same structure as
/// `code_explorer_core::process_doc::generate_component_diagram`, with the
/// node type in the document language instead of `NodeLabel::as_str()`.
fn component_diagram(components: &[ComponentInfo]) -> String {
    if components.is_empty() {
        return format!(
            "graph LR\n    NoComponents[\"{}\"]",
            tr("Aucun composant détecté", "No components detected")
        );
    }

    let mut lines = vec![String::from("graph LR")];

    for comp in components {
        let label = format!(
            "{}\\n({})",
            escape_mermaid_label(&comp.name),
            node_label_display(&comp.label)
        );
        lines.push(format!(
            "    {}[\"{}\" ]",
            sanitize_mermaid_id(&comp.name),
            label
        ));
    }

    // Dependency edges
    let comp_names: std::collections::HashSet<&str> =
        components.iter().map(|c| c.name.as_str()).collect();
    for comp in components {
        for dep in &comp.dependencies {
            if comp_names.contains(dep.as_str()) {
                lines.push(format!(
                    "    {} --> {}",
                    sanitize_mermaid_id(&comp.name),
                    sanitize_mermaid_id(dep)
                ));
            }
        }
    }

    lines.join("\n")
}

fn render_process_page(
    ev: &ProcessEvidence,
    trace_params: &HashMap<String, Vec<TraceParam>>,
    measures_tracing: bool,
) -> String {
    let mut md = String::with_capacity(8192);

    // Header
    md.push_str(&trf!(
        "# Processus : {}\n\n",
        "# Process: {}\n\n",
        ev.process_name
    ));

    // Source files
    let mut files: Vec<&str> = ev.steps.iter().map(|s| s.file_path.as_str()).collect();
    files.sort();
    files.dedup();
    if !files.is_empty() {
        md.push_str(&format!(
            "<details>\n<summary>{}</summary>\n\n",
            tr("Fichiers source pertinents", "Relevant source files")
        ));
        for f in &files {
            md.push_str(&format!("- `{}`\n", f));
        }
        md.push_str("\n</details>\n\n");
    }

    // Properties table
    let process_type = process_type_label(ev.process_type);
    let assessment = trace_assessment(ev.trace_coverage_pct);

    md.push_str(tr("| Propriété | Valeur |\n", "| Property | Value |\n"));
    md.push_str("|-----------|--------|\n");
    md.push_str(&format!("| Type | {} |\n", process_type));
    md.push_str(&trf!(
        "| Étapes | {} |\n",
        "| Steps | {} |\n",
        ev.steps.len()
    ));
    if let Some(entry) = &ev.entry_point_name {
        let file = ev.entry_point_file.as_deref().unwrap_or("");
        md.push_str(&trf!(
            "| Point d'entrée | `{}` dans `{}` |\n",
            "| Entry point | `{}` in `{}` |\n",
            entry,
            file
        ));
    }
    if let Some(term) = &ev.terminal_name {
        md.push_str(&trf!(
            "| Étape finale | `{}` |\n",
            "| Final step | `{}` |\n",
            term
        ));
    }
    if measures_tracing {
        md.push_str(&trf!(
            "| Couverture de trace | {:.0}% ({}/{} étapes) — {} |\n",
            "| Trace coverage | {:.0}% ({}/{} steps) — {} |\n",
            ev.trace_coverage_pct,
            ev.steps.iter().filter(|s| s.is_traced).count(),
            ev.steps.len(),
            assessment
        ));
    }
    if !ev.communities.is_empty() {
        let communities: Vec<String> = ev
            .communities
            .iter()
            .map(|c| community_display(c))
            .collect();
        md.push_str(&trf!(
            "| Communautés | {} |\n",
            "| Communities | {} |\n",
            communities.join(", ")
        ));
    }
    md.push('\n');

    // Process Flow
    md.push_str(tr("## Flux d'exécution\n\n", "## Execution flow\n\n"));

    let seq_diagram = sequence_diagram(&ev.steps);
    md.push_str("```mermaid\n");
    md.push_str(&seq_diagram);
    md.push_str("\n```\n\n");

    // Step-by-step table
    md.push_str(tr(
        "### Déroulé étape par étape\n\n",
        "### Step-by-step walkthrough\n\n",
    ));
    if measures_tracing {
        md.push_str(tr(
            "| Étape | Méthode | Classe | Fichier | Tracé |\n",
            "| Step | Method | Class | File | Traced |\n",
        ));
        md.push_str("|-------|---------|--------|---------|-------|\n");
    } else {
        md.push_str(tr(
            "| Étape | Méthode | Classe | Fichier |\n",
            "| Step | Method | Class | File |\n",
        ));
        md.push_str("|-------|---------|--------|---------|\n");
    }
    for step in &ev.steps {
        let class = step.class_name.as_deref().unwrap_or("-");
        md.push_str(&format!(
            "| {} | `{}` | {} | `{}:L{}` |",
            step.step_number,
            step.name,
            class,
            step.file_path,
            step.start_line.unwrap_or(0),
        ));
        if measures_tracing {
            md.push_str(if step.is_traced {
                tr(" Oui |", " Yes |")
            } else {
                tr(" Non |", " No |")
            });
        }
        md.push('\n');
    }
    md.push('\n');

    // Detailed step evidence
    for (i, step) in ev.steps.iter().enumerate() {
        md.push_str(&trf!(
            "#### Étape {} : `{}`\n\n",
            "#### Step {}: `{}`\n\n",
            step.step_number,
            step.name
        ));

        if let Some(class) = &step.class_name {
            md.push_str(&trf!(
                "**Composant** : {} ({})\n\n",
                "**Component**: {} ({})\n\n",
                class,
                node_label_display(&step.label)
            ));
        }

        // Code evidence (highest priority)
        if let Some(step_ev) = ev.step_evidence.get(i) {
            for evidence in step_ev.iter().filter(|e| e.source == EvidenceSource::Code) {
                let lang = step
                    .language
                    .map(|l| l.as_str().to_lowercase())
                    .unwrap_or_else(|| detect_lang_from_path(&step.file_path));
                md.push_str(&trf!(
                    "**Code source** `[{}]`\n\n",
                    "**Source code** `[{}]`\n\n",
                    evidence.id
                ));
                md.push_str(&format!("```{}\n{}\n```\n\n", lang, evidence.content));
            }

            // Trace evidence from graph. The core writes its sentence in
            // English, so it is rebuilt here from the step itself.
            for evidence in step_ev.iter().filter(|e| e.source == EvidenceSource::Trace) {
                md.push_str(&trf!(
                    "**Données d'exécution** `[{}]`\n\n",
                    "**Runtime data** `[{}]`\n\n",
                    evidence.id
                ));
                md.push_str(&trf!(
                    "La méthode `{}` est instrumentée pour le traçage. Nombre d'appels : {}.\n\n",
                    "Method `{}` is instrumented with tracing. Call count: {}.\n\n",
                    step.name,
                    step.trace_call_count
                ));
            }
        }

        // Axe 4: Raw trace parameters (from --traces-dir)
        if let Some(params) = trace_params.get(&step.name) {
            if !params.is_empty() {
                md.push_str(&trf!(
                    "**Paramètres d'exécution** `[TRACE:step_{}]`\n\n",
                    "**Runtime parameters** `[TRACE:step_{}]`\n\n",
                    step.step_number
                ));
                md.push_str(tr("| Paramètre | Valeur |\n", "| Parameter | Value |\n"));
                md.push_str("|-----------|--------|\n");
                // Deduplicate params by name, keep first occurrence
                let mut seen = std::collections::HashSet::new();
                for param in params {
                    if seen.insert(&param.name) {
                        // Use char-based truncation rather than byte slicing
                        // — `param.value` may contain multi-byte UTF-8
                        // (accents, emoji, CJK) and `&param.value[..80]`
                        // would panic if the 80th byte falls inside a code
                        // point.
                        let display_val = if param.value.chars().count() > 80 {
                            let truncated: String = param.value.chars().take(80).collect();
                            format!("{}...", truncated)
                        } else {
                            param.value.clone()
                        };
                        md.push_str(&format!("| `{}` | {} |\n", param.name, display_val));
                    }
                }
                // Check for return_value
                if let Some(ret) = params.iter().find(|p| p.name == "return_value") {
                    md.push_str(&trf!(
                        "\n**Valeur de retour** : `{}`\n",
                        "\n**Return value**: `{}`\n",
                        ret.value
                    ));
                }
                md.push('\n');
            }
        }

        // RAG evidence (show at first step + any step that has specific RAG)
        if i == 0 && !ev.global_rag_evidence.is_empty() {
            md.push_str("> [!NOTE]\n");
            md.push_str(tr(
                "> Ces informations viennent d'une documentation externe et peuvent ne pas refléter le code actuel.\n\n",
                "> This information comes from external documentation and may not reflect the current code.\n\n",
            ));
            for evidence in ev.global_rag_evidence.iter().take(3) {
                // Char-based truncation: `evidence.content` is RAG text
                // pulled from arbitrary documentation and may contain
                // multi-byte UTF-8. Slicing by byte index would panic on
                // non-ASCII boundaries.
                let content = if evidence.content.chars().count() > 500 {
                    let truncated: String = evidence.content.chars().take(500).collect();
                    format!("{}...", truncated)
                } else {
                    evidence.content.clone()
                };
                md.push_str(&format!("{} `[{}]`\n\n", content, evidence.id));
            }
        }
    }

    // Data Flow
    if !ev.entities.is_empty() {
        md.push_str(tr("## Flux de données\n\n", "## Data flow\n\n"));

        let reads: Vec<_> = ev
            .entities
            .iter()
            .filter(|e| {
                matches!(
                    e.access_type,
                    process_doc::EntityAccessType::Read | process_doc::EntityAccessType::ReadWrite
                )
            })
            .collect();
        let writes: Vec<_> = ev
            .entities
            .iter()
            .filter(|e| {
                matches!(
                    e.access_type,
                    process_doc::EntityAccessType::Write | process_doc::EntityAccessType::ReadWrite
                )
            })
            .collect();

        for (entities, title) in [
            (reads, tr("### Entités lues\n\n", "### Entities read\n\n")),
            (
                writes,
                tr(
                    "### Entités écrites et effets de bord\n\n",
                    "### Entities written and side effects\n\n",
                ),
            ),
        ] {
            if entities.is_empty() {
                continue;
            }
            md.push_str(title);
            md.push_str(tr(
                "| Entité | Table | Étape |\n",
                "| Entity | Table | Step |\n",
            ));
            md.push_str("|--------|-------|-------|\n");
            for entity in entities {
                let table = entity.db_table_name.as_deref().unwrap_or("-");
                let step = entity
                    .accessed_by_step
                    .map(|s| trf!("Étape {}", "Step {}", s))
                    .unwrap_or_else(|| "-".to_string());
                md.push_str(&format!("| {} | {} | {} |\n", entity.name, table, step));
            }
            md.push('\n');
        }
    }

    // Component Architecture
    if !ev.components.is_empty() {
        md.push_str(tr(
            "## Architecture des composants\n\n",
            "## Component architecture\n\n",
        ));

        let comp_diagram = component_diagram(&ev.components);
        md.push_str("```mermaid\n");
        md.push_str(&comp_diagram);
        md.push_str("\n```\n\n");

        md.push_str(tr(
            "| Composant | Type | Fichier | Étapes |\n",
            "| Component | Type | File | Steps |\n",
        ));
        md.push_str("|-----------|------|---------|--------|\n");
        for comp in &ev.components {
            md.push_str(&format!(
                "| {} | {} | `{}` | {} |\n",
                comp.name,
                node_label_display(&comp.label),
                comp.file_path,
                comp.step_count
            ));
        }
        md.push('\n');
    }

    // Quality Metrics
    md.push_str(tr("## Qualité du flux\n\n", "## Flow quality\n\n"));
    md.push_str(tr(
        "| Indicateur | Valeur | Lecture |\n",
        "| Signal | Value | Assessment |\n",
    ));
    md.push_str("|------------|--------|---------|\n");
    if measures_tracing {
        md.push_str(&trf!(
            "| Couverture de trace | {:.0}% | {} |\n",
            "| Trace coverage | {:.0}% | {} |\n",
            ev.trace_coverage_pct,
            assessment
        ));
    }
    md.push_str(&trf!(
        "| Code mort potentiel | {} | {} |\n",
        "| Potential dead code | {} | {} |\n",
        count_noun(
            ev.dead_code_candidates.len(),
            "méthode",
            "méthodes",
            "method",
            "methods"
        ),
        if ev.dead_code_candidates.is_empty() {
            tr("Rien à signaler", "Nothing to report")
        } else {
            tr("À vérifier", "To review")
        }
    ));
    md.push_str(&trf!(
        "| Type de processus | {} | |\n",
        "| Process type | {} | |\n",
        process_type
    ));
    md.push('\n');

    // References
    md.push_str(tr("## Références\n\n", "## References\n\n"));

    md.push_str(tr("### Fichiers source\n\n", "### Source files\n\n"));
    md.push_str(tr(
        "| Fichier | Lignes | Composant |\n",
        "| File | Lines | Component |\n",
    ));
    md.push_str("|---------|--------|-----------|\n");
    for step in &ev.steps {
        let class = step.class_name.as_deref().unwrap_or("-");
        let lines = match (step.start_line, step.end_line) {
            (Some(s), Some(e)) => format!("{}-{}", s, e),
            _ => "-".to_string(),
        };
        md.push_str(&format!(
            "| `{}` | {} | {} |\n",
            step.file_path, lines, class
        ));
    }
    md.push('\n');

    if !ev.global_rag_evidence.is_empty() {
        md.push_str(tr(
            "### Documentation liée\n\n",
            "### Related documentation\n\n",
        ));
        md.push_str("> [!NOTE]\n");
        md.push_str(tr(
            "> La documentation externe peut ne pas refléter le code actuel.\n\n",
            "> External documentation may not reflect the current code.\n\n",
        ));
        md.push_str("| Document | Source |\n");
        md.push_str("|----------|--------|\n");
        for rag in &ev.global_rag_evidence {
            let title = rag
                .content
                .lines()
                .next()
                .unwrap_or(tr("Sans titre", "Untitled"))
                .chars()
                .take(60)
                .collect::<String>();
            md.push_str(&format!("| {} | `[{}]` |\n", title, rag.id));
        }
        md.push('\n');
    }

    md
}

fn render_process_overview(
    all_evidence: &[(String, ProcessEvidence)],
    measures_tracing: bool,
) -> String {
    let mut md = String::with_capacity(4096);

    md.push_str(tr("# Vue des processus\n\n", "# Process overview\n\n"));

    let total = all_evidence.len();
    let fully_traced = all_evidence
        .iter()
        .filter(|(_, e)| e.trace_coverage_pct >= 100.0)
        .count();
    let partially_traced = all_evidence
        .iter()
        .filter(|(_, e)| e.trace_coverage_pct > 0.0 && e.trace_coverage_pct < 100.0)
        .count();
    let untraced = total - fully_traced - partially_traced;

    md.push_str(&if total == 1 {
        tr(
            "> Cette section documente le flux d'exécution détecté dans la base de code.\n\n",
            "> This section documents the execution flow detected in the codebase.\n\n",
        )
        .to_string()
    } else {
        trf!(
            "> Cette section documente les {} flux d'exécution détectés dans la base de code.\n\n",
            "> This section documents the {} execution flows detected in the codebase.\n\n",
            total
        )
    });

    if measures_tracing {
        md.push_str(tr(
            "| # | Processus | Étapes | Type | Point d'entrée | Couverture de trace |\n",
            "| # | Process | Steps | Type | Entry point | Trace coverage |\n",
        ));
        md.push_str("|---|-----------|--------|------|----------------|------------------|\n");
    } else {
        md.push_str(tr(
            "| # | Processus | Étapes | Type | Point d'entrée |\n",
            "| # | Process | Steps | Type | Entry point |\n",
        ));
        md.push_str("|---|-----------|--------|------|----------------|\n");
    }
    for (i, (slug, ev)) in all_evidence.iter().enumerate() {
        let ptype = match ev.process_type {
            Some(_) => process_type_label(ev.process_type),
            None => "-",
        };
        let entry = ev.entry_point_name.as_deref().unwrap_or("-");
        md.push_str(&format!(
            "| {} | [{}](./processes/process-{}.md) | {} | {} | `{}` |",
            i + 1,
            ev.process_name,
            slug,
            ev.steps.len(),
            ptype,
            entry,
        ));
        if measures_tracing {
            md.push_str(&format!(" {:.0}% |", ev.trace_coverage_pct));
        }
        md.push('\n');
    }
    md.push('\n');

    if !measures_tracing {
        return md;
    }

    md.push_str(tr(
        "## Synthèse de la traçabilité\n\n",
        "## Traceability summary\n\n",
    ));
    md.push_str(tr("| Indicateur | Valeur |\n", "| Signal | Value |\n"));
    md.push_str("|------------|--------|\n");
    md.push_str(&trf!(
        "| Total des processus | {} |\n",
        "| Total processes | {} |\n",
        total
    ));
    md.push_str(&trf!(
        "| Entièrement tracés (100 %) | {} |\n",
        "| Fully traced (100%) | {} |\n",
        fully_traced
    ));
    md.push_str(&trf!(
        "| Partiellement tracés | {} |\n",
        "| Partially traced | {} |\n",
        partially_traced
    ));
    md.push_str(&trf!(
        "| Non tracés | {} |\n",
        "| Not traced | {} |\n",
        untraced
    ));
    md.push('\n');
    md
}

fn detect_lang_from_path(path: &str) -> String {
    if path.ends_with(".cs") {
        "csharp".to_string()
    } else if path.ends_with(".ts") || path.ends_with(".tsx") {
        "typescript".to_string()
    } else if path.ends_with(".js") || path.ends_with(".jsx") {
        "javascript".to_string()
    } else if path.ends_with(".rs") {
        "rust".to_string()
    } else if path.ends_with(".rt") {
        "rattle".to_string()
    } else if path.ends_with(".py") {
        "python".to_string()
    } else if path.ends_with(".java") {
        "java".to_string()
    }
    // Kotlin had previously been bucketed under "java" — render-time
    // syntax highlighters then mis-coloured every Kotlin snippet (e.g.
    // `fun`, `val`, `data class` keywords) as Java identifiers in the
    // generated process docs.
    else if path.ends_with(".kt") || path.ends_with(".kts") {
        "kotlin".to_string()
    } else if path.ends_with(".go") {
        "go".to_string()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence(process_name: &str, process_type: ProcessType, coverage: f64) -> ProcessEvidence {
        ProcessEvidence {
            process_id: process_name.to_string(),
            process_name: process_name.to_string(),
            process_type: Some(process_type),
            entry_point_name: Some("start".to_string()),
            entry_point_file: Some("src/lib.rs".to_string()),
            terminal_name: Some("finish".to_string()),
            communities: Vec::new(),
            steps: Vec::new(),
            step_evidence: Vec::new(),
            global_rag_evidence: Vec::new(),
            entities: Vec::new(),
            components: Vec::new(),
            trace_coverage_pct: coverage,
            dead_code_candidates: Vec::new(),
        }
    }

    /// On NexusFile every process page said "Couverture trace 0% — Faible"
    /// and every step "Tracé : Non", although the project has no tracing
    /// convention to measure.
    #[test]
    fn process_pages_measure_tracing_only_when_the_code_is_traced() {
        let root = std::env::temp_dir().join(format!(
            "code-explorer-process-trace-{}",
            uuid::Uuid::new_v4()
        ));
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).expect("docs dir");
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "Process:p".to_string(),
            label: NodeLabel::Process,
            properties: NodeProperties {
                name: "Open -> Load".to_string(),
                step_count: Some(3),
                ..Default::default()
            },
        });
        for (i, name) in ["Open", "Refresh", "Load"].iter().enumerate() {
            let id = format!("Method:src/Panel.cs:{name}");
            graph.add_node(GraphNode {
                id: id.clone(),
                label: NodeLabel::Method,
                properties: NodeProperties {
                    name: name.to_string(),
                    file_path: "src/Panel.cs".to_string(),
                    ..Default::default()
                },
            });
            graph.add_relationship(GraphRelationship {
                id: format!("step_{i}"),
                source_id: id,
                target_id: "Process:p".to_string(),
                rel_type: RelationshipType::StepInProcess,
                confidence: 1.0,
                reason: String::new(),
                step: Some(i as u32 + 1),
            });
        }

        generate_process_docs(&graph, &root, &docs, None).expect("process docs");

        let overview = std::fs::read_to_string(docs.join("process-overview.md")).expect("overview");
        let page = std::fs::read_dir(docs.join("processes"))
            .expect("processes dir")
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).expect("page"))
            .next()
            .expect("one process page");
        for (name, text) in [("process-overview.md", &overview), ("process page", &page)] {
            for judged in ["Couverture trace", "Tracé", "Traçabilité", "tracés"] {
                assert!(
                    !text.contains(judged),
                    "{name} judges tracing (`{judged}`) of untraced code:\n{text}"
                );
            }
        }

        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn process_overview_hides_internal_markers_and_uses_french_labels() {
        let overview = render_process_overview(
            &[
                (
                    "alpha".to_string(),
                    evidence("alpha", ProcessType::CrossCommunity, 0.0),
                ),
                (
                    "beta".to_string(),
                    evidence("beta", ProcessType::IntraCommunity, 100.0),
                ),
            ],
            true,
        );

        assert!(!overview.contains("GNX:"));
        assert!(!overview.contains("Business Processes"));
        assert!(!overview.contains("Trace Coverage Summary"));
        assert!(!overview.contains("Entry Point"));
        assert!(overview.contains("# Vue des processus"));
        assert!(overview.contains("Point d'entrée"));
        assert!(overview.contains("Inter-modules"));
        assert!(overview.contains("Synthèse de la traçabilité"));
    }

    #[test]
    fn process_detail_hides_internal_markers_and_uses_french_labels() {
        let mut ev = evidence("start -> finish", ProcessType::CrossCommunity, 0.0);
        ev.steps = vec![ProcessStep {
            step_number: 1,
            node_id: "N1".to_string(),
            name: "start".to_string(),
            class_name: Some("Runner".to_string()),
            file_path: "src/lib.rs".to_string(),
            start_line: Some(10),
            end_line: Some(12),
            return_type: None,
            parameter_count: None,
            is_traced: false,
            trace_call_count: 0,
            label: NodeLabel::Function,
            language: None,
        }];
        ev.step_evidence = vec![vec![Evidence {
            id: "CODE:Function:src/lib.rs:start".to_string(),
            source: EvidenceSource::Code,
            content: "fn start() {}".to_string(),
            file_path: "src/lib.rs".to_string(),
            start_line: Some(10),
            end_line: Some(12),
            confidence: 1.0,
            staleness_warning: false,
        }]];

        let page = render_process_page(&ev, &HashMap::new(), true);

        assert!(!page.contains("GNX:"));
        assert!(!page.contains("# Process:"));
        assert!(!page.contains("| Property | Value |"));
        assert!(!page.contains("Process Flow"));
        assert!(!page.contains("Step-by-Step Breakdown"));
        assert!(!page.contains("Source Code"));
        assert!(!page.contains("Quality Metrics"));
        assert!(!page.contains("References"));
        assert!(!page.contains("Trace Coverage"));
        assert!(page.contains("# Processus : start -> finish"));
        assert!(page.contains("| Propriété | Valeur |"));
        assert!(page.contains("## Flux d'exécution"));
        assert!(page.contains("### Déroulé étape par étape"));
        assert!(page.contains("**Code source**"));
        assert!(page.contains("## Qualité du flux"));
        assert!(page.contains("## Références"));
        assert!(page.contains("| Couverture de trace | 0% | Faible |"));
        assert!(page.contains("**Composant** : Runner (Fonction)"));
    }

    fn step(number: u32, name: &str, class: Option<&str>, traced: bool) -> ProcessStep {
        ProcessStep {
            step_number: number,
            node_id: format!("Method:{name}"),
            name: name.to_string(),
            class_name: class.map(str::to_string),
            file_path: "src/Orders.cs".to_string(),
            start_line: Some(number * 10),
            end_line: Some(number * 10 + 5),
            return_type: None,
            parameter_count: None,
            is_traced: traced,
            trace_call_count: if traced { 7 } else { 0 },
            label: NodeLabel::Method,
            language: None,
        }
    }

    fn rich_evidence() -> ProcessEvidence {
        let mut ev = evidence("Place -> Save", ProcessType::CrossCommunity, 50.0);
        ev.communities = vec![
            "Community:community_0".to_string(),
            "Community:community_4".to_string(),
        ];
        ev.steps = vec![
            step(1, "Place", Some("OrderService"), false),
            step(2, "Save", Some("OrderStore"), true),
            step(3, "Log", None, false),
        ];
        ev.step_evidence = vec![
            Vec::new(),
            vec![Evidence {
                id: "TRACE:step_2".to_string(),
                source: EvidenceSource::Trace,
                content: "Method `Save` is instrumented with tracing.".to_string(),
                file_path: "src/Orders.cs".to_string(),
                start_line: Some(20),
                end_line: Some(25),
                confidence: 0.9,
                staleness_warning: false,
            }],
            Vec::new(),
        ];
        ev.components = vec![ComponentInfo {
            node_id: "Class:OrderService".to_string(),
            name: "OrderService".to_string(),
            label: NodeLabel::Class,
            file_path: "src/Orders.cs".to_string(),
            step_count: 1,
            dependencies: Vec::new(),
        }];
        ev.entities = vec![process_doc::EntityInfo {
            node_id: "DbEntity:Order".to_string(),
            name: "Order".to_string(),
            db_table_name: None,
            access_type: process_doc::EntityAccessType::Write,
            accessed_by_step: Some(2),
        }];
        ev.dead_code_candidates = vec!["Log".to_string()];
        ev
    }

    #[test]
    fn process_page_shows_readable_communities_and_localized_node_types_in_french() {
        let page = render_process_page(&rich_evidence(), &HashMap::new(), true);
        assert!(page.contains("| Communautés | Communauté 0, Communauté 4 |"));
        assert!(!page.contains("Community:"));
        assert!(page.contains("**Composant** : OrderService (Méthode)"));
        assert!(page.contains("\"OrderService\\n(Classe)\" ]"));
        assert!(page.contains("| OrderService | Classe |"));
        assert!(page.contains("participant System as Système"));
        assert!(page.contains("Note right of OrderStore: Tracé (7 appels)"));
        assert!(page
            .contains("La méthode `Save` est instrumentée pour le traçage. Nombre d'appels : 7."));
        assert!(page.contains("| Code mort potentiel | 1 méthode | À vérifier |"));
        assert!(page.contains("| Order | - | Étape 2 |"));
    }

    #[test]
    fn process_pages_are_entirely_english_with_lang_en() {
        let _en = crate::commands::doc_lang::set(crate::commands::doc_lang::DocLang::En);
        let page = render_process_page(&rich_evidence(), &HashMap::new(), true);
        for expected in [
            "# Process: Place -> Save",
            "<summary>Relevant source files</summary>",
            "| Property | Value |",
            "| Type | Cross-module |",
            "| Steps | 3 |",
            "| Entry point | `start` in `src/lib.rs` |",
            "| Trace coverage | 50% (1/3 steps) — Medium |",
            "| Communities | Community 0, Community 4 |",
            "## Execution flow",
            "participant System as System",
            "Note right of OrderStore: Traced (7 calls)",
            "| Step | Method | Class | File | Traced |",
            "#### Step 1: `Place`",
            "**Component**: OrderService (Method)",
            "**Runtime data** `[TRACE:step_2]`",
            "Method `Save` is instrumented with tracing. Call count: 7.",
            "## Data flow",
            "### Entities written and side effects",
            "| Order | - | Step 2 |",
            "## Component architecture",
            "\"OrderService\\n(Class)\" ]",
            "| OrderService | Class |",
            "## Flow quality",
            "| Potential dead code | 1 method | To review |",
            "| Process type | Cross-module | |",
            "## References",
            "### Source files",
        ] {
            assert!(page.contains(expected), "missing {expected:?} in:\n{page}");
        }
        let overview = render_process_overview(&[("place".to_string(), rich_evidence())], true);
        for expected in [
            "# Process overview",
            "> This section documents the execution flow detected in the codebase.",
            "| # | Process | Steps | Type | Entry point | Trace coverage |",
            "## Traceability summary",
            "| Total processes | 1 |",
        ] {
            assert!(
                overview.contains(expected),
                "missing {expected:?} in:\n{overview}"
            );
        }
        for text in [&page, &overview] {
            for french in [
                "Étape",
                "Processus",
                "Fichier",
                "Composant",
                "Communauté",
                "Méthode",
                "Classe",
                "Couverture",
                "Système",
                "Tracé",
                "Oui",
                "Non ",
                "dans",
                "Valeur",
            ] {
                assert!(!text.contains(french), "French {french:?} in:\n{text}");
            }
        }
    }
}
