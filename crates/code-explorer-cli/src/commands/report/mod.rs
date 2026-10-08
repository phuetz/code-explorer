//! The `report` command.
//!
//! * Without `--audit`: the combined code health summary (hotspots + coupling
//!   + ownership + graph stats), as text or JSON.
//! * With `--audit` (implied by `--format html|md|pdf`): the consultant's audit
//!   report — scope, findings with `file:line` and the command that reproduces
//!   each, a "confirmés / à confirmer" section driven by an annotations file —
//!   as one self-contained printable HTML file (or Markdown, PDF, JSON).
//!
//! The HTML reuses the generator of `generate pdf` (cover page, table of
//! contents, print stylesheet); this command adds no second generator.

mod annotations;
mod audit;
mod render;
mod verify;

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use colored::Colorize;

use code_explorer_db::snapshot;

use super::generate::{print_html_to_pdf, render_standalone_html, StandaloneDoc};
use super::third_party::{summarize, GitFilter, ThirdPartyArgs};
use code_explorer_core::config::third_party::ThirdPartyPolicy;

/// Arguments of `code-explorer report`.
#[derive(Debug, Clone, Default)]
pub struct ReportArgs {
    pub path: Option<String>,
    /// `--json` (same as `--format json`).
    pub json: bool,
    /// `text` (default), `json`, `md`, `html` or `pdf`.
    pub format: Option<String>,
    /// Build the audit report even for text/json.
    pub audit: bool,
    /// File to write (audit); defaults to `rapport-audit-<depot>.<ext>`.
    pub output: Option<String>,
    /// Git window in days (audit: 365 by default).
    pub since: Option<u32>,
    /// Annotations file (default `.codeexplorer/audit-annotations.json`).
    pub annotations: Option<String>,
    /// `--include-third-party`, `--include-file`, `--exclude-file`.
    pub third_party: ThirdPartyArgs,
    /// `--redact-notes`: no web or e-mail address from the notes in the report.
    pub redact_notes: bool,
}

const AUDIT_CSS: &str = "
    td code, li code { word-break: break-all; }
    td:first-child code { white-space: nowrap; word-break: normal; }
    table { font-size: 8.5pt; }
    h3 { margin-top: 1.2em; }
";

pub fn run(args: ReportArgs) -> Result<()> {
    let format = args
        .format
        .clone()
        .unwrap_or_else(|| if args.json { "json" } else { "text" }.to_string());
    if !matches!(format.as_str(), "text" | "json" | "md" | "html" | "pdf") {
        bail!("Format inconnu « {format} » : text, json, md, html ou pdf");
    }
    let audit_mode = args.audit || matches!(format.as_str(), "md" | "html" | "pdf");
    if !audit_mode {
        return run_summary(args.path.as_deref(), format == "json", &args.third_party);
    }
    run_audit(&args, &format)
}

