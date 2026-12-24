//! The `generate` command: produces AI context files (AGENTS.md, wiki/, skills/) from the knowledge graph.

mod agent_skill;
mod agents;
mod analytics;
mod cross_ref;
mod deployment;
mod docs;
mod enrichment;
mod functional;
mod health;
mod html;
mod inject;
mod markdown;
mod pdf;
mod process_doc;
mod prompt_audit;
mod skills;
mod stack_evidence;
mod utils;
mod wiki;

pub(crate) use enrichment::{load_llm_config, load_llm_config_checked, test_enrichment};
pub(crate) use pdf::{print_html_to_pdf, render_standalone_html, StandaloneDoc};

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use colored::Colorize;
use tracing::info;

use code_explorer_core::documentation_dir::DocumentationDir;
use code_explorer_core::storage::repo_manager;
use code_explorer_db::snapshot;

use super::doc_lang::{self, DocLang};

// ─── Constants ──────────────────────────────────────────────────────────
const TARGET_CONTEXT: &str = "context";
const TARGET_AGENTS: &str = "agents";
const TARGET_AGENT_SKILL: &str = "agent-skill";
const TARGET_CODEX_SKILL: &str = "codex-skill";
const TARGET_CLAUDE_SKILL: &str = "claude-skill";
const TARGET_ASSISTANT_SKILL: &str = "assistant-skill";
const TARGET_WIKI: &str = "wiki";
const TARGET_SKILLS: &str = "skills";
const TARGET_DOCS: &str = "docs";
const TARGET_DOCX: &str = "docx";
const TARGET_HTML: &str = "html";
const TARGET_OBSIDIAN: &str = "obsidian";
const TARGET_PROCESS_DOC: &str = "process-doc";
const TARGET_PDF: &str = "pdf";
const TARGET_ALL: &str = "all";
const TARGET_INJECT: &str = "inject";

