//! Graph utility functions, CommunityInfo struct, and sanitization helpers.

#[allow(unused_imports)]
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
#[allow(unused_imports)]
use std::path::Path;

use code_explorer_core::graph::types::*;
use code_explorer_core::graph::KnowledgeGraph;

use crate::commands::doc_lang::{current, tr, DocLang};
use crate::trf;

/// `"<n> <noun>"` with the noun agreed in the document language: French
/// takes the singular for 0 and 1, English only for 1.
pub(super) fn count_noun(
    n: usize,
    fr_one: &str,
    fr_many: &str,
    en_one: &str,
    en_many: &str,
) -> String {
    let noun = match (current(), n) {
        (DocLang::Fr, 0 | 1) => fr_one,
        (DocLang::Fr, _) => fr_many,
        (DocLang::En, 1) => en_one,
        (DocLang::En, _) => en_many,
    };
    format!("{} {}", n, noun)
}

/// Readable name of a community identifier: the graph stores communities as
/// `Community:community_4`, which a reader should see as "Communauté 4" /
/// "Community 4". Anything else (a heuristic label taken from the code) is
/// shown as is, without the `Community:` prefix.
pub(super) fn community_display(id: &str) -> String {
    let rest = id.strip_prefix("Community:").unwrap_or(id);
    match rest.strip_prefix("community_") {
        Some(n) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
            trf!("Communauté {}", "Community {}", n)
        }
        _ => rest.to_string(),
    }
}

/// Name of a node type in the document language ("Classe" / "Class").
/// `NodeLabel::as_str()` is the internal English identifier and must not be
/// printed in a document.
pub(super) fn node_label_display(label: &NodeLabel) -> &'static str {
    match label {
        NodeLabel::Project => tr("Projet", "Project"),
        NodeLabel::Package => tr("Paquet", "Package"),
        NodeLabel::Module => tr("Module", "Module"),
        NodeLabel::Folder => tr("Dossier", "Folder"),
        NodeLabel::File => tr("Fichier", "File"),
        NodeLabel::Function => tr("Fonction", "Function"),
        NodeLabel::Class => tr("Classe", "Class"),
        NodeLabel::Method => tr("Méthode", "Method"),
        NodeLabel::Variable => tr("Variable", "Variable"),
        NodeLabel::Constructor => tr("Constructeur", "Constructor"),
        NodeLabel::Property => tr("Propriété", "Property"),
        NodeLabel::Decorator => tr("Décorateur", "Decorator"),
        NodeLabel::Import => tr("Import", "Import"),
        NodeLabel::Type => tr("Type", "Type"),
        NodeLabel::CodeElement => tr("Élément de code", "Code element"),
        NodeLabel::Community => tr("Communauté", "Community"),
        NodeLabel::Controller => tr("Contrôleur", "Controller"),
        NodeLabel::ControllerAction => tr("Action de contrôleur", "Controller action"),
        NodeLabel::ApiEndpoint => tr("Point d'accès API", "API endpoint"),
        NodeLabel::Service => tr("Service", "Service"),
        NodeLabel::Repository => tr("Dépôt", "Repository"),
        NodeLabel::ExternalService => tr("Service externe", "External service"),
        NodeLabel::View => tr("Vue", "View"),
        NodeLabel::ViewModel => tr("Modèle de vue", "View model"),
        NodeLabel::DbEntity => tr("Entité BD", "Database entity"),
        NodeLabel::DbContext => tr("Contexte BD", "Database context"),
        NodeLabel::Area => tr("Zone MVC", "MVC area"),
        NodeLabel::Filter => tr("Filtre", "Filter"),
        NodeLabel::WebConfig => tr("Configuration web", "Web configuration"),
        NodeLabel::PartialView => tr("Vue partielle", "Partial view"),
        NodeLabel::ScriptFile => tr("Script", "Script"),
        NodeLabel::AjaxCall => tr("Appel AJAX", "AJAX call"),
        NodeLabel::UiComponent => tr("Composant d'interface", "UI component"),
        NodeLabel::Interface => tr("Interface", "Interface"),
        NodeLabel::Enum => tr("Énumération", "Enum"),
        NodeLabel::Struct => tr("Structure", "Struct"),
        NodeLabel::Macro => tr("Macro", "Macro"),
        NodeLabel::Typedef => tr("Définition de type", "Type definition"),
        NodeLabel::Union => tr("Union", "Union"),
        NodeLabel::Namespace => tr("Espace de noms", "Namespace"),
        NodeLabel::Trait => tr("Trait", "Trait"),
        NodeLabel::Impl => tr("Implémentation", "Implementation"),
        NodeLabel::TypeAlias => tr("Alias de type", "Type alias"),
        NodeLabel::Const => tr("Constante", "Constant"),
        NodeLabel::Static => tr("Statique", "Static"),
        NodeLabel::Record => tr("Enregistrement", "Record"),
        NodeLabel::Delegate => tr("Délégué", "Delegate"),
        NodeLabel::Annotation => tr("Annotation", "Annotation"),
        NodeLabel::Template => tr("Gabarit", "Template"),
        NodeLabel::Section => tr("Section", "Section"),
        NodeLabel::Route => tr("Route", "Route"),
        NodeLabel::Tool => tr("Outil", "Tool"),
        NodeLabel::Library => tr("Bibliothèque", "Library"),
        NodeLabel::Document => tr("Document", "Document"),
        NodeLabel::DocChunk => tr("Fragment documentaire", "Documentation excerpt"),
        NodeLabel::Process => tr("Processus", "Process"),
        NodeLabel::TodoMarker => tr("Marqueur de dette", "Debt marker"),
        NodeLabel::DbColumn => tr("Colonne BD", "Database column"),
        NodeLabel::EnvVar => tr("Variable d'environnement", "Environment variable"),
    }
}

