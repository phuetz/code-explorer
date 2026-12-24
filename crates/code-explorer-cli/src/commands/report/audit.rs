//! Data of the audit report: what the graph and the git history say, shaped
//! as findings a consultant can check one by one.
//!
//! [`build_audit`] is a pure function of its inputs (graph, git analytics,
//! options), so it is tested without a repository. [`collect`] does the I/O.
//!
//! Rules this module enforces on purpose:
//! * **no author name or email** reaches an [`Audit`] — ownership is
//!   aggregated into counts and distributions;
//! * **no absolute local path** either: the repository is named by its folder,
//!   and reproduction commands assume the repository root as working directory;
//! * every finding carries a stable id, a `file:line` location (file only for
//!   file-level facts) and a command that reproduces it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{bail, Result};
use serde::Serialize;

use code_explorer_core::config::third_party::{ThirdPartyIndex, ThirdPartyPolicy};
use code_explorer_core::graph::types::{GraphNode, NodeLabel, RelationshipType};
use code_explorer_core::graph::KnowledgeGraph;
use code_explorer_db::analytics::complexity::{
    get_complexity_filtered, ComplexityOptions, ComplexityReport,
};
use code_explorer_db::analytics::cycles::{find_cycles, CycleScope};
use code_explorer_git::types::{ChangeCoupling, FileHotspot, FileOwnership};

use super::annotations::{self, Annotation, AnnotationFile, Status};
use super::verify::{self, Freshness, Sources};
use crate::commands::third_party::{self, GitFilter, ThirdPartySummary};

// ─── Options ────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct AuditOptions {
    /// Git history window, in days.
    pub since_days: u32,
    /// What to do with proven third-party files, and the consultant's
    /// overrides.
    pub policy: ThirdPartyPolicy,
    /// Rows per section (hotspots, coupling, cycles, complexity).
    pub top: usize,
    /// Dead-code candidates listed in the report (the JSON has them all).
    pub dead_top: usize,
    /// Replace web and e-mail addresses in the consultant's notes by
    /// `(adresse retirée)` (`--redact-notes`).
    pub redact_notes: bool,
}

impl Default for AuditOptions {
    fn default() -> Self {
        Self {
            since_days: 365,
            policy: ThirdPartyPolicy::default(),
            top: 15,
            dead_top: 30,
            redact_notes: false,
        }
    }
}

// ─── Model ──────────────────────────────────────────────────────────────

