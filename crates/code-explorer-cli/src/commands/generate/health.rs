//! Project health dashboard generator.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use colored::Colorize;

use code_explorer_core::graph::types::*;
use code_explorer_core::graph::KnowledgeGraph;

use super::utils::*;
use crate::commands::doc_lang::tr;
use crate::trf;

pub(super) fn generate_project_health(docs_dir: &Path, graph: &KnowledgeGraph) -> Result<()> {
    let out_path = docs_dir.join("project-health.md");
    let mut f = std::fs::File::create(&out_path)?;

    let label_counts = count_nodes_by_label(graph);
    let node_count = graph.iter_nodes().count();
    let edge_count = graph.iter_relationships().count();
    let density = if node_count > 0 {
        edge_count as f64 / node_count as f64
    } else {
        0.0
    };
    let density_interp = if density > 3.0 {
        tr("Fortement couplé", "Tightly coupled")
    } else if density > 2.0 {
        tr("Couplage modéré", "Moderate coupling")
    } else if density > 1.0 {
        tr("Couplage normal", "Normal coupling")
    } else {
        tr("Faiblement couplé", "Loosely coupled")
    };

    // TraceLogger tracing coverage
    let total_files = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::File)
        .count();
    // Restrict the numerator to File nodes — `is_traced` is also set on
    // Method nodes by `extract_tracing_info`, so without this filter the
    // count would mix methods + files and the displayed percentage could
    // exceed 100%.
    let traced_files = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::File && n.properties.is_traced == Some(true))
        .count();
    let traced_pct = if total_files > 0 {
        (traced_files as f64 / total_files as f64) * 100.0
    } else {
        0.0
    };

    // Dead code detection
    let total_methods = graph
        .iter_nodes()
        .filter(|n| matches!(n.label, NodeLabel::Method | NodeLabel::Function))
        .count();
    let dead_methods = graph
        .iter_nodes()
        .filter(|n| n.properties.is_dead_candidate == Some(true))
        .count();
    let dead_pct = if total_methods > 0 {
        (dead_methods as f64 / total_methods as f64) * 100.0
    } else {
        0.0
    };

    let ext_count = label_counts
        .get(&NodeLabel::ExternalService)
        .copied()
        .unwrap_or(0);

    // Key symbol counts
    let fn_count = label_counts.get(&NodeLabel::Function).copied().unwrap_or(0);
    let class_count = label_counts.get(&NodeLabel::Class).copied().unwrap_or(0);
    let method_count = label_counts.get(&NodeLabel::Method).copied().unwrap_or(0);
    let ctrl_count = label_counts
        .get(&NodeLabel::Controller)
        .copied()
        .unwrap_or(0);
    let action_count = label_counts
        .get(&NodeLabel::ControllerAction)
        .copied()
        .unwrap_or(0);
    let svc_count = label_counts.get(&NodeLabel::Service).copied().unwrap_or(0)
        + label_counts
            .get(&NodeLabel::Repository)
            .copied()
            .unwrap_or(0);

    writeln!(f, "{}", tr("# Santé du projet", "# Project health"))?;
    writeln!(f)?;
    writeln!(
        f,
        "{}",
        tr(
            "> Vue d'ensemble de la santé structurelle de la base de code,",
            "> Overview of the structural health of the codebase,"
        )
    )?;
    writeln!(
        f,
        "{}",
        tr(
            "> générée automatiquement par l'analyse du graphe de connaissances Code Explorer.",
            "> generated automatically from the Code Explorer knowledge graph."
        )
    )?;
    writeln!(f)?;

    // ── Key Metrics Table ──
    writeln!(f, "{}", tr("## Indicateurs clés", "## Key metrics"))?;
    writeln!(f)?;
    writeln!(
        f,
        "{}",
        trf!(
            "| Relations | {} | Couplage entre composants |",
            "| Relationships | {} | Coupling between components |",
            edge_count
        )
    )?;
    writeln!(
        f,
        "{}",
        trf!(
            "| Densité | {:.1} | {} |",
            "| Density | {:.1} | {} |",
            density,
            density_interp
        )
    )?;
    if traced_files > 0 {
        writeln!(
            f,
            "{}",
            trf!(
                "| Couverture traçabilité | {:.0}% ({}/{} fichiers) | Fichiers avec TraceLogger |",
                "| Trace coverage | {:.0}% ({}/{} files) | Files using TraceLogger |",
                traced_pct,
                traced_files,
                total_files
            )
        )?;
    }
    if dead_methods > 0 {
        writeln!(f, "{}", trf!("| Absence d’appelant interne | {:.0}% ({} méthodes) | Analyse statique ; pas une preuve d’inutilisation |", "| No internal caller | {:.0}% ({} methods) | Static analysis; not proof of disuse |", dead_pct, dead_methods))?;
    }
    writeln!(
        f,
        "{}",
        trf!(
            "| Services externes | {} | Points d'intégration |",
            "| External services | {} | Integration points |",
            ext_count
        )
    )?;

    // Static file inventory by naming convention, not executed-test coverage.
    let test_files = graph
        .iter_nodes()
        .filter(|n| {
            if n.label != NodeLabel::File {
                return false;
            }
            let path = n.properties.file_path.replace('\\', "/").to_lowercase();
            let filename = path.rsplit('/').next().unwrap_or("");
            path.split('/')
                .any(|part| matches!(part, "test" | "tests" | "__tests__"))
                || filename.starts_with("test_")
                || filename.ends_with("_test.py")
                || filename.ends_with("_test.go")
                || filename.contains(".test.")
                || filename.contains(".spec.")
                || filename.ends_with("test.java")
                || filename.ends_with("tests.java")
                || filename.ends_with("test.cs")
                || filename.ends_with("tests.cs")
        })
        .count();
    let test_ratio = if total_files > 0 {
        (test_files as f64 / total_files as f64 * 100.0) as u32
    } else {
        0
    };
    writeln!(
        f,
        "{}",
        trf!(
            "| Tests | {} fichiers ({} %) | Part des fichiers indexés (convention de nommage) |",
            "| Tests | {} files ({} %) | Share of indexed files (naming convention) |",
            test_files,
            test_ratio
        )
    )?;

    // LLM smells
    let smelly_nodes: Vec<_> = graph
        .iter_nodes()
        .filter(|n| {
            n.properties
                .llm_smells
                .as_ref()
                .map(|s| !s.is_empty())
                .unwrap_or(false)
        })
        .collect();
    if !smelly_nodes.is_empty() {
        let risk_sum: u32 = smelly_nodes
            .iter()
            .filter_map(|n| n.properties.llm_risk_score)
            .sum();
        let avg_risk = risk_sum / smelly_nodes.len() as u32;
        writeln!(
            f,
            "{}",
            trf!(
                "| Défauts de code (LLM) | {} | Risque moyen : {} / 100 |",
                "| Code smells (LLM) | {} | Average risk: {} / 100 |",
                count_noun(
                    smelly_nodes.len(),
                    "symbole",
                    "symboles",
                    "symbol",
                    "symbols"
                ),
                avg_risk
            )
        )?;
    }
    writeln!(f)?;

    // ── Symbol breakdown ──
    writeln!(
        f,
        "{}",
        tr("## Répartition par type de symbole", "## Symbols by type")
    )?;
    writeln!(f)?;
    writeln!(f, "{}", tr("| Type | Nombre |", "| Type | Count |"))?;
    writeln!(f, "|------|--------|")?;
    if fn_count > 0 {
        writeln!(f, "| {} | {} |", tr("Fonctions", "Functions"), fn_count)?;
    }
    if class_count > 0 {
        writeln!(f, "| {} | {} |", tr("Classes", "Classes"), class_count)?;
    }
    if method_count > 0 {
        writeln!(f, "| {} | {} |", tr("Méthodes", "Methods"), method_count)?;
    }
    if ctrl_count > 0 {
        writeln!(
            f,
            "| {} | {} |",
            tr("Contrôleurs", "Controllers"),
            ctrl_count
        )?;
    }
    if action_count > 0 {
        writeln!(
            f,
            "| {} | {} |",
            tr("Actions de contrôleur", "Controller actions"),
            action_count
        )?;
    }
    if svc_count > 0 {
        writeln!(
            f,
            "| {} | {} |",
            tr("Services / dépôts", "Services / repositories"),
            svc_count
        )?;
    }
    // Show remaining non-zero labels
    let shown_labels: HashSet<NodeLabel> = [
        NodeLabel::Function,
        NodeLabel::Class,
        NodeLabel::Method,
        NodeLabel::Controller,
        NodeLabel::ControllerAction,
        NodeLabel::Service,
        NodeLabel::Repository,
        NodeLabel::ExternalService,
        NodeLabel::File,
        NodeLabel::Community,
    ]
    .into_iter()
    .collect();
    let mut other_labels: Vec<_> = label_counts
        .iter()
        .filter(|(label, count)| !shown_labels.contains(label) && **count > 0)
        .collect();
    other_labels.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.as_str().cmp(b.0.as_str())));
    for (label, count) in other_labels.iter().take(10) {
        writeln!(f, "| {} | {} |", node_label_display(label), count)?;
    }
    writeln!(f)?;

    // ── Top 10 Most Connected Nodes ──
    writeln!(
        f,
        "{}",
        tr(
            "## Les 10 composants les plus connectés",
            "## Top 10 most connected components"
        )
    )?;
    writeln!(f)?;
    writeln!(
        f,
        "{}",
        tr(
            "> Ces composants ont le plus de dépendances. Un changement dans l'un d'eux",
            "> These components have the most dependencies. A change in one of them"
        )
    )?;
    writeln!(
        f,
        "{}",
        tr(
            "> peut avoir un impact large sur le reste du système.",
            "> can have a wide impact on the rest of the system."
        )
    )?;
    writeln!(f)?;

    // Compute degree for each node
    let mut node_degree: HashMap<String, usize> = HashMap::new();
    for rel in graph.iter_relationships() {
        *node_degree.entry(rel.source_id.clone()).or_insert(0) += 1;
        *node_degree.entry(rel.target_id.clone()).or_insert(0) += 1;
    }
    let mut sorted_degree: Vec<_> = node_degree.into_iter().collect();
    sorted_degree.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    writeln!(
        f,
        "{}",
        tr(
            "| Composant | Type | Connexions | Fichier |",
            "| Component | Type | Connections | File |"
        )
    )?;
    writeln!(f, "|-----------|------|-----------|---------|")?;
    for (node_id, degree) in sorted_degree.iter().take(10) {
        if let Some(node) = graph.get_node(node_id) {
            writeln!(
                f,
                "| `{}` | {} | {} | `{}` |",
                if node.label == NodeLabel::Community {
                    super::docs::display_module_label(
                        node.properties
                            .heuristic_label
                            .as_deref()
                            .unwrap_or(&node.properties.name),
                    )
                } else {
                    node.properties.name.clone()
                },
                node_label_display(&node.label),
                degree,
                node.properties.file_path
            )?;
        }
    }
    writeln!(f)?;

    // ── Top 10 Largest Files ──
    writeln!(
        f,
        "{}",
        tr(
            "## Les 10 fichiers les plus volumineux",
            "## Top 10 largest files"
        )
    )?;
    writeln!(f)?;

    // Count symbols per file, and track the dominant label
    let mut file_stats: HashMap<String, (usize, HashMap<NodeLabel, usize>)> = HashMap::new();
    for node in graph.iter_nodes() {
        if !node.properties.file_path.is_empty() && node.label != NodeLabel::File {
            let entry = file_stats
                .entry(node.properties.file_path.clone())
                .or_insert_with(|| (0, HashMap::new()));
            entry.0 += 1;
            *entry.1.entry(node.label).or_insert(0) += 1;
        }
    }
    let mut sorted_files: Vec<_> = file_stats.into_iter().collect();
    sorted_files.sort_by(|a, b| (b.1).0.cmp(&(a.1).0).then_with(|| a.0.cmp(&b.0)));

    writeln!(
        f,
        "{}",
        tr(
            "| Fichier | Symboles | Type principal |",
            "| File | Symbols | Main type |"
        )
    )?;
    writeln!(f, "|---------|----------|---------------|")?;
    for (file_path, (sym_count, label_map)) in sorted_files.iter().take(10) {
        let dominant = label_map
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.as_str().cmp(b.0.as_str())))
            .map(|(l, _)| node_label_display(l))
            .unwrap_or("-");
        writeln!(f, "| `{}` | {} | {} |", file_path, sym_count, dominant)?;
    }
    writeln!(f)?;

    // ── External Services ──
    if ext_count > 0 {
        writeln!(f, "{}", tr("## Services externes", "## External services"))?;
        writeln!(f)?;
        writeln!(f, "{}", tr("| Service | Fichier |", "| Service | File |"))?;
        writeln!(f, "|---------|---------|")?;
        for node in graph.iter_nodes() {
            if node.label == NodeLabel::ExternalService {
                writeln!(
                    f,
                    "| `{}` | `{}` |",
                    node.properties.name, node.properties.file_path
                )?;
            }
        }
        writeln!(f)?;
    }

    // ── Most Complex Functions ──
    {
        let mut complex_fns: Vec<(&str, &str, u32)> = graph
            .iter_nodes()
            .filter(|n| {
                matches!(
                    n.label,
                    NodeLabel::Method | NodeLabel::Function | NodeLabel::Constructor
                )
            })
            .filter_map(|n| {
                n.properties.complexity.map(|cc| {
                    (
                        n.properties.name.as_str(),
                        n.properties.file_path.as_str(),
                        cc,
                    )
                })
            })
            .collect();
        complex_fns.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| a.0.cmp(b.0))
                .then_with(|| a.1.cmp(b.1))
        });

        if !complex_fns.is_empty() && complex_fns[0].2 > 1 {
            writeln!(
                f,
                "{}",
                tr(
                    "## Fonctions les plus complexes",
                    "## Most complex functions"
                )
            )?;
            writeln!(f)?;
            writeln!(
                f,
                "{}",
                tr(
                    "> Complexité cyclomatique (CC) : 1 = linéaire, >10 = complexe, >20 = très complexe.",
                    "> Cyclomatic complexity (CC): 1 = linear, >10 = complex, >20 = very complex."
                )
            )?;
            writeln!(f)?;

            writeln!(
                f,
                "{}",
                tr("| Fonction | Fichier | CC |", "| Function | File | CC |")
            )?;
            writeln!(f, "|----------|---------|-----|")?;
            for (name, file_path, cc) in complex_fns.iter().take(15) {
                writeln!(f, "| `{}` | `{}` | {} |", name, file_path, cc)?;
            }
            writeln!(f)?;
        }
    }

    // ── Dead Code Candidates ──
    if dead_methods > 0 {
        writeln!(
            f,
            "{}",
            trf!("## Absence d’appelant interne", "## No internal caller")
        )?;
        writeln!(f)?;
        let dead_label = count_noun(
            dead_methods,
            tr("méthode", "method"),
            tr("méthodes", "methods"),
            "method",
            "methods",
        );
        let dead_sentence = if dead_methods == 1 {
            trf!(
                "> **{}** ({:.1}%) n'a aucun appelant détecté dans le code source.",
                "> **{}** ({:.1}%) has no caller detected in the source code.",
                dead_label,
                dead_pct
            )
        } else {
            trf!(
                "> **{}** ({:.1}%) n'ont aucun appelant détecté dans le code source.",
                "> **{}** ({:.1}%) have no caller detected in the source code.",
                dead_label,
                dead_pct
            )
        };
        writeln!(f, "{}", dead_sentence)?;
        writeln!(
            f,
            "{}",
            tr(
                "> Ces méthodes sont potentiellement inutilisées et candidates à la suppression.",
                "> These methods may be unused and are candidates for removal."
            )
        )?;
        writeln!(f, "{}", trf!("> Une API publique ou un appel par réflexion peut ne pas avoir d’appelant interne ; aucune suppression n’est recommandée sur ce seul constat.", "> A public API or a reflective call may have no internal caller; this finding alone does not justify removal."))?;
        writeln!(f, "> Les constructeurs, fichiers de test, points d’entrée reconnus et déclarations d’interface sont exclus.")?;
        writeln!(f)?;

        // Group dead methods by file
        let mut dead_by_file: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        for node in graph.iter_nodes() {
            if node.properties.is_dead_candidate == Some(true) {
                dead_by_file
                    .entry(node.properties.file_path.clone())
                    .or_default()
                    .push(node.properties.name.clone());
            }
        }

        // Show top 15 files with most dead code
        let mut files_sorted: Vec<_> = dead_by_file.iter().collect();
        files_sorted.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(b.0)));

        writeln!(
            f,
            "{}",
            trf!(
                "| Fichier | Méthodes sans appelant | Exemples |",
                "| File | Methods without callers | Examples |"
            )
        )?;
        writeln!(f, "|---------|----------------|----------|")?;
        for (file, methods) in files_sorted.iter().take(15) {
            let mut methods = methods.to_vec();
            methods.sort();
            let examples: Vec<&str> = methods.iter().take(3).map(|s| s.as_str()).collect();
            writeln!(
                f,
                "| `{}` | {} | {} |",
                file,
                methods.len(),
                examples.join(", ")
            )?;
        }
        writeln!(f)?;
    }

    // ── Architecture Analysis ──
    let arch_result = code_explorer_ingest::phases::architecture::analyze_architecture(graph);

    if !arch_result.circular_deps.is_empty() {
        writeln!(
            f,
            "{}",
            tr("## Dépendances circulaires", "## Circular dependencies")
        )?;
        writeln!(f)?;
        writeln!(f, "> [!WARNING]")?;
        writeln!(
            f,
            "{}",
            trf!(
                "> **{} cycle(s)** détecté(s) dans les imports entre fichiers.",
                "> **{} cycle(s)** detected in the imports between files.",
                arch_result.circular_deps.len()
            )
        )?;
        writeln!(f)?;
        for (i, cycle) in arch_result.circular_deps.iter().enumerate().take(10) {
            writeln!(
                f,
                "{}",
                trf!(
                    "**Cycle {} :** `{}`",
                    "**Cycle {}:** `{}`",
                    i + 1,
                    cycle.cycle.join("` → `")
                )
            )?;
            writeln!(f)?;
        }
    }

    if !arch_result.layer_violations.is_empty() {
        writeln!(
            f,
            "{}",
            tr(
                "## Violations de couche architecturale",
                "## Architectural layer violations"
            )
        )?;
        writeln!(f)?;
        writeln!(f, "> [!DANGER]")?;
        writeln!(
            f,
            "{}",
            trf!(
                "> **{} violation(s)** : la couche présentation accède directement à la couche données.",
                "> **{} violation(s)**: the presentation layer accesses the data layer directly.",
                arch_result.layer_violations.len()
            )
        )?;
        writeln!(f)?;
        writeln!(
            f,
            "{}",
            tr(
                "| Source | Couche | Cible | Couche |",
                "| Source | Layer | Target | Layer |"
            )
        )?;
        writeln!(f, "|--------|--------|-------|--------|")?;
        for v in arch_result.layer_violations.iter().take(20) {
            writeln!(
                f,
                "| `{}` | {} | `{}` | {} |",
                v.source_name,
                layer_display(v.source_layer),
                v.target_name,
                layer_display(v.target_layer)
            )?;
        }
        writeln!(f)?;
    }

    // ── Technical Debt: TodoMarker nodes ──
    let todos: Vec<_> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::TodoMarker)
        .collect();
    if !todos.is_empty() {
        writeln!(
            f,
            "\n{}",
            tr(
                "## Marqueurs de dette technique",
                "## Technical debt markers"
            )
        )?;
        writeln!(f)?;
        let mut by_kind: std::collections::HashMap<&str, Vec<_>> = Default::default();
        for t in &todos {
            by_kind
                .entry(t.properties.todo_kind.as_deref().unwrap_or("TODO"))
                .or_default()
                .push(t);
        }
        for kind in &["FIXME", "HACK", "TODO", "XXX"] {
            if let Some(items) = by_kind.get(kind) {
                let heading = match *kind {
                    "TODO" => "À faire dans les sources",
                    "FIXME" => "Corrections signalées dans les sources",
                    "HACK" => "Contournements signalés dans les sources",
                    _ => "Points à examiner dans les sources",
                };
                writeln!(f, "### {} ({})", heading, items.len())?;
                writeln!(
                    f,
                    "{}",
                    trf!("| Fichier | Ligne | Note |", "| File | Line | Note |")
                )?;
                writeln!(f, "|---------|-------|------|")?;
                for item in items.iter().take(20) {
                    let file = item
                        .properties
                        .file_path
                        .split(['/', '\\'])
                        .next_back()
                        .unwrap_or("");
                    let line = item
                        .properties
                        .start_line
                        .map(|l| l.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    let text = item.properties.todo_text.as_deref().unwrap_or("-");
                    writeln!(f, "| `{}` | {} | {} |", file, line, text)?;
                }
                if items.len() > 20 {
                    writeln!(
                        f,
                        "{}",
                        trf!(
                            "| … | | *+{} autres* |",
                            "| … | | *+{} more* |",
                            items.len() - 20
                        )
                    )?;
                }
                writeln!(f)?;
            }
        }
    }

    writeln!(f, "---")?;
    writeln!(
        f,
        "{}",
        tr(
            "**Voir aussi :** [Vue d'ensemble](./overview.md) · [Architecture](./architecture.md)",
            "**See also:** [Overview](./overview.md) · [Architecture](./architecture.md)"
        )
    )?;

    println!("  {} project-health.md", "OK".green());
    Ok(())
}