#[allow(clippy::too_many_arguments)]
pub fn run(
    what: &str,
    path: Option<&str>,
    output_dir: Option<&str>,
    enrich: bool,
    include_authors: bool,
    enrich_profile: &str,
    lang: &str,
    enrich_lang: Option<&str>,
    enrich_citations: bool,
    enrich_only: bool,
    retry_queue: bool,
    retry_at: Option<&str>,
    traces_dir: Option<&str>,
    input: Option<&str>,
    allow_external_ai: bool,
    enrich_token_budget: u64,
) -> Result<()> {
    // One language per document: every fixed text written below follows it,
    // and the LLM prose too unless --enrich-lang says otherwise.
    let doc_lang = DocLang::parse(lang)?;
    let _doc_lang = doc_lang::set(doc_lang);
    let enrich_lang = enrich_lang.unwrap_or(doc_lang.code());

    let enrich_options = enrichment::EnrichmentOptions {
        profile: enrich_profile,
        lang: enrich_lang,
        citations: enrich_citations,
    };
    let policy = enrichment::RunPolicy {
        allow_external_ai,
        token_budget: enrich_token_budget,
    };
    // Standalone PDF mode: no knowledge graph needed
    if what == TARGET_PDF {
        if let Some(input_path) = input {
            let input = Path::new(input_path);
            let output = if let Some(out_dir) = output_dir {
                let dir = std::path::PathBuf::from(out_dir);
                if input.is_dir() {
                    dir.join("documentation.pdf")
                } else {
                    dir.join(
                        input
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("output"),
                    )
                    .with_extension("pdf")
                }
            } else if input.is_dir() {
                input.join("documentation.pdf")
            } else {
                input.with_extension("pdf")
            };
            return pdf::generate_pdf_from_input(input, &output);
        }
        // Fall through to knowledge graph mode below
    }

    let repo_path = Path::new(path.unwrap_or(".")).canonicalize()?;
    let storage = crate::commands::utils::index_paths(&repo_path)?;
    repo_manager::ensure_storage_not_linked(&storage.storage_path)?;
    let snap_path = snapshot::snapshot_path(&storage.storage_path);
    let graph = snapshot::load_snapshot(&snap_path)?;

    info!("Generating {} for {}", what, repo_path.display());

    let default_docs_dir = repo_path.join(".codeexplorer").join("docs");
    if matches!(what, TARGET_OBSIDIAN | TARGET_ALL) {
        // Check before user_output_dir resolves links. Obsidian replaces a whole tree.
        if let Some(dir) = output_dir {
            let root = repo_manager::user_root(Path::new(dir))?;
            repo_manager::user_root(&root.join("obsidian_vault"))?;
        } else {
            repo_manager::check_deletion_path(&default_docs_dir.join("obsidian_vault"))?;
        }
    }
    let docs_dir = match output_dir {
        Some(dir) => user_output_dir(Path::new(dir))?,
        None => default_docs_dir,
    };

    match what {
        TARGET_CONTEXT | TARGET_AGENTS => publish_into_repo(&repo_path, |out| {
            agents::generate_agents_md(&graph, &repo_path, out)
        })?,
        TARGET_AGENT_SKILL | TARGET_CODEX_SKILL | TARGET_CLAUDE_SKILL | TARGET_ASSISTANT_SKILL => {
            publish_into_repo(&repo_path, |out| {
                agent_skill::generate_agent_skill(&graph, &repo_path, out)
            })?
        }
        TARGET_WIKI => {
            let wiki_dir = if output_dir.is_some() {
                docs_dir.clone()
            } else {
                repo_path.join("wiki")
            };
            publish_generated_docs(&wiki_dir, false, |staged| {
                wiki::generate_wiki(&graph, &repo_path, staged)
            })?;
            enrichment::run_enrichment_if_enabled(
                enrich,
                &graph,
                &repo_path,
                enrich_options,
                &wiki_dir,
                retry_at,
                &policy,
            )?;
        }
        TARGET_SKILLS => publish_into_repo(&repo_path, |out| {
            skills::generate_skills(&graph, &repo_path, out)
        })?,
        TARGET_DOCS => {
            regenerate_docs(
                &graph,
                &repo_path,
                &docs_dir,
                traces_dir.map(Path::new),
                include_authors,
            )?;
            enrichment::run_enrichment_if_enabled(
                enrich,
                &graph,
                &repo_path,
                enrich_options,
                &docs_dir,
                retry_at,
                &policy,
            )?;
            let xref_count = cross_ref::apply_cross_references(&docs_dir, &graph)?;
            if xref_count > 0 {
                println!(
                    "{} Cross-references: {} links added",
                    "OK".green(),
                    xref_count
                );
            }
            write_prompt_audit(
                &docs_dir,
                &repo_path,
                what,
                enrich,
                enrich_profile,
                enrich_lang,
                enrich_citations,
                enrich_only,
                retry_queue,
                retry_at,
                traces_dir.is_some(),
            )?;
        }
        TARGET_PROCESS_DOC => {
            publish_generated_docs(&docs_dir, false, |staged| {
                process_doc::generate_process_docs(
                    &graph,
                    &repo_path,
                    staged,
                    traces_dir.map(Path::new),
                )
                .map(|_| ())
            })?;
            enrichment::run_enrichment_if_enabled(
                enrich,
                &graph,
                &repo_path,
                enrich_options,
                &docs_dir,
                retry_at,
                &policy,
            )?;
            let xref_count = cross_ref::apply_cross_references(&docs_dir, &graph)?;
            if xref_count > 0 {
                println!(
                    "{} Cross-references: {} links added",
                    "OK".green(),
                    xref_count
                );
            }
            write_prompt_audit(
                &docs_dir,
                &repo_path,
                what,
                enrich,
                enrich_profile,
                enrich_lang,
                enrich_citations,
                enrich_only,
                retry_queue,
                retry_at,
                traces_dir.is_some(),
            )?;
        }
        TARGET_DOCX => {
            regenerate_docs(
                &graph,
                &repo_path,
                &docs_dir,
                traces_dir.map(Path::new),
                include_authors,
            )?;
            enrichment::run_enrichment_if_enabled(
                enrich,
                &graph,
                &repo_path,
                enrich_options,
                &docs_dir,
                retry_at,
                &policy,
            )?;
            let xref_count = cross_ref::apply_cross_references(&docs_dir, &graph)?;
            if xref_count > 0 {
                println!(
                    "{} Cross-references: {} links added",
                    "OK".green(),
                    xref_count
                );
            }
            write_prompt_audit(
                &docs_dir,
                &repo_path,
                what,
                enrich,
                enrich_profile,
                enrich_lang,
                enrich_citations,
                enrich_only,
                retry_queue,
                retry_at,
                traces_dir.is_some(),
            )?;
            let output_path = docs_dir.join("documentation.docx");
            let repo_name = repo_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Project");
            super::export_docx::export_docs_as_docx(&docs_dir, &output_path, repo_name)?;
            info!("Generated DOCX documentation at {}", output_path.display());
            println!("{} Generated DOCX: {}", "OK".green(), output_path.display());
        }
        TARGET_HTML => {
            if retry_queue {
                enrichment::run_enrichment_queue_only(
                    &graph,
                    &repo_path,
                    enrich_options,
                    &docs_dir,
                    retry_at,
                    &policy,
                )?;
            } else {
                if !enrich_only {
                    regenerate_docs(
                        &graph,
                        &repo_path,
                        &docs_dir,
                        traces_dir.map(Path::new),
                        include_authors,
                    )?;
                }
                enrichment::run_enrichment_if_enabled(
                    enrich,
                    &graph,
                    &repo_path,
                    enrich_options,
                    &docs_dir,
                    retry_at,
                    &policy,
                )?;
            }
            let xref_count = cross_ref::apply_cross_references(&docs_dir, &graph)?;
            if xref_count > 0 {
                println!(
                    "{} Cross-references: {} links added",
                    "OK".green(),
                    xref_count
                );
            }
            write_prompt_audit(
                &docs_dir,
                &repo_path,
                what,
                enrich,
                enrich_profile,
                enrich_lang,
                enrich_citations,
                enrich_only,
                retry_queue,
                retry_at,
                traces_dir.is_some(),
            )?;
            html::generate_html_site(&graph, &repo_path, &docs_dir)?;
        }
        TARGET_OBSIDIAN => {
            let communities = utils::collect_communities(&graph);
            let mut output_communities = std::collections::BTreeMap::new();
            for (id, info) in communities {
                output_communities.insert(
                    id,
                    code_explorer_output::obsidian::CommunityInfo {
                        label: info.label,
                        description: info.description,
                        member_ids: info.member_ids,
                    },
                );
            }
            code_explorer_output::obsidian::generate_obsidian_vault(
                &graph,
                &docs_dir,
                &output_communities,
            )?;
            println!(
                "{} Generated Obsidian Vault in {}",
                "OK".green(),
                docs_dir.join("obsidian_vault").display()
            );
        }
        TARGET_PDF => {
            regenerate_docs(
                &graph,
                &repo_path,
                &docs_dir,
                traces_dir.map(Path::new),
                include_authors,
            )?;
            enrichment::run_enrichment_if_enabled(
                enrich,
                &graph,
                &repo_path,
                enrich_options,
                &docs_dir,
                retry_at,
                &policy,
            )?;
            let xref_count = cross_ref::apply_cross_references(&docs_dir, &graph)?;
            if xref_count > 0 {
                println!(
                    "{} Cross-references: {} links added",
                    "OK".green(),
                    xref_count
                );
            }
            write_prompt_audit(
                &docs_dir,
                &repo_path,
                what,
                enrich,
                enrich_profile,
                enrich_lang,
                enrich_citations,
                enrich_only,
                retry_queue,
                retry_at,
                traces_dir.is_some(),
            )?;
            let output_path = docs_dir.join("documentation.pdf");
            let repo_name = repo_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Project");
            pdf::generate_pdf_from_docs(&docs_dir, &output_path, repo_name)?;
            info!("Generated PDF documentation at {}", output_path.display());
        }
        TARGET_ALL => {
            publish_into_repo(&repo_path, |out| {
                agents::generate_agents_md(&graph, &repo_path, out)?;
                agent_skill::generate_agent_skill(&graph, &repo_path, out)?;
                wiki::generate_wiki(&graph, &repo_path, &out.join("wiki"))?;
                skills::generate_skills(&graph, &repo_path, out)
            })?;
            regenerate_docs(
                &graph,
                &repo_path,
                &docs_dir,
                traces_dir.map(Path::new),
                include_authors,
            )?;
            enrichment::run_enrichment_if_enabled(
                enrich,
                &graph,
                &repo_path,
                enrich_options,
                &docs_dir,
                retry_at,
                &policy,
            )?;
            let xref_count = cross_ref::apply_cross_references(&docs_dir, &graph)?;
            if xref_count > 0 {
                println!(
                    "{} Cross-references: {} links added",
                    "OK".green(),
                    xref_count
                );
            }
            write_prompt_audit(
                &docs_dir,
                &repo_path,
                what,
                enrich,
                enrich_profile,
                enrich_lang,
                enrich_citations,
                enrich_only,
                retry_queue,
                retry_at,
                traces_dir.is_some(),
            )?;
            let output_path = docs_dir.join("documentation.docx");
            let repo_name = repo_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Project");
            super::export_docx::export_docs_as_docx(&docs_dir, &output_path, repo_name)?;
            info!("Generated DOCX documentation at {}", output_path.display());
            println!("{} Generated DOCX: {}", "OK".green(), output_path.display());
            html::generate_html_site(&graph, &repo_path, &docs_dir)?;

            let communities = utils::collect_communities(&graph);
            let mut output_communities = std::collections::BTreeMap::new();
            for (id, info) in communities {
                output_communities.insert(
                    id,
                    code_explorer_output::obsidian::CommunityInfo {
                        label: info.label,
                        description: info.description,
                        member_ids: info.member_ids,
                    },
                );
            }
            code_explorer_output::obsidian::generate_obsidian_vault(
                &graph,
                &docs_dir,
                &output_communities,
            )?;
            let pdf_path = docs_dir.join("documentation.pdf");
            pdf::generate_pdf_from_docs(&docs_dir, &pdf_path, repo_name)?;
            println!("{} Generated PDF: {}", "OK".green(), pdf_path.display());
        }
        TARGET_INJECT => {
            // Inject fragments from manifest into existing .md pages, then regenerate HTML
            let manifest_path = input
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| repo_path.join("inject.json"));
            println!("→ Injecting fragments from {} …", manifest_path.display());
            let count = inject::apply_inject(&docs_dir, &manifest_path)?;
            println!(
                "{} Injected {} fragment{}",
                "OK".green(),
                count,
                if count == 1 { "" } else { "s" }
            );
            // Regenerate HTML to reflect the new content
            let _repo_name = repo_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Project");
            html::generate_html_site(&graph, &repo_path, &docs_dir)?;
            let html_path = docs_dir.join("index.html");
            info!("Generated HTML documentation at {}", html_path.display());
            println!(
                "{} Generated HTML documentation: {}",
                "OK".green(),
                html_path.display()
            );
        }
        _ => {
            eprintln!(
                "Unknown target: {}. Use: context, agents, agent-skill, codex-skill, claude-skill, wiki, skills, docs, docx, pdf, html, obsidian, process-doc, inject, all",
                what
            );
        }
    }
    Ok(())
}