/// What every finding has in common.
#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub id: String,
    /// Short human label (symbol, file, pair…).
    pub label: String,
    /// `path:line`, or `path` for a file-level fact.
    pub location: String,
    /// A command, run from the repository root, that shows this finding.
    pub repro: String,
    /// `confirmed`, `to_confirm`, `false_positive` or `measured`.
    pub status: String,
    pub status_fr: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryInfo {
    pub available: bool,
    pub shallow: bool,
    pub commits_total: u32,
    pub commits_in_window: u32,
    pub last_commit_date: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Meta {
    pub repo_name: String,
    pub commit: String,
    pub commit_short: String,
    pub commit_date: String,
    pub generated_on: String,
    pub tool_version: String,
    pub since_days: u32,
    pub uncommitted_changes: bool,
    /// The index was built at another commit than `commit`.
    pub index_commit_differs: bool,
    pub history: HistoryInfo,
}

/// Is the index still the code on disk?
#[derive(Debug, Clone, Serialize)]
pub struct IndexInfo {
    /// The digests of the indexing run were available.
    pub digests_available: bool,
    pub files_compared: usize,
    /// Files edited, replaced or deleted since indexing (first 20).
    pub modified_files: Vec<String>,
    pub modified_total: usize,
    /// Indexable files on disk that the indexing run never saw (first 20).
    /// The index is then incomplete: its call graph and its name counts miss
    /// them, so no proof is given until it is rebuilt.
    pub added_files: Vec<String>,
    pub added_total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Scope {
    pub files_analyzed: usize,
    pub test_files: usize,
    pub symbols: usize,
    pub languages: Vec<(String, usize)>,
    pub third_party_included: bool,
    pub third_party_total: usize,
    pub third_party_by_kind: BTreeMap<String, usize>,
    /// Every file left out, with its proof, so a reader can check each one.
    pub third_party_files: Vec<TaggedFile2>,
    /// Files set aside **automatically**, not yet validated by a person: they
    /// are out of every metric until someone confirms the exclusion.
    pub excluded_to_validate_total: usize,
    /// Symbols (classes, methods, functions) those files hold, absent from
    /// the metrics.
    pub excluded_to_validate_symbols: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaggedFile2 {
    pub path: String,
    pub kind: String,
    pub reason: String,
    /// `excluded_to_validate` (set aside by a hint, nobody confirmed it),
    /// `consultant_decision` (`--exclude-file`), or `included`
    /// (`--include-third-party`).
    pub status: String,
    /// Symbols the file holds, which the metrics do not count.
    pub symbols: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct HotItem {
    #[serde(flatten)]
    pub f: Finding,
    pub commits: u32,
    pub churn: u32,
    pub authors: u32,
    pub score: f64,
    pub last_modified: String,
    /// Most complex symbol of the file, when known: where to start reading.
    pub entry_point: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hotspots {
    pub available: bool,
    pub files_changed: usize,
    pub high_risk: usize,
    pub items: Vec<HotItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CycleItem {
    #[serde(flatten)]
    pub f: Finding,
    pub scope: String,
    pub length: usize,
    pub severity: String,
    /// `name (path:line)` for the first members.
    pub members: Vec<String>,
    /// Every edge was found in the caller's source and bears a unique name.
    pub verified: bool,
    /// What the sources showed: edges checked, and what could not be proven.
    pub verification: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cycles {
    pub call_cycles_total: usize,
    /// Of the listed cycles, those whose every edge the sources confirm.
    pub verified_listed: usize,
    /// One-node cycles: almost always an overload calling its sibling.
    pub self_calls: usize,
    pub imports_available: bool,
    pub import_cycles_total: usize,
    pub items: Vec<CycleItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CouplingItem {
    #[serde(flatten)]
    pub f: Finding,
    pub file_a: String,
    pub file_b: String,
    pub shared_commits: u32,
    pub strength: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Coupling {
    pub available: bool,
    pub pairs_total: usize,
    pub strong: usize,
    pub items: Vec<CouplingItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExposedItem {
    #[serde(flatten)]
    pub f: Finding,
    pub ownership_pct: f64,
    pub author_count: u32,
    pub commits: u32,
}

/// Ownership, aggregated. Holds counts and shares only — never a name.
#[derive(Debug, Clone, Serialize)]
pub struct Ownership {
    pub available: bool,
    pub files_analyzed: usize,
    /// Distinct author identities in the history (one person under two names
    /// counts twice).
    pub distinct_identities: usize,
    pub files_below_50: usize,
    pub files_at_least_80: usize,
    pub buckets: Vec<(String, usize)>,
    /// How many identities hold the main ownership of 80 % of the files.
    pub identities_for_80pct_of_files: usize,
    /// Hot files that one identity owns almost alone.
    pub exposed: Vec<ExposedItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeadItem {
    #[serde(flatten)]
    pub f: Finding,
    pub kind: String,
    pub module: String,
    /// Times the symbol's name appears in the code outside its own
    /// definitions (comments included). `Some(0)`: nothing else mentions it,
    /// the most likely candidates. `None`: sources not scanned.
    pub name_mentions: Option<u32>,
    /// `strong`, `medium`, `weak` or `unchecked` (see `verify`).
    pub evidence: String,
    pub evidence_fr: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeadCode {
    /// Candidates in production code (tests and third-party code left out).
    pub production_total: usize,
    /// Candidates whose name appears nowhere else in the code: the likeliest.
    pub name_not_cited: usize,
    /// Candidates whose name is cited elsewhere (delegate, override, interface
    /// call, reflection, or a call the index did not resolve): to check first.
    pub name_cited: usize,
    /// Private, unannotated, name cited nowhere else: what the sources can
    /// actually back.
    pub strong: usize,
    /// Name cited nowhere else, but public, overridden or annotated.
    pub medium: usize,
    pub in_test_paths: usize,
    pub by_module: Vec<(String, usize)>,
    /// Listed in the report.
    pub items: Vec<DeadItem>,
    /// Every production candidate, for the JSON export.
    pub all: Vec<DeadItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CplxItem {
    #[serde(flatten)]
    pub f: Finding,
    pub complexity: u32,
    pub severity: String,
    pub lines: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Complexity {
    pub measured: usize,
    pub avg: f64,
    pub p50: u32,
    pub p90: u32,
    pub p99: u32,
    pub max: u32,
    pub high_or_critical: usize,
    /// Constructors whose span swallows the class body (a known measuring
    /// error on primary constructors) — left out of the ranking.
    pub suspect_constructors_skipped: usize,
    pub items: Vec<CplxItem>,
    pub by_module: Vec<(String, f64, u32)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Action {
    pub priority: String,
    pub title: String,
    pub why: String,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnnotationState {
    /// Findings the annotations file gives a verdict on.
    pub applied: usize,
    /// Verdicts whose id matches no finding listed in this report.
    pub stale: usize,
    pub confirmed: usize,
    pub to_confirm: usize,
    pub false_positive: usize,
    /// Notes (the consultant's own text, shown as written) that contain a
    /// web address / an e-mail address: to reread before handing the report over.
    pub notes_with_url: usize,
    pub notes_with_email: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Audit {
    pub meta: Meta,
    pub index: IndexInfo,
    pub scope: Scope,
    pub hotspots: Hotspots,
    pub cycles: Cycles,
    pub coupling: Coupling,
    pub ownership: Ownership,
    pub dead_code: DeadCode,
    pub complexity: Complexity,
    pub actions: Vec<Action>,
    pub annotations: AnnotationState,
}

impl Audit {
    /// Every finding of the audit, including all dead-code candidates (the
    /// report lists only some): what annotations can give a verdict on.
    pub fn all_findings(&self) -> Vec<&Finding> {
        let mut out: Vec<&Finding> = Vec::new();
        out.extend(self.hotspots.items.iter().map(|i| &i.f));
        out.extend(self.cycles.items.iter().map(|i| &i.f));
        out.extend(self.coupling.items.iter().map(|i| &i.f));
        out.extend(self.ownership.exposed.iter().map(|i| &i.f));
        out.extend(self.dead_code.all.iter().map(|i| &i.f));
        out.extend(self.complexity.items.iter().map(|i| &i.f));
        out
    }

    /// Every finding listed in the report, in section order.
    #[cfg(test)]
    pub fn findings(&self) -> Vec<&Finding> {
        let mut out: Vec<&Finding> = Vec::new();
        out.extend(self.hotspots.items.iter().map(|i| &i.f));
        out.extend(self.cycles.items.iter().map(|i| &i.f));
        out.extend(self.coupling.items.iter().map(|i| &i.f));
        out.extend(self.ownership.exposed.iter().map(|i| &i.f));
        out.extend(self.dead_code.items.iter().map(|i| &i.f));
        out.extend(self.complexity.items.iter().map(|i| &i.f));
        out
    }
}

// ─── Inputs ─────────────────────────────────────────────────────────────

/// Everything [`build_audit`] needs, already loaded.
pub struct AuditInputs<'a> {
    pub graph: &'a KnowledgeGraph,
    pub third_party: &'a ThirdPartySummary,
    pub hotspots: Option<Vec<FileHotspot>>,
    pub couplings: Option<Vec<ChangeCoupling>>,
    pub ownerships: Option<Vec<FileOwnership>>,
    pub meta: Meta,
    pub annotations: Option<&'a AnnotationFile>,
    /// The audited repository's sources, for the evidence checks.
    pub sources: Option<Sources>,
    /// Occurrences of every identifier in the in-scope sources (see
    /// [`count_identifiers`]); `None` when the sources were not scanned.
    pub name_counts: Option<HashMap<String, u32>>,
}

// ─── Helpers ────────────────────────────────────────────────────────────

fn language_name(raw: &str) -> String {
    match raw {
        "csharp" => "C#",
        "cpp" => "C++",
        "javascript" => "JavaScript",
        "typescript" => "TypeScript",
        "php" => "PHP",
        "python" => "Python",
        "java" => "Java",
        "kotlin" => "Kotlin",
        "swift" => "Swift",
        "ruby" => "Ruby",
        "go" => "Go",
        "rust" => "Rust",
        "rattle" => "Rattle",
        "razor" => "Razor",
        "c" => "C",
        other => other,
    }
    .to_string()
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn norm(path: &str) -> String {
    path.replace('\\', "/")
}

/// Folders that only group projects: `src/Abc.Zebus.Directory` is the module,
/// not `src`.
const CONTAINER_DIRS: &[&str] = &[
    "src", "source", "sources", "lib", "libs", "app", "apps", "projects", "modules", "plugins",
    "tests", "test", "its", "samples", "tools",
];

/// The module of a file: its first folder, or the first two when the first
/// only groups projects (`src/<Project>`). Files at the root are `(racine)`.
pub fn module_of(path: &str) -> String {
    let n = norm(path);
    let parts: Vec<&str> = n.split('/').filter(|p| !p.is_empty()).collect();
    let dirs = &parts[..parts.len().saturating_sub(1)];
    match dirs {
        [] => "(racine)".to_string(),
        [first, second, ..] if CONTAINER_DIRS.contains(&first.to_ascii_lowercase().as_str()) => {
            format!("{first}/{second}")
        }
        [first, ..] => (*first).to_string(),
    }
}

/// A path that belongs to tests: a `Test(s)`/`Testing`/`Spec` folder or file
/// part, not any substring (`Latest.cs` is not a test).
pub fn is_test_path(path: &str) -> bool {
    let n = norm(path.split('#').next().unwrap_or(path));
    let segments: Vec<&str> = n.split('/').collect();
    let last = segments.len().saturating_sub(1);
    segments.iter().enumerate().any(|(i, seg)| {
        // Only the file name has an extension (`Abc.Zebus.Tests` is a folder).
        let stem = if i == last {
            seg.rsplit_once('.').map_or(*seg, |(s, _)| s)
        } else {
            *seg
        };
        let lower = stem.to_ascii_lowercase();
        // Whole tokens: `tests`, `Foo.Tests`, `foo_test`, `foo-spec`.
        let token_hit = lower.split(['.', '_', '-', ' ']).any(|t| {
            matches!(
                t,
                "test" | "tests" | "testing" | "spec" | "specs" | "__tests__"
            )
        });
        // CamelCase suffix: `OrdersTests`, `FooTest`, `Abc.Zebus.Testing`.
        let camel_hit = ["Tests", "Test", "Testing"].iter().any(|suffix| {
            stem.strip_suffix(suffix)
                .and_then(|head| head.chars().last())
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        });
        token_hit || camel_hit
    })
}

fn status_of(
    measured: bool,
    id: &str,
    ann: &HashMap<String, Annotation>,
) -> (String, String, String) {
    if let Some(a) = ann.get(id) {
        let code = match a.status {
            Status::Confirmed => "confirmed",
            Status::ToConfirm => "to_confirm",
            Status::FalsePositive => "false_positive",
        };
        return (
            code.to_string(),
            a.status.label_fr().to_string(),
            a.note.clone(),
        );
    }
    if measured {
        ("measured".into(), "mesuré".into(), String::new())
    } else {
        // A suspicion nobody has checked yet.
        (
            "to_confirm".into(),
            Status::ToConfirm.label_fr().into(),
            String::new(),
        )
    }
}

fn finding(
    prefix: &str,
    key: &str,
    label: String,
    location: String,
    repro: String,
    measured: bool,
    ann: &HashMap<String, Annotation>,
) -> Finding {
    let id = annotations::stable_id(prefix, key);
    let (status, status_fr, note) = status_of(measured, &id, ann);
    Finding {
        id,
        label,
        location,
        repro,
        status,
        status_fr,
        note,
    }
}

fn cypher_symbol_repro(file: &str, name: &str, dead_only: bool) -> String {
    let cond = if dead_only {
        "n.isDeadCandidate = true AND "
    } else {
        ""
    };
    if file.contains('\'') || name.contains('\'') {
        return "code-explorer cypher \"MATCH (n) WHERE n.isDeadCandidate = true RETURN n.filePath, n.name, n.startLine\"".to_string();
    }
    let ret = if dead_only {
        "n.startLine"
    } else {
        "n.startLine, n.complexity"
    };
    format!(
        "code-explorer cypher \"MATCH (n) WHERE {cond}n.filePath = '{file}' AND n.name = '{name}' RETURN {ret}\""
    )
}

fn node_loc(n: &GraphNode) -> String {
    let path = norm(&n.properties.file_path);
    match n.properties.start_line {
        Some(l) => format!("{path}:{l}"),
        None => path,
    }
}

/// Constructors whose [start, end] span contains another symbol of the same
/// file: the extractor took the class body for the constructor body (known on
/// C# primary constructors), so their complexity is meaningless.
fn suspect_constructors(graph: &KnowledgeGraph) -> HashSet<String> {
    let mut by_file: HashMap<&str, Vec<&GraphNode>> = HashMap::new();
    for n in graph.iter_nodes() {
        if matches!(
            n.label,
            NodeLabel::Method | NodeLabel::Function | NodeLabel::Constructor
        ) {
            by_file.entry(&n.properties.file_path).or_default().push(n);
        }
    }
    let mut out = HashSet::new();
    for nodes in by_file.values() {
        for c in nodes.iter().filter(|n| n.label == NodeLabel::Constructor) {
            let (Some(s), Some(e)) = (c.properties.start_line, c.properties.end_line) else {
                continue;
            };
            let swallows = nodes.iter().any(|o| {
                o.id != c.id
                    && o.label != NodeLabel::Constructor
                    && o.properties.start_line.is_some_and(|l| l > s && l <= e)
            });
            if swallows {
                out.insert(c.id.clone());
            }
        }
    }
    out
}

// ─── Build ──────────────────────────────────────────────────────────────

pub fn build_audit(inputs: AuditInputs<'_>, opts: &AuditOptions) -> Audit {
    let graph = inputs.graph;
    let index = ThirdPartyIndex::from_graph(graph, &opts.policy);
    let in_scope = |path: &str| !index.is_third_party(path);

    let empty = AnnotationFile {
        version: annotations::SCHEMA_VERSION,
        commit: String::new(),
        annotations: Vec::new(),
    };
    let mut ann = annotations::by_id(inputs.annotations.unwrap_or(&empty));
    if opts.redact_notes {
        for a in ann.values_mut() {
            a.note = redact_addresses(&a.note);
        }
    }

    // Scope ---------------------------------------------------------------
    let mut languages: BTreeMap<String, usize> = BTreeMap::new();
    let mut files_analyzed = 0usize;
    let mut test_files = 0usize;
    for n in graph.iter_nodes().filter(|n| n.label == NodeLabel::File) {
        if !in_scope(&n.properties.file_path) {
            continue;
        }
        files_analyzed += 1;
        if is_test_path(&n.properties.file_path) {
            test_files += 1;
        }
        if let Some(lang) = n.properties.language {
            *languages
                .entry(language_name(&lang.to_string()))
                .or_insert(0) += 1;
        }
    }
    let mut languages: Vec<(String, usize)> = languages.into_iter().collect();
    languages.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let symbols = graph
        .iter_nodes()
        .filter(|n| {
            matches!(
                n.label,
                NodeLabel::Method | NodeLabel::Function | NodeLabel::Constructor | NodeLabel::Class
            )
        })
        .filter(|n| in_scope(&n.properties.file_path))
        .count();
    let tp = inputs.third_party;
    let mut symbols_by_file: HashMap<&str, usize> = HashMap::new();
    for n in graph.iter_nodes().filter(|n| {
        matches!(
            n.label,
            NodeLabel::Method | NodeLabel::Function | NodeLabel::Constructor | NodeLabel::Class
        )
    }) {
        *symbols_by_file
            .entry(n.properties.file_path.as_str())
            .or_insert(0) += 1;
    }
    let third_party_files: Vec<TaggedFile2> = tp
        .files
        .iter()
        .map(|f| TaggedFile2 {
            path: f.path.clone(),
            kind: f.kind.as_str().to_string(),
            reason: f.reason.clone(),
            status: if tp.included {
                "included"
            } else if f.kind.as_str() == "declared" {
                "consultant_decision"
            } else {
                "excluded_to_validate"
            }
            .to_string(),
            symbols: symbols_by_file.get(f.path.as_str()).copied().unwrap_or(0),
        })
        .collect();
    let to_validate = third_party_files
        .iter()
        .filter(|f| f.status == "excluded_to_validate");
    let excluded_to_validate_total = to_validate.clone().count();
    let excluded_to_validate_symbols = to_validate.map(|f| f.symbols).sum();
    let scope = Scope {
        files_analyzed,
        test_files,
        symbols,
        languages,
        third_party_included: tp.included,
        third_party_total: tp.files.len(),
        third_party_by_kind: tp
            .count_by_kind()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        third_party_files,
        excluded_to_validate_total,
        excluded_to_validate_symbols,
    };

    // Complexity (production code only) ------------------------------------
    let suspects = suspect_constructors(graph);
    let suspects_in_scope = suspects
        .iter()
        .filter(|id| {
            graph.get_node(id).is_some_and(|n| {
                in_scope(&n.properties.file_path) && !is_test_path(&n.properties.file_path)
            })
        })
        .count();
    let cplx_report: ComplexityReport = get_complexity_filtered(
        graph,
        ComplexityOptions {
            threshold: 0,
            top_n: 200,
        },
        |n| {
            in_scope(&n.properties.file_path)
                && !is_test_path(&n.properties.file_path)
                && !suspects.contains(&n.id)
        },
    );
    let cplx_items: Vec<CplxItem> = cplx_report
        .top_symbols
        .iter()
        .filter(|s| s.complexity > 10)
        .take(opts.top)
        .map(|s| {
            let loc = match s.start_line {
                Some(l) => format!("{}:{l}", norm(&s.file_path)),
                None => norm(&s.file_path),
            };
            let f = finding(
                "CPX",
                &s.node_id,
                s.name.clone(),
                loc,
                cypher_symbol_repro(&s.file_path, &s.name, false),
                true,
                &ann,
            );
            let lines = s
                .start_line
                .zip(s.end_line)
                .map(|(a, b)| b.saturating_sub(a) + 1);
            CplxItem {
                f,
                complexity: s.complexity,
                severity: s.severity.clone(),
                lines,
            }
        })
        .collect();
    let complexity = Complexity {
        measured: cplx_report.measured_symbols,
        avg: (cplx_report.avg_complexity * 10.0).round() / 10.0,
        p50: cplx_report.p50,
        p90: cplx_report.p90,
        p99: cplx_report.p99,
        max: cplx_report.max_complexity,
        high_or_critical: cplx_report.severity_counts.high + cplx_report.severity_counts.critical,
        suspect_constructors_skipped: suspects_in_scope,
        items: cplx_items,
        by_module: cplx_report
            .by_module
            .iter()
            .filter(|m| m.symbol_count >= 5)
            .take(8)
            .map(|m| {
                (
                    m.module.clone(),
                    (m.avg_complexity * 10.0).round() / 10.0,
                    m.max_complexity,
                )
            })
            .collect(),
    };
    // Where to start reading a file: its most complex symbol.
    let mut top_symbol_of_file: HashMap<String, String> = HashMap::new();
    for s in &cplx_report.top_symbols {
        top_symbol_of_file
            .entry(norm(&s.file_path))
            .or_insert_with(|| match s.start_line {
                Some(l) => format!("{} (ligne {l}, complexité {})", s.name, s.complexity),
                None => format!("{} (complexité {})", s.name, s.complexity),
            });
    }

    // Hotspots ------------------------------------------------------------
    let hot_available = inputs.hotspots.is_some();
    let hot_all: Vec<FileHotspot> = inputs.hotspots.unwrap_or_default();
    // One commit is not "hot": a hotspot needs a file touched at least twice.
    let hot_items: Vec<HotItem> = hot_all
        .iter()
        .filter(|h| h.commit_count >= 2)
        .take(opts.top)
        .map(|h| {
            let path = norm(&h.path);
            HotItem {
                f: finding(
                    "HOT",
                    &path,
                    path.clone(),
                    path.clone(),
                    format!(
                        "git log --since='{} days ago' --oneline --no-merges -- {} | wc -l",
                        opts.since_days,
                        sh_quote(&path)
                    ),
                    true,
                    &ann,
                ),
                commits: h.commit_count,
                churn: h.churn,
                authors: h.author_count,
                score: (h.score * 100.0).round() / 100.0,
                last_modified: h.last_modified.chars().take(10).collect(),
                entry_point: top_symbol_of_file.get(&path).cloned(),
            }
        })
        .collect();
    let hotspots = Hotspots {
        available: hot_available,
        files_changed: hot_all.len(),
        high_risk: hot_all
            .iter()
            .filter(|h| h.score > 0.7 && h.commit_count >= 2)
            .count(),
        items: hot_items,
    };

    // Coupling ------------------------------------------------------------
    let cpl_available = inputs.couplings.is_some();
    let cpl_all = inputs.couplings.unwrap_or_default();
    let cpl_items: Vec<CouplingItem> = cpl_all
        .iter()
        .take(opts.top)
        .map(|c| {
            let (a, b) = (norm(&c.file_a), norm(&c.file_b));
            CouplingItem {
                f: finding(
                    "CPL",
                    &format!("{a}|{b}"),
                    format!("{a} ↔ {b}"),
                    a.clone(),
                    format!(
                        "code-explorer coupling --since {} --min 3 --json   # chercher la paire {} / {}",
                        opts.since_days, a, b
                    ),
                    true,
                    &ann,
                ),
                file_a: a,
                file_b: b,
                shared_commits: c.shared_commits,
                strength: (c.coupling_strength * 100.0).round() / 100.0,
            }
        })
        .collect();
    let coupling = Coupling {
        available: cpl_available,
        pairs_total: cpl_all.len(),
        strong: cpl_all.iter().filter(|c| c.coupling_strength > 0.7).count(),
        items: cpl_items,
    };

    // Ownership (aggregated; no name leaves this block) ---------------------
    let own_available = inputs.ownerships.is_some();
    let own_all = inputs.ownerships.unwrap_or_default();
    let mut identities: HashSet<&str> = HashSet::new();
    let mut primary_counts: HashMap<&str, usize> = HashMap::new();
    for o in &own_all {
        for a in &o.authors {
            identities.insert(a.name.as_str());
        }
        *primary_counts.entry(o.primary_author.as_str()).or_insert(0) += 1;
    }
    let mut counts: Vec<usize> = primary_counts.values().copied().collect();
    counts.sort_unstable_by(|a, b| b.cmp(a));
    let target = (own_all.len() as f64 * 0.8).ceil() as usize;
    let (mut acc, mut needed) = (0usize, 0usize);
    for c in &counts {
        if acc >= target {
            break;
        }
        acc += c;
        needed += 1;
    }
    let bucket = |lo: f64, hi: f64| {
        own_all
            .iter()
            .filter(|o| o.ownership_pct >= lo && o.ownership_pct < hi)
            .count()
    };
    let commits_of: HashMap<String, u32> = hot_all
        .iter()
        .map(|h| (norm(&h.path), h.commit_count))
        .collect();
    let mut exposed: Vec<ExposedItem> = own_all
        .iter()
        .filter(|o| o.ownership_pct >= 90.0)
        .filter_map(|o| {
            let path = norm(&o.path);
            let commits = *commits_of.get(&path)?;
            (commits >= 3).then_some((path, o, commits))
        })
        .map(|(path, o, commits)| ExposedItem {
            f: finding(
                "OWN",
                &path,
                path.clone(),
                path.clone(),
                format!("code-explorer ownership --json   # lire l'entrée {path} (le rapport n'en reprend aucun nom)"),
                true,
                &ann,
            ),
            ownership_pct: (o.ownership_pct * 10.0).round() / 10.0,
            author_count: o.author_count,
            commits,
        })
        .collect();
    exposed.sort_by(|a, b| {
        b.commits
            .cmp(&a.commits)
            .then_with(|| a.f.location.cmp(&b.f.location))
    });
    exposed.truncate(opts.top.min(10));
    let ownership = Ownership {
        available: own_available,
        files_analyzed: own_all.len(),
        distinct_identities: identities.len(),
        files_below_50: own_all.iter().filter(|o| o.ownership_pct < 50.0).count(),
        files_at_least_80: own_all.iter().filter(|o| o.ownership_pct >= 80.0).count(),
        buckets: vec![
            ("90 % et plus".into(), bucket(90.0, f64::MAX)),
            ("70 à 89 %".into(), bucket(70.0, 90.0)),
            ("50 à 69 %".into(), bucket(50.0, 70.0)),
            ("moins de 50 %".into(), bucket(0.0, 50.0)),
        ],
        identities_for_80pct_of_files: needed,
        exposed,
    };

    // Cycles --------------------------------------------------------------
    let imports_available = graph
        .iter_relationships()
        .any(|r| r.rel_type == RelationshipType::Imports);
    let all_calls = find_cycles(graph, CycleScope::Calls);
    let call_cycles: Vec<_> = all_calls
        .into_iter()
        .filter(|c| c.file_paths.iter().any(|p| in_scope(p)))
        .collect();
    let self_calls = call_cycles.iter().filter(|c| c.length == 1).count();
    let import_cycles: Vec<_> = find_cycles(graph, CycleScope::Imports)
        .into_iter()
        .filter(|c| c.file_paths.iter().any(|p| in_scope(p)))
        .collect();
    // How many methods bear each name: an edge to a name shared by several
    // methods cannot be trusted.
    let mut same_name: HashMap<String, usize> = HashMap::new();
    for n in graph.iter_nodes().filter(|n| {
        matches!(
            n.label,
            NodeLabel::Method | NodeLabel::Function | NodeLabel::Constructor
        )
    }) {
        *same_name.entry(n.properties.name.clone()).or_insert(0) += 1;
    }
    // The class that holds each method: a call is only proven to land on a
    // method if its receiver is that class.
    let mut classes: HashMap<String, String> = HashMap::new();
    for rel in graph
        .iter_relationships()
        .filter(|r| r.rel_type == RelationshipType::HasMethod)
    {
        if let Some(class) = graph.get_node(&rel.source_id) {
            classes.insert(rel.target_id.clone(), class.properties.name.clone());
        }
    }
    // Every type of the code base: a direct call only proves its target when
    // the caller's class and all its bases are types of the code base.
    let mut types = verify::TypeIndex::default();
    for n in graph.iter_nodes().filter(|n| {
        matches!(
            n.label,
            NodeLabel::Class
                | NodeLabel::Struct
                | NodeLabel::Interface
                | NodeLabel::Record
                | NodeLabel::Enum
                | NodeLabel::Delegate
                | NodeLabel::Trait
        )
    }) {
        types.add(
            &n.properties.name,
            verify::TypeDecl {
                file: n.properties.file_path.clone(),
                line: n.properties.start_line.unwrap_or(0),
                interface: n.label == NodeLabel::Interface,
            },
        );
    }
    let mut cycle_items: Vec<CycleItem> = Vec::new();
    for (scope_name, list) in [("calls", &call_cycles), ("imports", &import_cycles)] {
        for c in list.iter().filter(|c| c.length >= 2) {
            let mut ids = c.nodes.clone();
            ids.sort();
            let members: Vec<String> = c
                .nodes
                .iter()
                .take(6)
                .map(|id| match graph.get_node(id) {
                    Some(n) => format!("{} ({})", n.properties.name, node_loc(n)),
                    None => id.clone(),
                })
                .collect();
            let first_loc = c
                .nodes
                .first()
                .and_then(|id| graph.get_node(id))
                .map(node_loc)
                .unwrap_or_default();
            let (verified, verification) = verify_cycle(
                graph,
                inputs.sources.as_ref(),
                &c.nodes,
                &same_name,
                &classes,
                &types,
            );
            cycle_items.push(CycleItem {
                f: finding(
                    "CYC",
                    &format!("{scope_name}:{}", ids.join("|")),
                    format!("cycle de {} éléments ({scope_name})", c.length),
                    first_loc,
                    "code-explorer report --audit --format json   # clé cycles ; ou l'outil MCP find_cycles".to_string(),
                    false,
                    &ann,
                ),
                scope: scope_name.to_string(),
                length: c.length,
                severity: c.severity.clone(),
                members,
                verified,
                verification,
            });
        }
    }
    // Verified cycles first: they are the ones worth a consultant's time.
    cycle_items.sort_by_key(|c| !c.verified);
    let cycles_listed: Vec<CycleItem> = cycle_items.into_iter().take(opts.top).collect();
    let cycles = Cycles {
        verified_listed: cycles_listed.iter().filter(|c| c.verified).count(),
        call_cycles_total: call_cycles.len() - self_calls,
        self_calls,
        imports_available,
        import_cycles_total: import_cycles.len(),
        items: cycles_listed,
    };

    // Dead code -----------------------------------------------------------
    let mut prod: Vec<&GraphNode> = Vec::new();
    let mut in_test_paths = 0usize;
    for n in graph
        .iter_nodes()
        // A static unknown is a review candidate, never proof of dead code.
        .filter(|n| {
            n.properties.is_dead_candidate == Some(true)
                || n.properties.liveness_status.as_deref() == Some("unknown")
        })
        .filter(|n| in_scope(&n.properties.file_path))
    {
        if is_test_path(&n.properties.file_path) {
            in_test_paths += 1;
        } else {
            prod.push(n);
        }
    }
    prod.sort_by(|a, b| {
        norm(&a.properties.file_path)
            .cmp(&norm(&b.properties.file_path))
            .then_with(|| a.properties.start_line.cmp(&b.properties.start_line))
            .then_with(|| a.id.cmp(&b.id))
    });
    // Definitions per name, to tell "cited elsewhere" from "only defined here".
    let mut defs: HashMap<&str, u32> = HashMap::new();
    for n in graph.iter_nodes().filter(|n| {
        matches!(
            n.label,
            NodeLabel::Method
                | NodeLabel::Function
                | NodeLabel::Constructor
                | NodeLabel::Class
                | NodeLabel::Interface
                | NodeLabel::Struct
                | NodeLabel::Enum
        ) && in_scope(&n.properties.file_path)
    }) {
        *defs.entry(n.properties.name.as_str()).or_insert(0) += 1;
    }
    let name_counts = inputs.name_counts.as_ref();
    let sources = inputs.sources.as_ref();
    let to_item = |n: &GraphNode| {
        let mentions = name_counts.map(|c| {
            let seen = c.get(&n.properties.name).copied().unwrap_or(0);
            seen.saturating_sub(defs.get(n.properties.name.as_str()).copied().unwrap_or(0))
        });
        let decl = sources.and_then(|s| {
            verify::declaration_of(s, &n.properties.file_path, n.properties.start_line?)
        });
        // A file edited since the indexing: the graph says nothing reliable.
        // A file added since leaves the call graph and the name counts
        // incomplete: nothing proves "no one mentions this".
        let fresh = sources.is_none_or(|s| {
            s.freshness(&n.properties.file_path) == Freshness::Current && s.added_files().is_empty()
        });
        let evidence = if fresh {
            verify::dead_evidence(mentions, decl)
        } else {
            verify::DeadEvidence::Unchecked
        };
        DeadItem {
            name_mentions: mentions,
            evidence: evidence.as_str().to_string(),
            evidence_fr: evidence.label_fr().to_string(),
            f: finding(
                "DED",
                &n.id,
                n.properties.name.clone(),
                node_loc(n),
                cypher_symbol_repro(&n.properties.file_path, &n.properties.name, true),
                false,
                &ann,
            ),
            kind: n.label.as_str().to_string(),
            module: module_of(&n.properties.file_path),
        }
    };
    let all: Vec<DeadItem> = prod.iter().map(|n| to_item(n)).collect();
    let mut by_module_map: BTreeMap<String, usize> = BTreeMap::new();
    for i in &all {
        *by_module_map.entry(i.module.clone()).or_insert(0) += 1;
    }
    let mut by_module: Vec<(String, usize)> = by_module_map.into_iter().collect();
    by_module.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    // The best-evidenced first, then the rest; a few per module, biggest
    // modules first, so the list is representative.
    let mut listed: Vec<DeadItem> = Vec::new();
    for tier in ["strong", "medium", "weak", "unchecked"] {
        let pool: Vec<&DeadItem> = all.iter().filter(|i| i.evidence == tier).collect();
        let mut round = 0usize;
        while listed.len() < opts.dead_top {
            let mut added = false;
            for (module, _) in &by_module {
                if listed.len() >= opts.dead_top {
                    break;
                }
                if let Some(item) = pool.iter().filter(|i| &i.module == module).nth(round) {
                    listed.push((*item).clone());
                    added = true;
                }
            }
            if !added {
                break;
            }
            round += 1;
        }
    }
    let name_not_cited = all.iter().filter(|i| i.name_mentions == Some(0)).count();
    let name_cited = all
        .iter()
        .filter(|i| i.name_mentions.is_some_and(|m| m > 0))
        .count();
    let strong = all.iter().filter(|i| i.evidence == "strong").count();
    let medium = all.iter().filter(|i| i.evidence == "medium").count();
    let dead_code = DeadCode {
        strong,
        medium,
        name_not_cited,
        name_cited,
        production_total: all.len(),
        in_test_paths,
        by_module: by_module.into_iter().take(10).collect(),
        items: listed,
        all,
    };

    // Annotation bookkeeping -------------------------------------------------
    let index_report = inputs
        .sources
        .as_ref()
        .map_or_else(verify::IndexReport::default, Sources::index_report);
    let mut audit = Audit {
        index: IndexInfo {
            digests_available: index_report.digests_available,
            files_compared: index_report.compared,
            modified_total: index_report.modified.len(),
            modified_files: index_report.modified.iter().take(20).cloned().collect(),
            added_total: index_report.added.len(),
            added_files: index_report.added.iter().take(20).cloned().collect(),
        },
        meta: inputs.meta,
        scope,
        hotspots,
        cycles,
        coupling,
        ownership,
        dead_code,
        complexity,
        actions: Vec::new(),
        annotations: AnnotationState {
            applied: 0,
            stale: 0,
            confirmed: 0,
            to_confirm: 0,
            false_positive: 0,
            notes_with_url: 0,
            notes_with_email: 0,
        },
    };
    audit.actions = build_actions(&audit);
    let every_id: HashSet<&str> = audit.all_findings().iter().map(|f| f.id.as_str()).collect();
    let stale = ann
        .keys()
        .filter(|k| !every_id.contains(k.as_str()))
        .count();
    let (mut c, mut t, mut fp, mut applied) = (0, 0, 0, 0);
    for f in audit.all_findings() {
        if ann.contains_key(&f.id) {
            applied += 1;
        }
        match f.status.as_str() {
            "confirmed" => c += 1,
            "false_positive" => fp += 1,
            "to_confirm" => t += 1,
            _ => {}
        }
    }
    let shown_notes = audit
        .all_findings()
        .into_iter()
        .map(|f| f.note.as_str())
        .filter(|n| !n.is_empty())
        .collect::<Vec<_>>();
    audit.annotations = AnnotationState {
        applied,
        stale,
        confirmed: c,
        to_confirm: t,
        false_positive: fp,
        notes_with_url: shown_notes.iter().filter(|n| has_url(n)).count(),
        notes_with_email: shown_notes.iter().filter(|n| has_email(n)).count(),
    };
    audit
}

/// Check every edge of a call cycle against the sources. A cycle is
/// "verified" only if each edge is a direct call between two methods of one
/// C# class whose hierarchy is read, with a unique callee name (see
/// `verify::verify_edge`); otherwise the text says what could not be proven.
fn verify_cycle(
    graph: &KnowledgeGraph,
    sources: Option<&Sources>,
    nodes: &[String],
    same_name: &HashMap<String, usize>,
    classes: &HashMap<String, String>,
    types: &verify::TypeIndex,
) -> (bool, String) {
    let Some(sources) = sources else {
        return (false, "sources non lues : cycle non vérifié".to_string());
    };
    if !sources.added_files().is_empty() {
        return (
            false,
            format!(
                "suspect : {} fichier(s) ajouté(s) depuis l'indexation (index incomplet) ; relancer `code-explorer analyze`",
                sources.added_files().len()
            ),
        );
    }
    let members: HashSet<&str> = nodes.iter().map(String::as_str).collect();
    let mut checked = 0usize;
    let mut problems: Vec<String> = Vec::new();
    for rel in graph.iter_relationships().filter(|r| {
        r.rel_type == RelationshipType::Calls
            && members.contains(r.source_id.as_str())
            && members.contains(r.target_id.as_str())
    }) {
        let (Some(caller), Some(callee)) = (
            graph.get_node(&rel.source_id),
            graph.get_node(&rel.target_id),
        ) else {
            continue;
        };
        checked += 1;
        let same = same_name.get(&callee.properties.name).copied().unwrap_or(1);
        let class_of = |id: &str| classes.get(id).map(String::as_str);
        if let Some(p) = verify::verify_edge(
            sources,
            caller,
            callee,
            same,
            verify::ClassInfo {
                caller: class_of(&rel.source_id),
                callee: class_of(&rel.target_id),
                types,
            },
        )
        .problem()
        {
            problems.push(p);
        }
    }
    if checked == 0 {
        return (false, "aucune arête d'appel à vérifier".to_string());
    }
    if problems.is_empty() {
        (
            true,
            format!("{checked} arêtes retrouvées dans le code : appels directs entre méthodes d'une même classe C#, hiérarchie lue dans le dépôt, noms uniques"),
        )
    } else {
        let shown: Vec<String> = problems.iter().take(2).cloned().collect();
        (
            false,
            format!(
                "suspect : {} arête(s) sur {checked} non prouvée(s) — {}",
                problems.len(),
                shown.join(" ; ")
            ),
        )
    }
}

/// The plan, from findings the consultant has not rejected: an item
/// annotated `false_positive` never appears in it, and an action left with no
/// item disappears.
/// The text of a note with every web and e-mail address replaced by
/// `(adresse retirée)`. Names typed as plain words cannot be told apart from
/// other words: they are not touched.
pub fn redact_addresses(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            if has_url(word) || has_email(word) {
                "(adresse retirée)"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A web address in free text.
pub fn has_url(text: &str) -> bool {
    text.contains("://") || text.to_ascii_lowercase().contains("www.")
}

/// An e-mail address in free text (`x@y.tld`).
pub fn has_email(text: &str) -> bool {
    text.split_whitespace().any(|t| {
        t.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain
                    .trim_end_matches(|c: char| !c.is_alphanumeric())
                    .split_once('.')
                    .is_some_and(|(h, tld)| !h.is_empty() && tld.len() >= 2)
        })
    })
}

fn build_actions(a: &Audit) -> Vec<Action> {
    let live = |f: &Finding| f.status != "false_positive";
    let ids = |items: Vec<&Finding>| -> Vec<String> {
        items
            .into_iter()
            .filter(|f| live(f))
            .take(5)
            .map(|f| f.id.clone())
            .collect()
    };
    let mut out = Vec::new();

    // Hot AND complex files come first: that is where a change costs most.
    let hot = ids(a
        .hotspots
        .items
        .iter()
        .filter(|h| h.entry_point.is_some())
        .map(|h| &h.f)
        .collect());
    if !hot.is_empty() {
        out.push(Action {
            priority: "P1".into(),
            title: "Sécuriser les fichiers à la fois très modifiés et complexes".into(),
            why: "Ces fichiers changent souvent et contiennent des fonctions complexes : c'est là qu'une modification coûte le plus et casse le plus. Écrire des tests de caractérisation avant tout remaniement.".into(),
            refs: hot,
        });
    }

    // Cycles. "Verified" proves the cycle exists in the code, never that it is
    // a defect: a deliberate recursion (tree walk, recursive delete) is one.
    let verified = ids(a
        .cycles
        .items
        .iter()
        .filter(|c| c.verified)
        .map(|c| &c.f)
        .collect());
    let suspect = ids(a
        .cycles
        .items
        .iter()
        .filter(|c| !c.verified)
        .map(|c| &c.f)
        .collect());
    if !verified.is_empty() {
        out.push(Action {
            priority: "P3".into(),
            title: "Décider du sort des cycles dont les appels sont retrouvés dans le code".into(),
            why: "Chaque arête de ces cycles est un appel direct (sans récepteur) entre deux méthodes d'une même classe C#, dans un même fichier, dont la classe et toutes les classes de base sont lues dans le dépôt, avec un nom de cible unique. Aucun appel par variable, champ, propriété, `this`, nom de classe ou vers une autre classe n'est compté ici. Lire le code avant de conclure que le cycle existe : ce n'est pas un défaut en soi (une récursion voulue est normale) ; rompre le cycle seulement s'il n'est pas voulu, et annoter « faux positif » les récursions voulues pour les sortir du plan.".into(),
            refs: verified,
        });
    }
    if !suspect.is_empty() {
        out.push(Action {
            priority: "P3".into(),
            title: "Relire les cycles suspects avant d'en tirer une conclusion".into(),
            why: "Ces cycles ne sont pas prouvés par le code : l'index confond souvent des méthodes de même nom, ou le fichier a changé depuis l'indexation. Relire les lignes indiquées avant toute décision.".into(),
            refs: suspect,
        });
    }

    // Dead code: only what the sources back; everything else is a suspicion.
    let strong = ids(a
        .dead_code
        .items
        .iter()
        .filter(|d| d.evidence == "strong")
        .map(|d| &d.f)
        .collect());
    if !strong.is_empty() {
        out.push(Action {
            priority: "P2".into(),
            title: "Examiner les candidats au code mort à preuve forte".into(),
            why: format!(
                "{} candidats sont privés, sans attribut, et leur nom n'apparaît nulle part ailleurs dans le code : ce sont les seuls que le code étaye. Les {} autres candidats sont des suspicions (API publique, implémentation d'interface, nom cité ailleurs) à ne pas supprimer sans vérification.",
                a.dead_code.strong,
                a.dead_code.production_total - a.dead_code.strong
            ),
            refs: strong,
        });
    } else if a.dead_code.production_total > 0 {
        out.push(Action {
            priority: "P3".into(),
            title: "Ne rien supprimer sur la seule foi des candidats au code mort".into(),
            why: format!(
                "{} candidats, aucun à preuve forte{} : chacun peut être appelé par un délégué, une interface, la réflexion ou un framework. Les vérifier un à un avant tout retrait (fichier d'annotations).",
                a.dead_code.production_total,
                if a.dead_code.strong > 0 {
                    " retenu (ceux à preuve forte ont été écartés par annotation)"
                } else {
                    ""
                }
            ),
            refs: ids(a.dead_code.items.iter().map(|d| &d.f).collect()),
        });
    }

    let critical = ids(a
        .complexity
        .items
        .iter()
        .filter(|i| i.complexity > 20)
        .map(|i| &i.f)
        .collect());
    if !critical.is_empty() {
        out.push(Action {
            priority: "P2".into(),
            title: "Découper les fonctions de complexité critique (> 20)".into(),
            why: "Une complexité cyclomatique supérieure à 20 rend une fonction difficile à tester et à relire.".into(),
            refs: critical,
        });
    }
    let coupled = ids(a.coupling.items.iter().map(|c| &c.f).collect());
    if a.coupling.strong > 0 && !coupled.is_empty() {
        out.push(Action {
            priority: "P3".into(),
            title: "Traiter les couplages temporels forts".into(),
            why: "Des fichiers qui changent presque toujours ensemble cachent souvent une dépendance non exprimée dans le code : la rendre explicite (même module, interface commune) ou la documenter.".into(),
            refs: coupled,
        });
    }
    let exposed = ids(a.ownership.exposed.iter().map(|e| &e.f).collect());
    if !exposed.is_empty() {
        out.push(Action {
            priority: "P3".into(),
            title: "Partager la connaissance des fichiers à propriétaire unique".into(),
            why: "Des fichiers très modifiés sont écrits presque entièrement par une seule personne : organiser des relectures croisées et de la documentation sur ces fichiers.".into(),
            refs: exposed,
        });
    }
    if a.scope.excluded_to_validate_total > 0 {
        out.push(Action {
            priority: "P2".into(),
            title: "Valider les fichiers exclus automatiquement du périmètre".into(),
            why: format!(
                "{} fichier(s), {} symbole(s), sont absents de toutes les métriques parce qu'un indice lexical les a fait écarter (annexe B). Aucune personne ne l'a confirmé : relire la liste avec le client, remettre un fichier maison par `--include-file`, confirmer le reste par `--exclude-file`. Les exclure de la même façon dans les autres outils (analyse statique, couverture) n'a de sens qu'après cette validation.",
                a.scope.excluded_to_validate_total, a.scope.excluded_to_validate_symbols
            ),
            refs: Vec::new(),
        });
    }
    out
}

// ─── I/O ────────────────────────────────────────────────────────────────

fn git_out(repo: &Path, args: &[&str]) -> Option<String> {
    let out = code_explorer_core::storage::git::command(repo)
        .args(args)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn git_meta(repo: &Path, since_days: u32, index_commit: Option<&str>) -> Meta {
    let head = git_out(repo, &["rev-parse", "HEAD"]);
    let available = head.is_some();
    let commit = head
        .clone()
        .unwrap_or_else(|| "(pas d'historique git)".to_string());
    let commit_date = git_out(repo, &["log", "-1", "--format=%cs"]).unwrap_or_default();
    let commits_total = git_out(repo, &["rev-list", "--count", "HEAD"])
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let commits_in_window = git_out(
        repo,
        &[
            "rev-list",
            "--count",
            &format!("--since={since_days} days ago"),
            "HEAD",
        ],
    )
    .and_then(|s| s.parse().ok())
    .unwrap_or(0);
    let shallow =
        git_out(repo, &["rev-parse", "--is-shallow-repository"]).as_deref() == Some("true");
    let dirty = git_out(repo, &["status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|s| !s.is_empty());
    let repo_name = repo
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "depot".to_string());
    Meta {
        repo_name,
        commit_short: commit.chars().take(10).collect(),
        index_commit_differs: match (index_commit, &head) {
            (Some(i), Some(h)) => i != h,
            _ => false,
        },
        commit,
        commit_date: commit_date.clone(),
        generated_on: chrono::Local::now().format("%Y-%m-%d").to_string(),
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        since_days,
        uncommitted_changes: dirty,
        history: HistoryInfo {
            available,
            shallow,
            commits_total,
            commits_in_window,
            last_commit_date: commit_date,
        },
    }
}

fn index_commit(repo: &Path) -> Option<String> {
    let text =
        std::fs::read_to_string(crate::commands::utils::index_paths(repo).ok()?.meta_path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("lastCommit")?.as_str().map(str::to_string)
}

/// Occurrences of each identifier in the in-scope source files of the graph
/// (comments and strings included: a mention is a mention). Files over 2 MB
/// are skipped.
pub fn count_identifiers(
    repo_path: &Path,
    graph: &KnowledgeGraph,
    in_scope: &dyn Fn(&str) -> bool,
) -> HashMap<String, u32> {
    let mut counts: HashMap<String, u32> = HashMap::new();
    for n in graph.iter_nodes().filter(|n| n.label == NodeLabel::File) {
        let path = &n.properties.file_path;
        if n.properties.language.is_none() || !in_scope(path) {
            continue;
        }
        let full = repo_path.join(path);
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        if meta.len() > 2 * 1024 * 1024 {
            continue;
        }
        let Ok(bytes) = std::fs::read(&full) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut word = String::new();
        for c in text.chars().chain(std::iter::once(' ')) {
            if c.is_alphanumeric() || c == '_' {
                word.push(c);
            } else if !word.is_empty() {
                if word.starts_with(|c: char| !c.is_ascii_digit()) {
                    *counts.entry(std::mem::take(&mut word)).or_insert(0) += 1;
                } else {
                    word.clear();
                }
            }
        }
    }
    counts
}

/// Load the index and the git analytics of `repo_path` and build the audit.
pub fn collect(
    repo_path: &Path,
    opts: &AuditOptions,
    annotations: Option<&AnnotationFile>,
) -> Result<Audit> {
    let Some(mut graph) = third_party::load_graph(repo_path) else {
        bail!("Aucun index trouvé. Lancer d'abord : code-explorer analyze");
    };
    let tp = third_party::apply(&mut graph, &opts.policy);
    let filter = GitFilter::new(repo_path, &opts.policy);

    let hotspots = code_explorer_git::hotspots::analyze_hotspots(repo_path, opts.since_days)
        .ok()
        .map(|mut v| {
            v.retain(|h| filter.keeps(&h.path));
            v
        });
    let couplings =
        code_explorer_git::coupling::analyze_coupling(repo_path, 3, Some(opts.since_days))
            .ok()
            .map(|mut v| {
                v.retain(|c| filter.keeps(&c.file_a) && filter.keeps(&c.file_b));
                v
            });
    let ownerships = code_explorer_git::ownership::analyze_ownership(repo_path)
        .ok()
        .map(|mut v| {
            v.retain(|o| filter.keeps(&o.path));
            v
        });
    let meta = git_meta(
        repo_path,
        opts.since_days,
        index_commit(repo_path).as_deref(),
    );
    let index = ThirdPartyIndex::from_graph(&graph, &opts.policy);
    let name_counts = Some(count_identifiers(repo_path, &graph, &|p: &str| {
        !index.is_third_party(p)
    }));
    Ok(build_audit(
        AuditInputs {
            graph: &graph,
            third_party: &tp,
            hotspots,
            couplings,
            ownerships,
            meta,
            annotations,
            name_counts,
            sources: Some({
                let sources = Sources::from_dir(repo_path);
                match third_party::load_index_digests(repo_path) {
                    Some(digests) => {
                        // What the indexer would walk today, to spot additions.
                        // Exclusions are the repository's own (config files);
                        // flags given to `analyze` are not recorded.
                        let current =
                            code_explorer_ingest::phases::structure::list_indexable_files(
                                repo_path,
                                &code_explorer_core::config::exclusions::ExclusionRules::for_repo(
                                    repo_path,
                                ),
                            )
                            .unwrap_or_default();
                        sources
                            .with_index_digests(digests)
                            .with_current_files(&current)
                    }
                    None => sources,
                }
            }),
        },
        opts,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use code_explorer_core::graph::types::{GraphRelationship, NodeProperties};
    use code_explorer_git::types::AuthorContribution;

    fn node(label: NodeLabel, path: &str, name: &str, line: u32, cc: Option<u32>) -> GraphNode {
        GraphNode {
            id: format!("{}:{path}:{name}", label.as_str()),
            label,
            properties: NodeProperties {
                name: name.to_string(),
                file_path: path.to_string(),
                start_line: Some(line),
                end_line: Some(line + 10),
                complexity: cc,
                ..Default::default()
            },
        }
    }

    /// A `File` node the indexer tagged, with its proof.
    fn proven(mut n: GraphNode, kind: &str) -> GraphNode {
        n.properties.third_party = Some(kind.to_string());
        n.properties.third_party_reason = Some("preuve de test".to_string());
        n
    }

    fn dead(mut n: GraphNode) -> GraphNode {
        n.properties.is_dead_candidate = Some(true);
        n
    }

    fn meta() -> Meta {
        Meta {
            repo_name: "demo".into(),
            commit: "a".repeat(40),
            commit_short: "aaaaaaaaaa".into(),
            commit_date: "2026-10-01".into(),
            generated_on: "2026-10-08".into(),
            tool_version: "0.0.0".into(),
            since_days: 365,
            uncommitted_changes: false,
            index_commit_differs: false,
            history: HistoryInfo {
                available: true,
                shallow: false,
                commits_total: 10,
                commits_in_window: 10,
                last_commit_date: "2026-10-01".into(),
            },
        }
    }

    fn contribution(name: &str, pct: f64) -> AuthorContribution {
        AuthorContribution {
            name: name.into(),
            email: format!("{}@example.invalid", name.to_lowercase().replace(' ', ".")),
            commits: 3,
            pct,
        }
    }

    fn ownership(path: &str, who: &str, pct: f64) -> FileOwnership {
        FileOwnership {
            path: path.into(),
            primary_author: who.into(),
            ownership_pct: pct,
            author_count: 2,
            authors: vec![
                contribution(who, pct),
                contribution("Autre Personne", 100.0 - pct),
            ],
        }
    }

    fn sample_graph() -> KnowledgeGraph {
        let mut g = KnowledgeGraph::new();
        g.add_node(node(NodeLabel::File, "src/Orders.cs", "Orders.cs", 1, None));
        g.add_node(proven(
            node(
                NodeLabel::File,
                "Scripts/jquery-1.10.2.js",
                "jquery.js",
                1,
                None,
            ),
            "vendored",
        ));
        g.add_node(proven(
            node(
                NodeLabel::File,
                "src/Orders.Designer.cs",
                "Orders.Designer.cs",
                1,
                None,
            ),
            "generated",
        ));
        g.add_node(node(
            NodeLabel::File,
            "tests/OrdersTests.cs",
            "OrdersTests.cs",
            1,
            None,
        ));
        g.add_node(node(
            NodeLabel::Method,
            "src/Orders.cs",
            "Compute",
            10,
            Some(25),
        ));
        g.add_node(dead(node(
            NodeLabel::Method,
            "src/Orders.cs",
            "Legacy",
            60,
            Some(3),
        )));
        g.add_node(dead(node(
            NodeLabel::Function,
            "Scripts/jquery-1.10.2.js",
            "Callbacks",
            5,
            Some(80),
        )));
        g.add_node(dead(node(
            NodeLabel::Method,
            "tests/OrdersTests.cs",
            "Helper",
            5,
            Some(2),
        )));
        // A primary constructor whose span swallows the class body.
        g.add_node(node(
            NodeLabel::Constructor,
            "src/Orders.cs",
            "Orders",
            1,
            Some(60),
        ));
        // Two methods calling each other: a call cycle.
        g.add_node(node(
            NodeLabel::Method,
            "src/Orders.cs",
            "Ping",
            70,
            Some(2),
        ));
        g.add_node(node(
            NodeLabel::Method,
            "src/Orders.cs",
            "Pong",
            80,
            Some(2),
        ));
        for (a, b) in [("Ping", "Pong"), ("Pong", "Ping")] {
            g.add_relationship(GraphRelationship {
                id: format!("calls_{a}_{b}"),
                source_id: format!("Method:src/Orders.cs:{a}"),
                target_id: format!("Method:src/Orders.cs:{b}"),
                rel_type: RelationshipType::Calls,
                confidence: 1.0,
                reason: "test".into(),
                step: None,
            });
        }
        g
    }

    fn build(g: &KnowledgeGraph, include: bool) -> Audit {
        let policy = ThirdPartyPolicy {
            include_all: include,
            ..Default::default()
        };
        let tp = crate::commands::third_party::summarize(g, &policy);
        build_audit(
            AuditInputs {
                graph: g,
                third_party: &tp,
                hotspots: Some(vec![FileHotspot {
                    path: "src/Orders.cs".into(),
                    commit_count: 12,
                    lines_added: 100,
                    lines_removed: 40,
                    churn: 140,
                    score: 1.0,
                    last_modified: "2026-09-30T10:00:00+02:00".into(),
                    author_count: 2,
                }]),
                couplings: Some(vec![ChangeCoupling {
                    file_a: "src/Orders.cs".into(),
                    file_b: "src/Orders.Designer.cs".into(),
                    shared_commits: 8,
                    coupling_strength: 0.8,
                }]),
                ownerships: Some(vec![
                    ownership("src/Orders.cs", "Jean Dupont", 95.0),
                    ownership("src/Other.cs", "Marie Curie", 40.0),
                ]),
                meta: meta(),
                annotations: None,
                name_counts: None,
                sources: None,
            },
            &AuditOptions {
                policy,
                ..Default::default()
            },
        )
    }

    #[test]
    fn third_party_and_tests_stay_out_of_the_findings() {
        let mut g = sample_graph();
        // Same recomputation `collect` does before building.
        code_explorer_ingest::phases::dead_code::mark_dead_code_with_policy(
            &mut g,
            &ThirdPartyPolicy::default(),
        );
        let a = build(&g, false);
        let names: Vec<&str> = a.dead_code.all.iter().map(|d| d.f.label.as_str()).collect();
        // `Callbacks` (jQuery) and `Helper` (tests) are out; Ping/Pong call each other.
        assert_eq!(names, vec!["Compute", "Legacy"]);
        assert_eq!(a.scope.third_party_total, 2); // jquery + Designer
        assert!(a.complexity.items.iter().all(|i| i.f.label != "Callbacks"));
    }

    #[test]
    fn include_third_party_brings_them_back() {
        let mut g = sample_graph();
        code_explorer_ingest::phases::dead_code::mark_dead_code_with_policy(
            &mut g,
            &ThirdPartyPolicy {
                include_all: true,
                ..Default::default()
            },
        );
        let a = build(&g, true);
        assert_eq!(a.dead_code.production_total, 3); // Compute + Legacy + Callbacks
        assert!(a.scope.third_party_included);
    }

    #[test]
    fn swallowing_constructor_is_skipped_from_complexity() {
        let g = sample_graph();
        let a = build(&g, false);
        assert!(a.complexity.items.iter().all(|i| i.f.label != "Orders"));
        assert_eq!(a.complexity.suspect_constructors_skipped, 1);
        assert_eq!(a.complexity.items[0].f.label, "Compute");
        assert_eq!(a.complexity.items[0].f.location, "src/Orders.cs:10");
    }

    #[test]
    fn call_cycle_is_reported_with_locations() {
        let g = sample_graph();
        let a = build(&g, false);
        assert_eq!(a.cycles.items.len(), 1);
        let c = &a.cycles.items[0];
        assert_eq!(c.length, 2);
        assert!(c
            .members
            .iter()
            .any(|m| m.contains("Ping (src/Orders.cs:70)")));
        assert_eq!(c.f.status, "to_confirm");
    }

    #[test]
    fn no_author_name_or_email_in_the_audit() {
        let g = sample_graph();
        let a = build(&g, false);
        let json = serde_json::to_string(&a).unwrap();
        for forbidden in [
            "Jean Dupont",
            "Marie Curie",
            "Autre Personne",
            "example.invalid",
            "jean.dupont",
        ] {
            assert!(!json.contains(forbidden), "fuite : {forbidden}");
        }
        assert_eq!(a.ownership.distinct_identities, 3);
        assert_eq!(a.ownership.files_below_50, 1);
        assert_eq!(a.ownership.exposed.len(), 1);
        assert_eq!(a.ownership.exposed[0].f.location, "src/Orders.cs");
    }

    #[test]
    fn annotations_change_status_and_are_counted() {
        let g = sample_graph();
        let first = build(&g, false);
        let cyc_id = first.cycles.items[0].f.id.clone();
        let file = AnnotationFile {
            version: 1,
            commit: String::new(),
            annotations: vec![
                Annotation {
                    id: cyc_id.clone(),
                    label: String::new(),
                    status: Status::FalsePositive,
                    note: "homonymes".into(),
                },
                Annotation {
                    id: "DED-deadbeef".into(),
                    label: String::new(),
                    status: Status::Confirmed,
                    note: String::new(),
                },
            ],
        };
        let tp = crate::commands::third_party::summarize(&g, &ThirdPartyPolicy::default());
        let a = build_audit(
            AuditInputs {
                graph: &g,
                third_party: &tp,
                hotspots: None,
                couplings: None,
                ownerships: None,
                meta: meta(),
                annotations: Some(&file),
                name_counts: None,
                sources: None,
            },
            &AuditOptions::default(),
        );
        let c = &a.cycles.items[0].f;
        assert_eq!(
            c.id, cyc_id,
            "l'identifiant doit survivre à une régénération"
        );
        assert_eq!(c.status, "false_positive");
        assert_eq!(c.note, "homonymes");
        assert_eq!(a.annotations.applied, 1);
        assert_eq!(a.annotations.stale, 1);
        assert_eq!(a.annotations.false_positive, 1);
        assert!(!a.hotspots.available);
    }

    #[test]
    fn test_path_detection_is_not_a_substring_match() {
        for p in [
            "tests/A.cs",
            "src/Abc.Zebus.Tests/Foo.cs",
            "src/Abc.Zebus.Testing/Wait.cs",
            "src/OrdersTests.cs",
            "web/app.spec.ts",
            "pkg/foo_test.go",
        ] {
            assert!(is_test_path(p), "{p}");
        }
        for p in [
            "src/Latest.cs",
            "src/Contest/Rules.cs",
            "src/Orders.cs",
            "src/Attestation.cs",
        ] {
            assert!(!is_test_path(p), "{p}");
        }
    }

    #[test]
    fn dead_candidates_whose_name_is_cited_elsewhere_are_flagged() {
        let mut g = sample_graph();
        code_explorer_ingest::phases::dead_code::mark_dead_code_with_policy(
            &mut g,
            &ThirdPartyPolicy::default(),
        );
        let tp = crate::commands::third_party::summarize(&g, &ThirdPartyPolicy::default());
        let counts: HashMap<String, u32> = [("Legacy".to_string(), 1), ("Compute".to_string(), 3)]
            .into_iter()
            .collect();
        let a = build_audit(
            AuditInputs {
                graph: &g,
                third_party: &tp,
                hotspots: None,
                couplings: None,
                ownerships: None,
                meta: meta(),
                annotations: None,
                name_counts: Some(counts),
                sources: None,
            },
            &AuditOptions::default(),
        );
        let mentions = |name: &str| {
            a.dead_code
                .all
                .iter()
                .find(|d| d.f.label == name)
                .unwrap()
                .name_mentions
        };
        // Defined once, never seen again: the likeliest.
        assert_eq!(mentions("Legacy"), Some(0));
        // Defined once, seen three times: two other mentions.
        assert_eq!(mentions("Compute"), Some(2));
        assert_eq!((a.dead_code.name_not_cited, a.dead_code.name_cited), (1, 1));
        // The likeliest candidate is listed first.
        assert_eq!(a.dead_code.items[0].f.label, "Legacy");
    }

    #[test]
    fn a_cycle_through_a_shared_method_name_is_suspect_not_verified() {
        // X.Run -> Y.Step -> X.Run, but a third class also defines `Step`:
        // the graph may have picked the wrong one, so the cycle is not proven.
        let mut g = KnowledgeGraph::new();
        for (path, name, line) in [("X.cs", "Run", 4), ("Y.cs", "Step", 4), ("Z.cs", "Step", 4)] {
            g.add_node(node(NodeLabel::Method, path, name, line, Some(1)));
        }
        for (a, b, ap, bp) in [
            ("Run", "Step", "X.cs", "Y.cs"),
            ("Step", "Run", "Y.cs", "X.cs"),
        ] {
            g.add_relationship(GraphRelationship {
                id: format!("calls_{a}_{b}"),
                source_id: format!("Method:{ap}:{a}"),
                target_id: format!("Method:{bp}:{b}"),
                rel_type: RelationshipType::Calls,
                confidence: 1.0,
                reason: "test".into(),
                step: None,
            });
        }
        let sources = Sources::from_map(&[
            (
                "X.cs",
                "class X\n{\n    Y y;\n    public void Run()\n    {\n        y.Step();\n    }\n}\n",
            ),
            (
                "Y.cs",
                "class Y\n{\n    X x;\n    public void Step()\n    {\n        x.Run();\n    }\n}\n",
            ),
            (
                "Z.cs",
                "class Z\n{\n    X x;\n    public void Step()\n    {\n    }\n}\n",
            ),
        ]);
        let tp = crate::commands::third_party::summarize(&g, &ThirdPartyPolicy::default());
        let build_with = |sources: Option<Sources>| {
            build_audit(
                AuditInputs {
                    graph: &g,
                    third_party: &tp,
                    hotspots: None,
                    couplings: None,
                    ownerships: None,
                    meta: meta(),
                    annotations: None,
                    name_counts: None,
                    sources,
                },
                &AuditOptions::default(),
            )
        };
        let a = build_with(Some(sources));
        let c = &a.cycles.items[0];
        assert!(!c.verified, "{}", c.verification);
        assert!(c.verification.contains("suspect"), "{}", c.verification);
        assert!(
            c.verification.contains("autre(s) méthode(s) du même nom"),
            "{}",
            c.verification
        );
        assert_eq!(a.cycles.verified_listed, 0);
        // Not recommended as a fix, only as something to read.
        assert!(a
            .actions
            .iter()
            .any(|x| x.title.contains("cycles suspects")));
        assert!(!a
            .actions
            .iter()
            .any(|x| x.title.contains("appels sont retrouvés dans le code")));
        // Without sources nothing can be proven.
        let blind = build_with(None);
        assert!(!blind.cycles.items[0].verified);
    }

    #[test]
    fn redaction_removes_every_address_and_keeps_the_rest() {
        let note = "voir [le schéma](https://example.org/a.png) puis écrire à reviewer@example.invalid ou www.example.org/x : ok";
        let out = redact_addresses(note);
        assert!(!has_url(&out) && !has_email(&out), "{out}");
        assert!(out.starts_with(
            "voir [le (adresse retirée) puis écrire à (adresse retirée) ou (adresse retirée)"
        ));
        assert!(out.ends_with(": ok"));
        assert_eq!(redact_addresses("rien à retirer"), "rien à retirer");
    }

    #[test]
    fn urls_and_emails_in_free_text_are_detected() {
        assert!(has_url("voir https://example.org/x"));
        assert!(has_url("www.example.org"));
        assert!(!has_url("pas d'adresse ici"));
        assert!(has_email("écrire à reviewer@example.invalid."));
        assert!(!has_email("@Override et a@b"));
        assert!(!has_email("rien"));
    }

    #[test]
    fn module_is_the_project_folder_under_src() {
        assert_eq!(
            module_of("src/Abc.Zebus.Directory/A.cs"),
            "src/Abc.Zebus.Directory"
        );
        assert_eq!(module_of("Tests/Unit/A.cs"), "Tests/Unit");
        assert_eq!(module_of("MyApp/Controllers/Home.cs"), "MyApp");
        assert_eq!(module_of("Program.cs"), "(racine)");
        assert_eq!(module_of("src\\Core\\A.cs"), "src/Core");
    }

    #[test]
    fn reproduction_commands_use_no_absolute_path() {
        let g = sample_graph();
        let a = build(&g, false);
        for f in a.findings() {
            assert!(
                !f.repro.contains("/home/") && !f.repro.contains("/data/"),
                "{}",
                f.repro
            );
            assert!(!f.repro.is_empty());
        }
        assert!(a.hotspots.items[0].f.repro.starts_with(
            "git log --since='365 days ago' --oneline --no-merges -- 'src/Orders.cs'"
        ));
    }
}
