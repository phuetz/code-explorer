//! Cross-reference linking between documentation pages.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;

use code_explorer_core::graph::types::*;
use code_explorer_core::{documentation_dir::DocumentationDir, graph::KnowledgeGraph};

use super::utils::sanitize_filename;

/// Post-processing step that adds cross-reference links between documentation pages.
/// Runs after all pages are generated (and optionally enriched) but before HTML generation.
pub(super) fn apply_cross_references(docs_dir: &Path, graph: &KnowledgeGraph) -> Result<usize> {
    let docs = DocumentationDir::open(docs_dir)?;
    // 1. Build a map of known names -> page links
    let mut known_names: Vec<(String, String)> = Vec::new(); // (name, link)

    // Controllers, Services, Repositories, DbEntities, ExternalServices
    for node in graph.iter_nodes() {
        match node.label {
            NodeLabel::Controller => {
                let name = &node.properties.name;
                let filename = format!("ctrl-{}", sanitize_filename(name));
                known_names.push((name.clone(), format!("./modules/{}.md", filename)));
            }
            NodeLabel::Service | NodeLabel::Repository => {
                let anchor = sanitize_for_anchor(&node.properties.name);
                known_names.push((
                    node.properties.name.clone(),
                    format!("./modules/services.md#{}", anchor),
                ));
            }
            NodeLabel::DbEntity => {
                known_names.push((
                    node.properties.name.clone(),
                    format!(
                        "./modules/data-entities.md#{}",
                        sanitize_for_anchor(&node.properties.name)
                    ),
                ));
            }
            NodeLabel::ExternalService => {
                known_names.push((
                    node.properties.name.clone(),
                    "./modules/external-services.md".to_string(),
                ));
            }
            NodeLabel::View | NodeLabel::PartialView => {
                if docs.read_bytes(Path::new("modules/views.md"))?.is_some() {
                    let anchor = sanitize_for_anchor(&node.properties.name);
                    known_names.push((
                        node.properties.name.clone(),
                        format!("./modules/views.md#{}", anchor),
                    ));
                }
            }
            NodeLabel::ViewModel => {
                if docs.read_bytes(Path::new("modules/views.md"))?.is_some() {
                    let anchor = sanitize_for_anchor(&node.properties.name);
                    known_names.push((
                        node.properties.name.clone(),
                        format!("./modules/views.md#{}", anchor),
                    ));
                }
            }
            _ => {}
        }
    }

    // Sort by length descending (longest match first, avoid partial matches)
    known_names.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

    // Filter out names shorter than 5 chars (too generic)
    known_names.retain(|(name, link)| {
        name.len() >= 5
            && docs_dir
                .join(
                    link.trim_start_matches("./")
                        .split('#')
                        .next()
                        .unwrap_or(""),
                )
                .is_file()
    });
    known_names.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

    // 2. Process each .md file
    let mut total_links = 0;
    let mut files_to_process: Vec<PathBuf> = Vec::new();
    // backlinks: target_stem -> vec[source_stems]
    let mut backlinks: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for category in [".", "modules", "processes"] {
        for name in docs.names(Path::new(category))? {
            let path = Path::new(category).join(name);
            if path.extension().is_some_and(|e| e == "md") {
                files_to_process.push(path);
            }
        }
    }

    files_to_process.sort();
    for file_path in &files_to_process {
        // Links are written as `./modules/X.md`, which only resolves from the
        // docs root: rebase them for pages living in `modules/` or `processes/`.
        let page_dir = file_path.parent();
        let modules_prefix = if page_dir == Some(Path::new("modules")) {
            "./"
        } else if page_dir == Some(Path::new("processes")) {
            "../modules/"
        } else {
            "./modules/"
        };
        let Some(content) = docs.read_text(file_path)? else {
            continue;
        };
        let mut modified = content.clone();
        let mut linked_names: HashSet<String> = HashSet::new();
        let mut page_links = 0;

        for (name, link) in &known_names {
            // Stored targets are relative to docs/, but inserted links must
            // resolve from the directory of the page containing them.
            let target = link
                .trim_start_matches("./")
                .split('#')
                .next()
                .unwrap_or("");
            if docs.read_bytes(Path::new(target))?.is_none() {
                continue;
            }
            // Skip if already linked on this page
            if linked_names.contains(name) {
                continue;
            }

            // Skip self-references (don't link to the current page)
            if link.contains(file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("")) {
                continue;
            }

            // Find FIRST whole-word occurrence that's not inside a code block,
            // heading, or existing link. The previous implementation used
            // `modified.find(name)` which matches substrings inside longer
            // identifiers — e.g. searching for "Product" in
            // "ProductCatalog shows..." matches at index 0 and produced the
            // broken output "[Product](./link.md)Catalog shows...". Walk
            // forward through every candidate position and accept only the
            // first one where the surrounding chars are NOT alphanumeric or
            // underscore.
            let bytes = modified.as_bytes();
            let name_bytes = name.as_bytes();
            let mut scan_from = 0usize;
            let mut found_idx: Option<usize> = None;
            while let Some(rel) = modified[scan_from..].find(name.as_str()) {
                let idx = scan_from + rel;
                let end = idx + name_bytes.len();
                let before_ok = idx == 0 || {
                    let prev = bytes[idx - 1];
                    !(prev.is_ascii_alphanumeric() || prev == b'_')
                };
                let after_ok = end >= bytes.len() || {
                    let next = bytes[end];
                    !(next.is_ascii_alphanumeric() || next == b'_')
                };
                let before = &modified[..idx];
                let line = before.rsplit('\n').next().unwrap_or("");
                let in_code = before.matches("```").count() % 2 == 1
                    || before.matches("~~~").count() % 2 == 1;
                let in_inline = line.matches('`').count() % 2 == 1;
                let in_link = line
                    .rfind('[')
                    .is_some_and(|open| line.rfind(']').map_or(true, |close| open > close))
                    || line
                        .rfind("](")
                        .is_some_and(|open| line.rfind(')').map_or(true, |close| open > close));
                let heading = line.trim_start().starts_with('#');
                let path_component = idx > 0 && matches!(bytes[idx - 1], b'/' | b'\\' | b'.')
                    || end < bytes.len() && matches!(bytes[end], b'/' | b'\\' | b'.');
                if before_ok
                    && after_ok
                    && !in_code
                    && !in_inline
                    && !in_link
                    && !heading
                    && !path_component
                {
                    found_idx = Some(idx);
                    break;
                }
                scan_from = idx + name_bytes.len();
                if scan_from >= modified.len() {
                    break;
                }
            }
            if let Some(idx) = found_idx {
                // Check context: skip if inside code block or already linked
                let before = &modified[..idx];

                let in_code = before.matches("```").count() % 2 == 1;
                // Inside `inline code` when the current line has an odd number
                // of backticks before the match — e.g. a file path such as
                // `src/Services/CompareService.cs`.
                let current_line = before.rsplit('\n').next().unwrap_or(before);
                let in_inline_code = current_line.matches('`').count() % 2 == 1;
                let in_link = before.ends_with('[') || before.ends_with("](");
                let in_heading = before.lines().last().is_some_and(|l| l.starts_with('#'));

                if !in_code && !in_inline_code && !in_link && !in_heading {
                    // Replace the found occurrence with a link
                    let page_link = match link.strip_prefix("./modules/") {
                        Some(rest) => format!("{modules_prefix}{rest}"),
                        None => link.clone(),
                    };
                    modified = format!(
                        "{}[{}]({}){}",
                        &modified[..idx],
                        name,
                        page_link,
                        &modified[idx + name.len()..]
                    );
                    linked_names.insert(name.clone());
                    page_links += 1;
                    // Record backlink: target_stem -> source_stem
                    let target_stem = link
                        .trim_start_matches("./modules/")
                        .trim_start_matches("./")
                        .trim_end_matches(".md")
                        .split('#')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    if !target_stem.is_empty() {
                        if let Some(source_stem) = file_path.file_stem().and_then(|s| s.to_str()) {
                            backlinks
                                .entry(target_stem)
                                .or_default()
                                .push(source_stem.to_string());
                        }
                    }
                }
            }
        }

        if page_links > 0 {
            docs.write_file(file_path, modified.as_bytes())?;
            total_links += page_links;
        }
    }

    // Write backlinks.json for the HTML site to embed
    if !backlinks.is_empty() {
        let json = serde_json::to_string_pretty(&backlinks)?;
        docs.write_file(Path::new("_meta/backlinks.json"), json.as_bytes())?;
    }

    Ok(total_links)
}