/// Collect community info: community node ID -> (heuristic_label, member node IDs).
pub(super) fn collect_communities(graph: &KnowledgeGraph) -> BTreeMap<String, CommunityInfo> {
    let mut communities: BTreeMap<String, CommunityInfo> = BTreeMap::new();

    // First pass: find Community nodes
    for node in graph.iter_nodes() {
        if node.label == NodeLabel::Community && !code_explorer_core::test_paths::is_test_symbol(&node.properties) {
            let label = node
                .properties
                .heuristic_label
                .clone()
                .unwrap_or_else(|| node.properties.name.clone());
            communities.insert(
                node.id.clone(),
                CommunityInfo {
                    label,
                    description: node.properties.description.clone(),
                    keywords: node.properties.keywords.clone().unwrap_or_default(),
                    member_ids: Vec::new(),
                },
            );
        }
    }

    let mut excluded_test_communities = HashSet::new();
    // Second pass: find MEMBER_OF relationships to populate members
    for rel in graph.iter_relationships() {
        if rel.rel_type == RelationshipType::MemberOf {
            if let Some(info) = communities.get_mut(&rel.target_id) {
                if graph.get_node(&rel.source_id).is_some_and(|node| code_explorer_core::test_paths::is_test_symbol(&node.properties)) {
                    excluded_test_communities.insert(rel.target_id.clone());
                } else {
                    info.member_ids.push(rel.source_id.clone());
                }
            }
        }
    }

    communities.retain(|id, info| !info.member_ids.is_empty() || !excluded_test_communities.contains(id));
    communities
}

pub(super) struct CommunityInfo {
    pub(super) label: String,
    pub(super) description: Option<String>,
    pub(super) keywords: Vec<String>,
    pub(super) member_ids: Vec<String>,
}

/// Collect language statistics.
pub(super) fn collect_language_stats(graph: &KnowledgeGraph) -> BTreeMap<String, usize> {
    let mut lang_counts: BTreeMap<String, usize> = BTreeMap::new();
    for node in graph.iter_nodes() {
        if node.label == NodeLabel::File {
            if let Some(lang) = &node.properties.language {
                *lang_counts.entry(lang.as_str().to_string()).or_insert(0) += 1;
            }
        }
    }
    lang_counts
}

/// Count files.
pub(super) fn count_files(graph: &KnowledgeGraph) -> usize {
    graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::File)
        .count()
}

/// Build outgoing edges map: source_id -> Vec<(target_id, rel_type)>.
pub(super) fn build_edge_map(
    graph: &KnowledgeGraph,
) -> HashMap<String, Vec<(String, RelationshipType)>> {
    let mut map: HashMap<String, Vec<(String, RelationshipType)>> = HashMap::new();
    for rel in graph.iter_relationships() {
        map.entry(rel.source_id.clone())
            .or_default()
            .push((rel.target_id.clone(), rel.rel_type));
    }
    map
}