/// Architecture layer names come from the ingest crate as English
/// identifiers ("Presentation", "Business", "Data").
fn layer_display(layer: &str) -> &str {
    match layer {
        "Presentation" => tr("Présentation", "Presentation"),
        "Business" => tr("Métier", "Business"),
        "Data" => tr("Données", "Data"),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, label: NodeLabel, name: &str, file_path: &str) -> GraphNode {
        GraphNode {
            id: id.to_string(),
            label,
            properties: NodeProperties {
                name: name.to_string(),
                file_path: file_path.to_string(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn project_health_page_hides_internal_markers_and_uses_french_labels() {
        let root =
            std::env::temp_dir().join(format!("code-explorer-health-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("docs dir");

        let mut graph = KnowledgeGraph::new();
        graph.add_node(node("F1", NodeLabel::File, "lib.rs", "src/lib.rs"));
        graph.add_node(node("FN1", NodeLabel::Function, "run", "src/lib.rs"));
        graph.add_node(node("P1", NodeLabel::Property, "name", "src/lib.rs"));
        graph.add_node(node("C1", NodeLabel::Community, "unnamed", ""));
        graph.add_relationship(GraphRelationship {
            id: "member".into(),
            source_id: "FN1".into(),
            target_id: "C1".into(),
            rel_type: RelationshipType::MemberOf,
            confidence: 1.0,
            reason: "test membership".into(),
            step: None,
        });

        generate_project_health(&root, &graph).expect("project health");

        let page = std::fs::read_to_string(root.join("project-health.md")).expect("health md");
        assert!(!page.contains("`unnamed`"));
        assert!(page.contains("Groupe de code"));
        assert!(!page.contains("GNX:"));
        assert!(!page.contains("| Functions |"));
        assert!(!page.contains("| Property |"));
        assert!(page.contains("| Fonctions | 1 |"));
        assert!(page.contains("| Propriété | 1 |"));

        std::fs::remove_dir_all(root).expect("cleanup");
    }

    /// TraceLogger is a convention of one client code base. NexusFile never
    /// used it, yet its health page reported "0% (0/1644 fichiers)" tracing
    /// coverage as if it were a standard every project should meet.
    #[test]
    fn tracing_coverage_is_reported_only_for_code_that_uses_tracelogger() {
        let root =
            std::env::temp_dir().join(format!("code-explorer-health-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("docs dir");

        let mut graph = KnowledgeGraph::new();
        graph.add_node(node("F1", NodeLabel::File, "Panel.cs", "src/Panel.cs"));
        graph.add_node(node("F2", NodeLabel::File, "Tree.cs", "src/Tree.cs"));
        generate_project_health(&root, &graph).expect("project health");
        let page = std::fs::read_to_string(root.join("project-health.md")).expect("health md");
        assert!(
            !page.contains("TraceLogger") && !page.contains("traçabilité"),
            "tracing coverage reported for a code base without TraceLogger:\n{page}"
        );

        let mut traced = node("F3", NodeLabel::File, "Order.cs", "src/Order.cs");
        traced.properties.is_traced = Some(true);
        graph.add_node(traced);
        generate_project_health(&root, &graph).expect("project health");
        let page = std::fs::read_to_string(root.join("project-health.md")).expect("health md");
        assert!(
            page.contains("| Couverture traçabilité | 33% (1/3 fichiers) |"),
            "{page}"
        );

        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn project_health_page_is_entirely_english_with_lang_en() {
        let _en = crate::commands::doc_lang::set(crate::commands::doc_lang::DocLang::En);
        let root =
            std::env::temp_dir().join(format!("code-explorer-health-en-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("docs dir");

        let mut graph = KnowledgeGraph::new();
        graph.add_node(node("F1", NodeLabel::File, "lib.rs", "src/lib.rs"));
        graph.add_node(node("FN1", NodeLabel::Function, "run", "src/lib.rs"));
        graph.add_node(node("P1", NodeLabel::Property, "name", "src/lib.rs"));
        let mut dead = node("M1", NodeLabel::Method, "unused", "src/lib.rs");
        dead.properties.is_dead_candidate = Some(true);
        graph.add_node(dead);

        generate_project_health(&root, &graph).expect("project health");

        let page = std::fs::read_to_string(root.join("project-health.md")).expect("health md");
        std::fs::remove_dir_all(root).expect("cleanup");
        assert!(page.starts_with("# Project health\n"));
        assert!(page.contains("## Key metrics"));
        assert!(page.contains("| Functions | 1 |"));
        assert!(page.contains("| Property | 1 |"));
        assert!(page.contains("## No internal caller"));
        assert!(page.contains("> **1 method** (50.0%) has no caller detected in the source code."));
        assert!(page.contains("**See also:** [Overview](./overview.md)"));
        for french in [
            "Santé",
            "Fichier",
            "Méthode",
            "Propriété",
            "Voir aussi",
            "Indicateur",
        ] {
            assert!(
                !page.contains(french),
                "French label {french:?} in:\n{page}"
            );
        }
    }
}