/// Convert a symbol name to a Markdown/HTML anchor slug:
/// lowercase, spaces and underscores replaced with `-`, non-alphanumeric stripped.
fn sanitize_for_anchor(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(all(test, unix))]
mod security_tests {
    use super::*;
    #[test]
    fn cross_references_do_not_read_foreign_markdown() {
        use std::{fs, os::unix::fs::symlink};
        let root = std::env::temp_dir().join(format!("ce-xref-{}", uuid::Uuid::new_v4()));
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("legit.md"), "# Legitimate").unwrap();
        fs::write(root.join("outside.md"), [0xff, 0xfe]).unwrap();
        symlink(root.join("outside.md"), docs.join("leak.md")).unwrap();
        let result = apply_cross_references(&docs, &KnowledgeGraph::new());
        fs::remove_dir_all(root).unwrap();
        assert!(result.is_ok(), "read the foreign non-UTF8 body: {result:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(name: &str) -> GraphNode {
        GraphNode {
            id: format!("Service:src/{name}.cs:{name}"),
            label: NodeLabel::Service,
            properties: NodeProperties {
                name: name.to_string(),
                file_path: format!("src/{name}.cs"),
                ..Default::default()
            },
        }
    }

    fn docs_with(pages: &[(&str, &str)]) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("code-explorer-xref-{}", uuid::Uuid::new_v4()));
        for (path, content) in pages {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().expect("parent")).expect("dir");
            std::fs::write(file, content).expect("page");
        }
        std::fs::create_dir_all(root.join("modules")).expect("modules dir");
        std::fs::write(root.join("modules/services.md"), "# Services\n").expect("link target");
        root
    }

    /// NexusFile's architecture.md showed
    /// `` `external/NexusDiff/src/Services/Compare/[CompareService](./modules/services.md#compareservice).cs` ``:
    /// the link was injected inside a file path written as inline code.
    #[test]
    fn names_inside_inline_code_are_left_alone() {
        let root = docs_with(&[(
            "architecture.md",
            "- `external/NexusDiff/src/Services/Compare/CompareService.cs`\n",
        )]);
        let mut graph = KnowledgeGraph::new();
        graph.add_node(service("CompareService"));

        apply_cross_references(&root, &graph).expect("cross refs");

        let page = std::fs::read_to_string(root.join("architecture.md")).expect("page");
        assert_eq!(
            page, "- `external/NexusDiff/src/Services/Compare/CompareService.cs`\n",
            "a link was injected into inline code"
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    /// All 116 (NexusFile) and 214 (PdfCommander) red `broken_link` issues of
    /// `validate-docs` were `./modules/X.md` links written into pages that
    /// already live in `modules/`.
    #[test]
    fn links_are_relative_to_the_page_that_holds_them() {
        let root = docs_with(&[
            ("overview.md", "Le DialogService ouvre les fenêtres.\n"),
            ("modules/ai.md", "Le DialogService ouvre les fenêtres.\n"),
            (
                "processes/process-open.md",
                "Le DialogService ouvre les fenêtres.\n",
            ),
        ]);
        let mut graph = KnowledgeGraph::new();
        graph.add_node(service("DialogService"));

        apply_cross_references(&root, &graph).expect("cross refs");

        for (page, link) in [
            ("overview.md", "(./modules/services.md#dialogservice)"),
            ("modules/ai.md", "(./services.md#dialogservice)"),
            (
                "processes/process-open.md",
                "(../modules/services.md#dialogservice)",
            ),
        ] {
            let text = std::fs::read_to_string(root.join(page)).expect("page");
            assert!(
                text.contains(link),
                "{page} should link {link}, got: {text}"
            );
        }
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn j1_cross_references_resolve_from_each_page_directory() {
        let dir = std::env::temp_dir().join(format!("ce-xref-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("modules")).unwrap();
        std::fs::create_dir_all(dir.join("processes")).unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "ExternalService:RemoteClient".into(),
            label: NodeLabel::ExternalService,
            properties: NodeProperties {
                name: "RemoteClient".into(),
                ..Default::default()
            },
        });
        std::fs::write(
            dir.join("modules/external-services.md"),
            "# External services\n",
        )
        .unwrap();
        for page in ["overview.md", "modules/orders.md", "processes/order.md"] {
            std::fs::write(dir.join(page), "# Page\n\nRemoteClient is used here.\n").unwrap();
        }
        apply_cross_references(&dir, &graph).unwrap();
        let result = ["overview.md", "modules/orders.md", "processes/order.md"].map(|page| {
            let text = std::fs::read_to_string(dir.join(page)).unwrap();
            let target = text.split("](").nth(1).unwrap().split(')').next().unwrap();
            (
                page,
                target.to_string(),
                dir.join(page).parent().unwrap().join(target).is_file(),
            )
        });
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            result.iter().all(|(_, _, exists)| *exists),
            "broken links: {result:?}"
        );
    }

    /// Cross-references only wrap names in links: they write no text of
    /// their own, so an English document stays English.
    #[test]
    fn cross_references_add_no_text_of_their_own_with_lang_en() {
        let _en = crate::commands::doc_lang::set(crate::commands::doc_lang::DocLang::En);
        let dir = std::env::temp_dir().join(format!("ce-xref-en-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("modules")).unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "ExternalService:RemoteClient".into(),
            label: NodeLabel::ExternalService,
            properties: NodeProperties {
                name: "RemoteClient".into(),
                ..Default::default()
            },
        });
        std::fs::write(
            dir.join("modules/external-services.md"),
            "# External services\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("overview.md"),
            "# Overview\n\nRemoteClient is called here.\n",
        )
        .unwrap();
        let links = apply_cross_references(&dir, &graph).unwrap();
        let text = std::fs::read_to_string(dir.join("overview.md")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(links, 1);
        assert_eq!(
            text,
            "# Overview\n\n[RemoteClient](./modules/external-services.md) is called here.\n"
        );
    }
}
#[cfg(test)]
mod regression_tests {
    use super::*;
    #[test]
    fn review_cross_refs_preserve_paths_and_resolve_from_modules() {
        let dir = std::env::temp_dir().join(format!("xref-regression-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("modules")).unwrap();
        std::fs::write(
            dir.join("modules/services.md"),
            "# Services\n## BillingService\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("modules/core.md"),
            "# Core\n`src/BillingService.cs`\nsrc/BillingService.cs\nBillingService does work.\n",
        )
        .unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "svc".into(),
            label: NodeLabel::Service,
            properties: NodeProperties {
                name: "BillingService".into(),
                file_path: "src/BillingService.cs".into(),
                ..Default::default()
            },
        });
        apply_cross_references(&dir, &graph).unwrap();
        let text = std::fs::read_to_string(dir.join("modules/core.md")).unwrap();
        assert!(
            text.contains("`src/BillingService.cs`"),
            "Corrupted source path: {text}"
        );
        assert!(
            text.lines().any(|line| line == "src/BillingService.cs"),
            "Bare path corrupted: {text}"
        );
        assert!(
            text.contains("[BillingService](./services.md#billingservice)"),
            "Bad relative link: {text}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