/// Sanitize a label for use as a filename.
pub(super) fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .to_lowercase()
}

/// Escape a label for safe use inside Mermaid `["..."]` quoted strings.
/// Replaces special characters with HTML entities (`&amp;`, `&lt;`, etc.) —
/// the form that Mermaid documents and that survives downstream consumers
/// like SVG export, HTML fallback rendering and tooltip text.
///
/// A previous version of this helper emitted `#amp;` / `#quot;` / `#lt;` /
/// `#gt;`. The `#`-prefixed form is an undocumented Mermaid shortcut that
/// only works inside the live flowchart renderer — any post-render path
/// that treats the label as text (e.g. our own `strip_html_tags` search
/// index, the DOCX exporter) shows the literal `#amp;` to the user. Use
/// the canonical HTML entity form to stay consistent with the rest of the
/// codebase (`process_doc.rs`, `diagram.rs`, `export.rs`, `process.rs`).
pub(super) fn escape_mermaid_label(label: &str) -> String {
    label
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('[', "&#91;")
        .replace(']', "&#93;")
        .replace('\n', " ")
        .replace('\r', "")
}

/// Sanitize a string for use as a Mermaid node ID.
/// Keeps only alphanumeric characters and underscores.
pub(super) fn sanitize_mermaid_id(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Generate a `<details>` block listing relevant source files.
pub(super) fn source_files_section(files: &[&str]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let mut s = format!(
        "\n<details>\n<summary>{}</summary>\n\n",
        tr("Fichiers source pertinents", "Relevant source files")
    );
    for f in files.iter().take(15) {
        s.push_str(&format!("- `{}`\n", f));
    }
    s.push_str("\n</details>\n\n");
    s
}

/// Format method parameters from the stored description field.
/// Input: "string id, int page" (raw from ActionInfo.parameters)
/// Output: "`string` id, `int` page"
pub(super) fn extract_params_from_content(params_str: &str, _method_name: &str) -> String {
    if params_str.is_empty() {
        return "-".to_string();
    }

    let params: Vec<String> = params_str
        .split(',')
        .map(|p| {
            // Strip default values: "string id = null" → "string id"
            let p_clean = p.split('=').next().unwrap_or(p).trim();
            let parts: Vec<&str> = p_clean.split_whitespace().collect();
            if parts.len() >= 2 {
                // Walk from the END: parameter name is the last token, type
                // is the token immediately before it. Anything earlier is a
                // modifier (`out`, `ref`, `in`, `params`) or an attribute
                // (`[FromBody]`, `[Required]`). Same fix as
                // `extract_all_method_signatures` — keep the three helpers in
                // sync so `[FromBody] UserModel user` renders as
                // `` `UserModel` user`` instead of `` `[FromBody]` user``.
                let param_name = parts[parts.len() - 1];
                let type_name = parts[parts.len() - 2];
                format!("`{}` {}", type_name, param_name)
            } else if parts.len() == 1 {
                format!("`{}`", parts[0])
            } else {
                p.trim().to_string()
            }
        })
        .collect();

    params.join(", ")
}

/// Format method parameters, highlighting parameters whose type matches a
/// known entity/model so the reader can spot domain types at a glance.
///
/// Earlier versions of this helper emitted a markdown link to a hard-coded
/// data model page (`./modules/data-sampleentities.md`) which only existed
/// in one specific consumer's deployment. Generating those links for any
/// other project produced broken navigation across every controller page,
/// so we now bold known types instead — visually distinct without lying
/// about a destination page that may not exist.
pub(super) fn extract_params_linked(params_str: &str, known_types: &HashSet<String>) -> String {
    if params_str.is_empty() {
        return "-".to_string();
    }

    let params: Vec<String> = params_str
        .split(',')
        .map(|p| {
            // Strip default values: "string id = null" → "string id"
            let p_clean = p.split('=').next().unwrap_or(p).trim();
            let parts: Vec<&str> = p_clean.split_whitespace().collect();
            if parts.len() >= 2 {
                // Walk from the END: parameter name is the last token, type
                // is the token immediately before it. Anything earlier is a
                // modifier (`out`, `ref`, `in`, `params`) or an attribute
                // (`[FromBody]`, `[Required]`). Same fix as
                // `extract_all_method_signatures` — previously `parts[0]`
                // was treated as the type, so `[FromBody] UserModel user`
                // rendered as `` `[FromBody]` user`` and `out int result`
                // rendered as `` `out` result``, losing the actual type and
                // defeating the known-type highlighting.
                let param_name = parts[parts.len() - 1];
                let type_name = parts[parts.len() - 2];
                if known_types.contains(type_name) {
                    format!("**`{}`** {}", type_name, param_name)
                } else {
                    format!("`{}` {}", type_name, param_name)
                }
            } else if parts.len() == 1 {
                format!("`{}`", parts[0])
            } else {
                p.trim().to_string()
            }
        })
        .collect();

    params.join(", ")
}

/// Extract ALL method signatures (params + return type) from source code, including overloads.
pub(super) fn extract_all_method_signatures(
    source: &str,
    method_name: &str,
) -> Vec<(String, String)> {
    let mut results = Vec::new();

    for line in source.lines() {
        let trimmed = line.trim();
        if !trimmed.contains(method_name) || !trimmed.contains('(') {
            continue;
        }
        if !trimmed.starts_with("public")
            && !trimmed.starts_with("private")
            && !trimmed.starts_with("protected")
            && !trimmed.starts_with("async")
        {
            continue;
        }
        if trimmed.contains("await ") || trimmed.contains(".GetAwaiter") || trimmed.contains("=>") {
            continue;
        }
        // Must contain the exact method name followed by (
        let pattern = format!("{}(", method_name);
        if !trimmed.contains(&pattern) && !trimmed.contains(&format!("{} (", method_name)) {
            continue;
        }

        let before_name = trimmed.split(method_name).next().unwrap_or("");
        let words: Vec<&str> = before_name.split_whitespace().collect();
        let ret_type = if words.len() >= 2 {
            words[words.len() - 1].to_string()
        } else {
            "-".to_string()
        };

        let clean_ret = ret_type
            .replace("System.Threading.Tasks.Task<", "")
            .replace("System.Collections.Generic.ICollection<", "ICollection<")
            .trim_end_matches('>')
            .to_string();

        if let Some(paren_start) = trimmed.find('(') {
            let after = &trimmed[paren_start + 1..];
            if let Some(paren_end) = after.find(')') {
                let params_raw = after[..paren_end].trim();
                if params_raw.is_empty() || params_raw == ")" {
                    results.push(("-".to_string(), clean_ret));
                    continue;
                }

                // Format params: simplify System.* types
                let params: Vec<String> = params_raw
                    .split(',')
                    .map(|p| {
                        // Strip default values: "string id = null" → "string id"
                        let p_clean = p
                            .split('=')
                            .next()
                            .unwrap_or(p)
                            .trim()
                            .replace("System.Threading.CancellationToken", "CancellationToken")
                            .replace("System.Threading.Tasks.", "");
                        let parts: Vec<&str> = p_clean.split_whitespace().collect();
                        if parts.len() >= 2 {
                            // Walk from the END of the token list: the parameter
                            // name is always the last token, the type is the
                            // token immediately before it. Anything earlier is a
                            // modifier (`out`, `ref`, `in`, `params`) or an
                            // attribute (`[FromBody]`, `[Required]`). The
                            // previous implementation took `parts[0]` as the
                            // type and `parts[1]` as the name, so
                            // `[FromBody] string name` rendered as
                            // `` `[FromBody]` string`` and `out int result`
                            // rendered as `` `out` int``.
                            let param_name = parts[parts.len() - 1];
                            let type_name = parts[parts.len() - 2];
                            format!("`{}` {}", type_name, param_name)
                        } else if parts.len() == 1 {
                            format!("`{}`", parts[0])
                        } else {
                            p.trim().to_string()
                        }
                    })
                    .collect();

                // Filter out CancellationToken (internal plumbing)
                let visible_params: Vec<&String> = params
                    .iter()
                    .filter(|p| !p.contains("CancellationToken"))
                    .collect();

                let params_str = if visible_params.is_empty() {
                    "-".to_string()
                } else {
                    visible_params
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };

                results.push((params_str, clean_ret));
            }
        }
    }
    if results.is_empty() {
        results.push(("-".to_string(), "-".to_string()));
    }
    results
}

/// Extract a method body from source code by finding the method declaration and reading until its closing brace.
pub(super) fn extract_method_body(
    source: &str,
    method_name: &str,
    max_lines: usize,
) -> Option<String> {
    let lines: Vec<&str> = source.lines().collect();
    let pattern = format!(" {}(", method_name);

    // Find the method declaration line
    let start_idx = lines.iter().position(|line| {
        let trimmed = line.trim();
        trimmed.contains(&pattern)
            && (trimmed.starts_with("public")
                || trimmed.starts_with("private")
                || trimmed.starts_with("protected")
                || trimmed.starts_with("["))
            && !trimmed.contains("await ")
            && !trimmed.contains(".GetAwaiter")
    })?;

    // Count braces to find the method end
    let mut brace_count = 0;
    let mut found_open = false;
    let mut end_idx = start_idx;

    for (i, line) in lines[start_idx..].iter().enumerate() {
        for ch in line.chars() {
            if ch == '{' {
                brace_count += 1;
                found_open = true;
            } else if ch == '}' {
                brace_count -= 1;
            }
        }
        end_idx = start_idx + i;
        if found_open && brace_count == 0 {
            break;
        }
        // Safety: don't go past max_lines
        if i >= max_lines {
            break;
        }
    }

    let actual_end = (end_idx + 1).min(lines.len());
    let snippet_lines = &lines[start_idx..actual_end];

    if snippet_lines.is_empty() {
        return None;
    }

    let mut result = String::new();
    for line in snippet_lines {
        result.push_str(line);
        result.push('\n');
    }

    if !found_open || brace_count > 0 {
        result.push_str(tr(
            "// ... (méthode tronquée)\n",
            "// ... (method truncated)\n",
        ));
    }

    Some(result)
}

/// Count nodes by label type in the graph.
pub(super) fn count_nodes_by_label(graph: &KnowledgeGraph) -> HashMap<NodeLabel, usize> {
    let mut counts: HashMap<NodeLabel, usize> = HashMap::new();
    for node in graph.iter_nodes() {
        *counts.entry(node.label).or_insert(0) += 1;
    }
    counts
}

/// Find the top N most-connected files (by total degree) in the graph.
pub(super) fn top_connected_files(graph: &KnowledgeGraph, n: usize) -> Vec<String> {
    let mut file_degree: HashMap<String, usize> = HashMap::new();
    for rel in graph.iter_relationships() {
        // Count source file
        if let Some(src_node) = graph.get_node(&rel.source_id) {
            if !src_node.properties.file_path.is_empty() {
                *file_degree
                    .entry(src_node.properties.file_path.clone())
                    .or_insert(0) += 1;
            }
        }
        // Count target file
        if let Some(tgt_node) = graph.get_node(&rel.target_id) {
            if !tgt_node.properties.file_path.is_empty() {
                *file_degree
                    .entry(tgt_node.properties.file_path.clone())
                    .or_insert(0) += 1;
            }
        }
    }
    let mut sorted: Vec<_> = file_degree.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1));
    sorted.into_iter().take(n).map(|(f, _)| f).collect()
}