fn run_audit(args: &ReportArgs, format: &str) -> Result<()> {
    let repo_path = match &args.path {
        Some(p) => PathBuf::from(p)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(p)),
        None => std::env::current_dir()?,
    };
    let opts = audit::AuditOptions {
        since_days: args.since.unwrap_or(365),
        policy: args.third_party.policy(&repo_path)?,
        redact_notes: args.redact_notes,
        ..Default::default()
    };

    let explicit = args.annotations.as_ref().map(PathBuf::from);
    let ann_path = explicit
        .clone()
        .unwrap_or_else(|| annotations::default_path(&repo_path));
    let loaded = annotations::load(&ann_path)?;

    let audit = audit::collect(&repo_path, &opts, loaded.as_ref())?;

    // First pass: write an "all to confirm" skeleton the consultant can edit.
    let skeleton = {
        // Suspicions only (dead-code candidates, cycles): measured facts need
        // no verdict. Every candidate is in, not just the ones the report lists.
        let findings: Vec<(String, String)> = audit
            .all_findings()
            .iter()
            .filter(|f| f.status == "to_confirm")
            .map(|f| (f.id.clone(), format!("{} ({})", f.label, f.location)))
            .collect();
        annotations::skeleton(&audit.meta.commit, &findings)
    };
    let writes_document = matches!(format, "md" | "html" | "pdf");
    if loaded.is_none() && (writes_document || explicit.is_some()) {
        match annotations::write_skeleton(&ann_path, &skeleton) {
            Ok(true) => eprintln!(
                "{} squelette d'annotations écrit : {} (à éditer, relu à la prochaine génération)",
                "Info:".cyan().bold(),
                display_path(&ann_path, &repo_path)
            ),
            Ok(false) => {}
            Err(e) => eprintln!(
                "{} annotations non écrites : {e}",
                "Attention:".yellow().bold()
            ),
        }
    }

    if format == "json" || (format == "text" && args.audit) {
        let json = serde_json::to_string_pretty(&audit)?;
        return emit_text(&json, args.output.as_deref());
    }

    let md = render::to_markdown(&audit, loaded.is_none().then_some(&skeleton));
    if format == "md" {
        let out = output_path(args, &audit, "md");
        write_file(&out, &md)?;
        println!("{} rapport Markdown : {}", "OK".green(), out.display());
        return Ok(());
    }

    let title = format!("Audit de code — {}", audit.meta.repo_name);
    let version = format!("commit {}", audit.meta.commit_short);
    let author = format!("Code Explorer {}", audit.meta.tool_version);
    let html = render_standalone_html(
        &md,
        &StandaloneDoc {
            title: &title,
            subtitle: "Rapport d'audit, constats à confirmer par le consultant",
            version: &version,
            date: &audit.meta.generated_on,
            author: &author,
            brand: "AUDIT DE CODE",
            extra_css: AUDIT_CSS,
        },
    );
    // The promise is "nothing is loaded from the network", whatever the
    // annotations contain: links that slipped through become plain text.
    let html = scrub_external_links(&html);
    report_final_document(&html);
    if format == "html" {
        let out = output_path(args, &audit, "html");
        write_file(&out, &html)?;
        println!(
            "{} rapport HTML autonome : {} ({} Ko) — {}",
            "OK".green(),
            out.display(),
            html.len() / 1024,
            third_party_line(&audit)
        );
        return Ok(());
    }
    // pdf
    let out = output_path(args, &audit, "pdf");
    print_html_to_pdf(&html, &out)?;
    println!("{} rapport PDF : {}", "OK".green(), out.display());
    Ok(())
}

/// Last look at the document that will leave: addresses and e-mail addresses
/// that remain in its text come from the consultant's notes. Warn, on stderr.
fn report_final_document(html: &str) {
    let text = regex::Regex::new(r"<[^>]*>")
        .expect("static regex")
        .replace_all(html, " ");
    let urls = regex::Regex::new(r#"https?://[^\s<"']+"#)
        .expect("static regex")
        .find_iter(&text)
        .count();
    let emails =
        regex::Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}")
            .expect("static regex")
            .find_iter(&text)
            .count();
    if urls + emails > 0 {
        eprintln!(
            "{} contrôle du document final : {urls} adresse(s) web et {emails} adresse(s) e-mail dans le texte (notes du consultant) — à relire avant remise",
            "Attention:".yellow().bold()
        );
    }
}