/// The output directory is the user's own choice: resolve links in it once,
/// so the confined writers below (which refuse any linked component) accept
/// a directory reached through, say, a linked home.
fn user_output_dir(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("Cannot create output directory {}", dir.display()))?;
    Ok(dir.canonicalize()?)
}

/// Fresh owner-only directory, removed on drop.
struct PrivateDir(PathBuf);

impl PrivateDir {
    fn new(prefix: &str) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&dir)
            .with_context(|| format!("Cannot create private directory {}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Build documentation pages in a fresh private directory, then publish them
/// beneath the retained descriptor of the documentation's parent. A
/// `.codeexplorer`, `docs` or `processes` that is (or becomes) a link is
/// refused or replaced, never followed. With `replace`, the previous tree is
/// swapped out and removed without following any link; otherwise the new
/// pages are added to it.
fn publish_generated_docs(
    docs_dir: &Path,
    replace: bool,
    build: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let (Some(parent), Some(name)) = (
        docs_dir.parent(),
        docs_dir.file_name().and_then(|n| n.to_str()),
    ) else {
        anyhow::bail!("Invalid documentation directory {}", docs_dir.display());
    };
    let parent_dir = DocumentationDir::open(parent).with_context(|| {
        format!(
            "Refusing to write documentation under {}: missing or linked directory",
            parent.display()
        )
    })?;
    let stage = PrivateDir::new("code-explorer-docs")?;
    let staged = stage.0.join(name);
    std::fs::create_dir(&staged)?;
    build(&staged)?;
    if replace {
        parent_dir.replace_tree(name, &staged)
    } else {
        parent_dir.merge_tree(name, &staged)
    }
    .with_context(|| format!("Cannot publish documentation to {}", docs_dir.display()))?;
    println!(
        "{} Documentation published to {}",
        "OK".green(),
        docs_dir.display()
    );
    Ok(())
}

/// Files generated into the working tree (`AGENTS.md`, `wiki/`, `skills/`,
/// `.codex/…`, `.agents/…`) are built in a private directory, then added
/// beneath the retained repository descriptor: a file planted as a link is
/// replaced, a directory planted as a link is refused, neither is followed.
fn publish_into_repo(repo_path: &Path, build: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let repo = DocumentationDir::open(repo_path).with_context(|| {
        format!(
            "Refusing to write into {}: missing or linked directory",
            repo_path.display()
        )
    })?;
    let stage = PrivateDir::new("code-explorer-out")?;
    build(&stage.0)?;
    repo.merge_into(&stage.0)
        .with_context(|| format!("Cannot write generated files into {}", repo_path.display()))?;
    Ok(())
}

/// Full regeneration: pages and process pages replace the previous tree.
fn regenerate_docs(
    graph: &code_explorer_core::graph::KnowledgeGraph,
    repo_path: &Path,
    docs_dir: &Path,
    traces_dir: Option<&Path>,
    include_authors: bool,
) -> Result<()> {
    publish_generated_docs(docs_dir, false, |staged| {
        docs::generate_docs(graph, repo_path, staged, include_authors)?;
        process_doc::generate_process_docs(graph, repo_path, staged, traces_dir).map(|_| ())
    })
}

#[allow(clippy::too_many_arguments)]
fn write_prompt_audit(
    docs_dir: &Path,
    repo_path: &Path,
    target: &str,
    enrich: bool,
    enrich_profile: &str,
    enrich_lang: &str,
    enrich_citations: bool,
    enrich_only: bool,
    retry_queue: bool,
    retry_at: Option<&str>,
    traces_enabled: bool,
) -> Result<()> {
    let repo_name = repo_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("repository");
    prompt_audit::write_prompt_audit(
        docs_dir,
        &prompt_audit::PromptAuditOptions {
            repo_name,
            target,
            enrich,
            enrich_profile,
            enrich_lang,
            enrich_citations,
            enrich_only,
            retry_queue,
            retry_at,
            traces_enabled,
        },
    )
}

/// Run exactly the same CLI path, capturing its display log into a JSON envelope.
/// --json changes presentation only; no alternate generator or early-success path.
pub fn run_json(path: Option<&str>, output_dir: Option<&str>, enrichment: bool) -> Result<()> {
    let args = std::env::args_os()
        .skip(1)
        .filter(|arg| arg != "--json")
        .collect::<Vec<_>>();
    use std::io::BufRead;
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .args(&args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let stderr = child.stderr.take().expect("piped stderr");
    // Stream the pre-send notice immediately, even while stdout is captured for JSON.
    let reader = std::thread::spawn(move || {
        let mut error = String::new();
        for line in std::io::BufReader::new(stderr)
            .lines()
            .map_while(std::result::Result::ok)
        {
            eprintln!("{}", line);
            error.push_str(&line);
            error.push('\n');
        }
        error
    });
    let output = child.wait_with_output()?;
    let log = String::from_utf8_lossy(&output.stdout);
    let error = reader.join().unwrap_or_default();
    // The manifest is the run result; per-page display messages are not statuses.
    let docs_dir = output_dir.map(std::path::PathBuf::from).unwrap_or_else(|| {
        std::path::PathBuf::from(path.unwrap_or(".")).join(".codeexplorer/docs")
    });
    let manifest = if enrichment {
        std::fs::read(docs_dir.join("_meta/enrichment.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    } else {
        None
    };
    let status = if !output.status.success() {
        "failed"
    } else {
        manifest
            .as_ref()
            .and_then(|m| m["status"].as_str())
            .unwrap_or("generated")
    };
    println!(
        "{}",
        serde_json::json!({"status":status,"exit_code":output.status.code().unwrap_or(1),"log":log,"error":error})
    );
    if !output.status.success() {
        std::process::exit(output.status.code().unwrap_or(1));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::html::strip_html_tags;
    use super::utils::*;

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(sanitize_filename("Hello World"), "hello_world");
        assert_eq!(sanitize_filename("CasesController"), "casescontroller");
        assert_eq!(sanitize_filename("a-b_c"), "a-b_c");
    }

    #[test]
    fn test_extract_params_from_content() {
        assert_eq!(
            extract_params_from_content("string id, int page", "test"),
            "`string` id, `int` page"
        );
        assert_eq!(extract_params_from_content("", "test"), "-");
        assert_eq!(
            extract_params_from_content("CaseRecord dossier", "test"),
            "`CaseRecord` dossier"
        );
    }

    #[test]
    fn test_strip_html_tags() {
        assert_eq!(strip_html_tags("<h1>Hello</h1><p>World</p>"), "Hello World");
        assert_eq!(strip_html_tags("no tags here"), "no tags here");
        assert_eq!(strip_html_tags("<a href='x'>link</a> text"), "link text");
        assert_eq!(strip_html_tags(""), "");
    }

    #[cfg(unix)]
    #[test]
    fn process_pages_are_never_written_through_a_linked_directory() {
        use code_explorer_core::graph::types::{GraphNode, NodeLabel, NodeProperties};
        let root = std::env::temp_dir().join(format!("ce-process-link-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let docs = repo.join(".codeexplorer/docs");
        let outside = root.join("outside");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, docs.join("processes")).unwrap();
        let mut graph = code_explorer_core::graph::KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "Process:checkout".to_string(),
            label: NodeLabel::Process,
            properties: NodeProperties {
                name: "Checkout".to_string(),
                step_count: Some(2),
                ..Default::default()
            },
        });

        let published = super::publish_generated_docs(&docs, false, |staged| {
            super::process_doc::generate_process_docs(&graph, &repo, staged, None).map(|_| ())
        });
        let outside_after: Vec<_> = std::fs::read_dir(&outside).unwrap().flatten().collect();
        let still_link = std::fs::symlink_metadata(docs.join("processes"))
            .unwrap()
            .file_type()
            .is_symlink();
        // Control: the former direct call writes through the same link.
        super::process_doc::generate_process_docs(&graph, &repo, &docs, None).unwrap();
        let old_way_wrote_outside = std::fs::read_dir(&outside).unwrap().next().is_some();
        let _ = std::fs::remove_dir_all(&root);

        assert!(old_way_wrote_outside, "the fixture must exercise the link");
        assert!(
            published.is_err(),
            "publishing through a linked processes/ must fail"
        );
        assert!(
            outside_after.is_empty(),
            "process pages written through the link"
        );
        assert!(still_link);
    }
}