/// Detect frameworks/libraries from graph nodes and file extensions.
pub(super) fn detect_technology_stack(
    graph: &KnowledgeGraph,
    lang_stats: &BTreeMap<String, usize>,
) -> (Vec<String>, Vec<String>, Vec<String>, String) {
    let mut languages: Vec<String> = Vec::new();
    let mut frameworks: Vec<String> = Vec::new();
    let mut ui_libs: Vec<String> = Vec::new();
    let mut description_parts: Vec<String> = Vec::new();

    // Languages
    for (lang, count) in lang_stats {
        languages.push(trf!("{} ({} fichiers)", "{} ({} files)", lang, count));
    }

    // Detect frameworks from node labels
    let label_counts = count_nodes_by_label(graph);
    let has_controllers = label_counts
        .get(&NodeLabel::Controller)
        .copied()
        .unwrap_or(0)
        > 0;
    let has_db_context = label_counts
        .get(&NodeLabel::DbContext)
        .copied()
        .unwrap_or(0)
        > 0;
    let has_db_entities = label_counts.get(&NodeLabel::DbEntity).copied().unwrap_or(0) > 0;
    let has_views = label_counts.get(&NodeLabel::View).copied().unwrap_or(0) > 0;
    let has_ui_components = label_counts
        .get(&NodeLabel::UiComponent)
        .copied()
        .unwrap_or(0)
        > 0;
    let has_services = label_counts.get(&NodeLabel::Service).copied().unwrap_or(0) > 0;
    let has_external = label_counts
        .get(&NodeLabel::ExternalService)
        .copied()
        .unwrap_or(0)
        > 0;

    if has_controllers {
        frameworks.push("ASP.NET MVC 5".to_string());
        description_parts
            .push(tr("Application ASP.NET MVC 5", "ASP.NET MVC 5 application").to_string());
    }
    if has_db_context || has_db_entities {
        frameworks.push("Entity Framework 6".to_string());
        if description_parts.is_empty() {
            description_parts.push(
                tr(
                    "Application Entity Framework",
                    "Entity Framework application",
                )
                .to_string(),
            );
        } else {
            description_parts.push("Entity Framework 6".to_string());
        }
    }
    if has_ui_components {
        // Check for Telerik/Kendo
        let has_telerik = graph.iter_nodes().any(|n| {
            n.label == NodeLabel::UiComponent
                && n.properties
                    .component_type
                    .as_deref()
                    .is_some_and(|t| t.contains("Telerik") || t.contains("Kendo"))
        });
        if has_telerik {
            ui_libs.push("Telerik UI / Kendo UI".to_string());
            description_parts
                .push(tr("composants Telerik UI", "Telerik UI components").to_string());
        } else {
            ui_libs.push(
                tr(
                    "Composants d'interface personnalisés",
                    "Custom UI components",
                )
                .to_string(),
            );
        }
    }
    if has_external {
        description_parts.push(
            tr(
                "intégrations de services externes",
                "external service integrations",
            )
            .to_string(),
        );
    }
    if has_services {
        // Check if we have repository pattern too
        let has_repos = label_counts
            .get(&NodeLabel::Repository)
            .copied()
            .unwrap_or(0)
            > 0;
        if has_repos {
            frameworks.push(tr("Patron Dépôt (Repository)", "Repository pattern").to_string());
        }
    }
    if has_views {
        let has_razor = graph.iter_nodes().any(|n| {
            n.label == NodeLabel::View && n.properties.view_engine.as_deref() == Some("razor")
        });
        if has_razor {
            frameworks.push(tr("Vues Razor", "Razor views").to_string());
        }
    }

    // If no ASP.NET detected, describe generically
    if description_parts.is_empty() {
        let primary_lang = lang_stats
            .iter()
            .max_by_key(|(_, c)| *c)
            .map(|(l, _)| l.as_str())
            .unwrap_or(tr("multilingue", "multi-language"));
        description_parts.push(trf!("Base de code {}", "{} codebase", primary_lang));
    }

    let description = if description_parts.len() == 1 {
        format!("{}.", description_parts[0])
    } else {
        let last = description_parts.pop().unwrap_or_default();
        trf!(
            "{} avec {}.",
            "{} with {}.",
            description_parts.join(", "),
            last
        )
    };

    (languages, frameworks, ui_libs, description)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_helpers_follow_the_french_default() {
        assert_eq!(node_label_display(&NodeLabel::Method), "Méthode");
        assert_eq!(community_display("Community:community_4"), "Communauté 4");
        assert_eq!(community_display("Community:Billing"), "Billing");
        assert_eq!(
            count_noun(1, "méthode", "méthodes", "method", "methods"),
            "1 méthode"
        );
        assert_eq!(
            count_noun(0, "méthode", "méthodes", "method", "methods"),
            "0 méthode"
        );
        assert!(source_files_section(&["src/a.rs"]).contains("Fichiers source pertinents"));
    }

    #[test]
    fn document_helpers_switch_to_english() {
        let _en = crate::commands::doc_lang::set(DocLang::En);
        assert_eq!(node_label_display(&NodeLabel::Class), "Class");
        assert_eq!(
            node_label_display(&NodeLabel::DbContext),
            "Database context"
        );
        assert_eq!(community_display("Community:community_4"), "Community 4");
        assert_eq!(community_display("community_12"), "Community 12");
        assert_eq!(
            count_noun(0, "méthode", "méthodes", "method", "methods"),
            "0 methods"
        );
        assert_eq!(
            count_noun(1, "méthode", "méthodes", "method", "methods"),
            "1 method"
        );
        let section = source_files_section(&["src/a.rs"]);
        assert!(section.contains("<summary>Relevant source files</summary>"));
        assert!(!section.contains("Fichiers"));
        let body = extract_method_body("  public void Run() {\n    go();\n", "Run", 5).unwrap();
        assert!(body.ends_with("// ... (method truncated)\n"));
    }
}