/// Turn any `<a href="http…">text</a>` into `text` and drop any external
/// `src` / `href` attribute.
fn scrub_external_links(html: &str) -> String {
    use regex::Regex;
    let anchor = Regex::new(r#"(?is)<a\s[^>]*?href\s*=\s*["']?https?://[^>]*>(.*?)</a>"#)
        .expect("static regex");
    let attr = Regex::new(r#"(?i)\s(?:src|href|srcset)\s*=\s*["']?(?:https?:)?//[^\s>"']*["']?"#)
        .expect("static regex");
    let without_anchors = anchor.replace_all(html, "$1");
    attr.replace_all(&without_anchors, "").into_owned()
}

fn third_party_line(a: &audit::Audit) -> String {
    let n = a.scope.third_party_total;
    match (a.scope.third_party_included, n > 1) {
        (true, true) => format!("{n} fichiers tiers inclus"),
        (true, false) => format!("{n} fichier tiers inclus"),
        (false, true) => format!("{n} fichiers tiers exclus"),
        (false, false) => format!("{n} fichier tiers exclu"),
    }
}

fn display_path(p: &Path, repo: &Path) -> String {
    p.strip_prefix(repo)
        .map(|r| r.display().to_string())
        .unwrap_or_else(|_| p.display().to_string())
}

fn output_path(args: &ReportArgs, a: &audit::Audit, ext: &str) -> PathBuf {
    match &args.output {
        Some(o) => PathBuf::from(o),
        None => PathBuf::from(format!("rapport-audit-{}.{ext}", a.meta.repo_name)),
    }
}

fn write_file(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content).with_context(|| format!("écriture de {}", path.display()))
}

fn emit_text(text: &str, output: Option<&str>) -> Result<()> {
    match output {
        Some(o) => {
            write_file(Path::new(o), text)?;
            println!("{} {}", "OK".green(), o);
        }
        None => println!("{text}"),
    }
    Ok(())
}

// ─── Summary (the report that existed before the audit) ──────────────────

fn run_summary(path: Option<&str>, json: bool, third_party_args: &ThirdPartyArgs) -> Result<()> {
    let repo_path = if let Some(p) = path {
        std::path::PathBuf::from(p)
    } else {
        std::env::current_dir()?
    };

    // Load graph
    let storage_path = repo_path.join(".codeexplorer");
    let snap_path = storage_path.join("graph.bin");
    if !snap_path.exists() {
        println!(
            "{} No index found. Run 'code-explorer analyze' first.",
            "ERROR".red()
        );
        return Ok(());
    }

    let graph = snapshot::load_snapshot(&snap_path)
        .map_err(|e| anyhow::anyhow!("Failed to load graph: {}", e))?;
    // Third-party, minified and generated files are left out unless asked for.
    let policy: ThirdPartyPolicy = third_party_args.policy(&repo_path)?;
    let third_party = summarize(&graph, &policy);
    let filter = GitFilter::new(&repo_path, &policy);

    let node_count = graph.iter_nodes().count();
    let edge_count = graph.iter_relationships().count();
    let file_count = graph
        .iter_nodes()
        .filter(|n| n.label == code_explorer_core::graph::types::NodeLabel::File)
        .count();
    let density = if node_count > 0 {
        edge_count as f64 / node_count as f64
    } else {
        0.0
    };

    // Git analytics
    let hotspots_result = code_explorer_git::hotspots::analyze_hotspots(&repo_path, 90);
    // No git repository at all: there is nothing to grade, and a score computed
    // from empty lists would read as a perfect one.
    let history_available = hotspots_result.is_ok();
    let mut hotspots = hotspots_result.unwrap_or_default();
    hotspots.retain(|h| filter.keeps(&h.path));
    let mut couplings =
        code_explorer_git::coupling::analyze_coupling(&repo_path, 3, Some(180)).unwrap_or_default();
    couplings.retain(|c| filter.keeps(&c.file_a) && filter.keeps(&c.file_b));
    let mut ownerships =
        code_explorer_git::ownership::analyze_ownership(&repo_path).unwrap_or_default();
    ownerships.retain(|o| filter.keeps(&o.path));

    // Compute score (0-100); healthy projects score ~85-95
    let mut score: f64 = 100.0;

    // Penalize for high-churn hotspots
    let hot_files = hotspots.iter().filter(|h| h.score > 0.7).count();
    score -= (hot_files as f64) * 3.0;

    // Penalize for strong coupling
    let strong_couples = couplings
        .iter()
        .filter(|c| c.coupling_strength > 0.7)
        .count();
    score -= (strong_couples as f64) * 2.0;

    // Penalize for low ownership
    let orphan_files = ownerships.iter().filter(|o| o.ownership_pct < 50.0).count();
    score -= (orphan_files as f64) * 0.5;

    // Bonus for reasonable graph density
    if (1.0..=3.0).contains(&density) {
        score += 5.0;
    }

    // Round score to a whole number BEFORE deriving the grade, otherwise
    // `score as u32` (truncate toward zero) disagrees with the `{:.0}`
    // text format (round-half-to-even) at the grade boundaries — e.g.,
    // score = 89.9 would display as "90/100" but be graded as B because
    // `89.9 as u32 == 89`.
    let score = (score.clamp(0.0, 100.0)).round();
    let grade = if !history_available {
        "N/A"
    } else {
        match score as u32 {
            90..=100 => "A",
            75..=89 => "B",
            60..=74 => "C",
            40..=59 => "D",
            _ => "E",
        }
    };

    if json {
        let report = serde_json::json!({
            "score": if history_available { serde_json::json!(score) } else { serde_json::Value::Null },
            "grade": grade,
            "history_available": history_available,
            "third_party": {
                "included": third_party.included,
                "excluded_files": third_party.excluded_count(),
                "mention": third_party.mention(),
            },
            "graph": {
                "nodes": node_count,
                "edges": edge_count,
                "files": file_count,
                "density": (density * 10.0).round() / 10.0,
            },
            "hotspots": {
                "total": hotspots.len(),
                "high_risk": hot_files,
                "top5": hotspots.iter().take(5).map(|h| serde_json::json!({
                    "file": h.path,
                    "commits": h.commit_count,
                    "churn": h.churn,
                    "score": (h.score * 100.0).round() / 100.0,
                })).collect::<Vec<_>>(),
            },
            "coupling": {
                "total_pairs": couplings.len(),
                "strong": strong_couples,
                "top5": couplings.iter().take(5).map(|c| serde_json::json!({
                    "file_a": c.file_a,
                    "file_b": c.file_b,
                    "strength": (c.coupling_strength * 100.0).round() / 100.0,
                })).collect::<Vec<_>>(),
            },
            "ownership": {
                "total_files": ownerships.len(),
                "orphan_files": orphan_files,
            },
        });
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    // Text output
    println!();
    println!(
        "{}",
        "═══════════════════════════════════════════════════════════".cyan()
    );
    println!("  \u{1f4ca} Code Health Report");
    println!(
        "{}",
        "═══════════════════════════════════════════════════════════".cyan()
    );
    println!();

    let grade_colored = match grade {
        "A" => grade.green().bold(),
        "B" => grade.green(),
        "C" => grade.yellow(),
        "D" => grade.red(),
        _ => grade.red().bold(),
    };
    if history_available {
        println!("  Score: {} ({:.0}/100)", grade_colored, score);
    } else {
        println!(
            "  Score: {} (pas d'historique git : non évalué)",
            grade_colored
        );
    }
    println!("  {}", third_party.mention());
    println!();

    // Graph stats
    println!("  {} Graph", "─".repeat(20).dimmed());
    println!(
        "    Nodes: {}  |  Edges: {}  |  Files: {}  |  Density: {:.1}",
        node_count, edge_count, file_count, density
    );
    println!();

    // Hotspots
    println!("  {} Hotspots (90 days)", "─".repeat(20).dimmed());
    if hotspots.is_empty() {
        println!("    No git history available");
    } else {
        println!(
            "    {} files analyzed, {} high-risk files (score > 70%)",
            hotspots.len(),
            hot_files
        );
        for h in hotspots.iter().take(5) {
            let bar = "█".repeat((h.score * 10.0) as usize);
            println!(
                "    {} {:.0}%  {} ({} commits, churn {})",
                bar,
                h.score * 100.0,
                h.path.replace('\\', "/"),
                h.commit_count,
                h.churn
            );
        }
    }
    println!();

    // Coupling
    println!("  {} Temporal Coupling", "─".repeat(20).dimmed());
    if couplings.is_empty() {
        println!("    No coupling data available");
    } else {
        println!(
            "    {} pairs detected, {} highly coupled (>70%)",
            couplings.len(),
            strong_couples
        );
        for c in couplings.iter().take(5) {
            println!(
                "    {:.0}%  {} <-> {}",
                c.coupling_strength * 100.0,
                c.file_a.replace('\\', "/"),
                c.file_b.replace('\\', "/")
            );
        }
    }
    println!();

    // Ownership
    println!("  {} Ownership", "─".repeat(20).dimmed());
    if ownerships.is_empty() {
        println!("    No ownership data available");
    } else {
        println!(
            "    {} files analyzed, {} without clear ownership (<50%)",
            ownerships.len(),
            orphan_files
        );
        // Show top orphans
        let mut orphans: Vec<_> = ownerships
            .iter()
            .filter(|o| o.ownership_pct < 50.0)
            .collect();
        orphans.sort_by(|a, b| {
            a.ownership_pct
                .partial_cmp(&b.ownership_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for o in orphans.iter().take(5) {
            println!(
                "    {:.0}%  {} ({})",
                o.ownership_pct,
                o.path.replace('\\', "/"),
                o.primary_author
            );
        }
    }
    println!();
    println!(
        "{}",
        "═══════════════════════════════════════════════════════════".cyan()
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_links_become_plain_text() {
        let html = r##"<p>voir <a href="https://example.org/a.png" target="_blank">le schéma</a> et <img src="http://x/y.png"> ok</p><a href="#s1">interne</a>"##;
        let out = scrub_external_links(html);
        assert!(out.contains("voir le schéma et"), "{out}");
        assert!(!out.contains("http"), "{out}");
        assert!(
            out.contains(r##"<a href="#s1">interne</a>"##),
            "internal anchors stay: {out}"
        );
    }
}
