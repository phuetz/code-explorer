//! Shared handling of third-party, minified and generated files.
//!
//! The classifier lives in `code_explorer_core::config::third_party`; this
//! module is what the commands share: recomputing the dead-code flags with the
//! requested setting, the "N fichiers tiers exclus" line, and a path filter for
//! the git analytics (hotspots, coupling, ownership).

use std::collections::BTreeMap;
use std::path::Path;

use code_explorer_core::config::third_party::{ThirdPartyIndex, ThirdPartyKind, ThirdPartyPolicy};
use code_explorer_core::graph::types::NodeLabel;
use code_explorer_core::graph::KnowledgeGraph;

/// One file left out of the analyses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedFile {
    pub path: String,
    pub kind: ThirdPartyKind,
    /// The proof (banner, manifest, header…) behind the exclusion, so a reader
    /// can check it.
    pub reason: String,
}

/// What was set aside, and whether it was set aside at all.
#[derive(Debug, Clone, Default)]
pub struct ThirdPartySummary {
    /// `--include-third-party` was given: nothing is left out.
    pub included: bool,
    /// Every third-party file of the index, sorted by path.
    pub files: Vec<TaggedFile>,
}

impl ThirdPartySummary {
    pub fn count_by_kind(&self) -> BTreeMap<&'static str, usize> {
        let mut out = BTreeMap::new();
        for f in &self.files {
            *out.entry(f.kind.as_str()).or_insert(0) += 1;
        }
        out
    }

    /// Files actually left out of the analyses (0 when included).
    pub fn excluded_count(&self) -> usize {
        if self.included {
            0
        } else {
            self.files.len()
        }
    }

    /// The one-line mention shown in every output, in French like the report.
    pub fn mention(&self) -> String {
        let detail = self
            .count_by_kind()
            .iter()
            .map(|(k, n)| format!("{n} {}", label_fr(k)))
            .collect::<Vec<_>>()
            .join(", ");
        if self.included {
            let n = self.files.len();
            format!(
                "{n} {} dans l'analyse (--include-third-party)",
                if n == 1 {
                    "fichier tiers INCLUS"
                } else {
                    "fichiers tiers INCLUS"
                }
            )
        } else if self.files.is_empty() {
            "0 fichier tiers exclu".to_string()
        } else {
            let n = self.files.len();
            format!(
                "{n} {} ({detail}) — option --include-third-party pour les inclure",
                if n == 1 {
                    "fichier tiers exclu"
                } else {
                    "fichiers tiers exclus"
                }
            )
        }
    }
}

fn label_fr(kind: &str) -> &'static str {
    match kind {
        "vendored" => "bibliothèques embarquées",
        "minified" => "minifiés ou bundles",
        "generated" => "générés",
        "declared" => "écartés par décision du consultant",
        _ => "autres",
    }
}

/// List the third-party `File` nodes of a graph, under `policy`.
pub fn summarize(graph: &KnowledgeGraph, policy: &ThirdPartyPolicy) -> ThirdPartySummary {
    // Even when everything is included, say how many files would have been set
    // aside: list them under the non-including twin of the policy.
    let listing = ThirdPartyPolicy {
        include_all: false,
        ..policy.clone()
    };
    let index = ThirdPartyIndex::from_graph(graph, &listing);
    let mut files: Vec<TaggedFile> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::File)
        .filter_map(|n| {
            let path = &n.properties.file_path;
            let (kind, reason) = index.entry_of(path)?;
            Some(TaggedFile {
                path: path.replace('\\', "/"),
                kind,
                reason,
            })
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    ThirdPartySummary {
        included: policy.include_all,
        files,
    }
}

/// Recompute the dead-code flags of a loaded graph for the requested policy
/// (no re-indexing: the proofs are in the snapshot) and list what was set aside.
pub fn apply(graph: &mut KnowledgeGraph, policy: &ThirdPartyPolicy) -> ThirdPartySummary {
    code_explorer_ingest::phases::dead_code::mark_dead_code_with_policy(graph, policy);
    summarize(graph, policy)
}

/// Load the snapshot of `repo_path` if it has been indexed.
pub fn load_graph(repo_path: &Path) -> Option<KnowledgeGraph> {
    let local = repo_path.join(".codeexplorer").join("graph.bin");
    if local.exists() {
        return code_explorer_db::snapshot::load_snapshot(&local).ok();
    }
    let storage = code_explorer_core::storage::repo_manager::get_storage_paths(repo_path);
    let snap = code_explorer_db::snapshot::snapshot_path(Path::new(&storage.storage_path));
    if snap.exists() {
        code_explorer_db::snapshot::load_snapshot(&snap).ok()
    } else {
        None
    }
}

/// The content digests recorded when the repository was indexed
/// (`manifest.json`), by path; `None` when the index has none.
pub fn load_index_digests(repo_path: &Path) -> Option<std::collections::HashMap<String, String>> {
    let local = repo_path.join(".codeexplorer").join("manifest.json");
    let path = if local.exists() {
        local
    } else {
        let storage = code_explorer_core::storage::repo_manager::get_storage_paths(repo_path);
        code_explorer_ingest::manifest::manifest_path(Path::new(&storage.storage_path))
    };
    let manifest = code_explorer_ingest::manifest::load_manifest(&path).ok()??;
    Some(
        manifest
            .files
            .into_iter()
            .map(|(p, d)| (p, d.hash))
            .collect(),
    )
}

/// The `--include-third-party` / `--include-file` / `--exclude-file` flags,
/// shared by every command that sets third-party files aside.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct ThirdPartyArgs {
    /// Keep vendored libraries, minified bundles and generated files in the
    /// analysis (they are set aside by default when a lexical hint is found, listed in the report; see docs/AUDIT-REPORT.md, « Contrat »).
    #[arg(long)]
    pub include_third_party: bool,
    /// Put one file back although it was set aside: a path, a folder ending
    /// in `/`, or a pattern with `*`. Repeatable.
    #[arg(long = "include-file", value_name = "PATH")]
    pub include_file: Vec<String>,
    /// Set one file aside although no hint marked it third-party (a decision,
    /// shown as such in the report). Repeatable. Also read from
    /// `.codeexplorer/third-party.json` (`{"keep": [], "drop": []}`).
    #[arg(long = "exclude-file", value_name = "PATH")]
    pub exclude_file: Vec<String>,
}

impl ThirdPartyArgs {
    /// The policy for `repo_path`: flags plus the repository's config file.
    pub fn policy(&self, repo_path: &Path) -> anyhow::Result<ThirdPartyPolicy> {
        ThirdPartyPolicy::for_repo(
            repo_path,
            self.include_third_party,
            &self.include_file,
            &self.exclude_file,
        )
    }
}

/// Path filter for the git analytics. With an index it knows the proofs
/// written at indexing time (file heads and manifests included); without one,
/// only what a path proves (package-manager folders, lock files).
pub struct GitFilter {
    index: ThirdPartyIndex,
    pub excluded_paths: std::cell::Cell<usize>,
    include_all: bool,
}

impl GitFilter {
    pub fn new(repo_path: &Path, policy: &ThirdPartyPolicy) -> Self {
        let index = match load_graph(repo_path) {
            Some(g) => ThirdPartyIndex::from_graph(&g, policy),
            None => ThirdPartyIndex::from_graph(&KnowledgeGraph::new(), policy),
        };
        Self {
            index,
            excluded_paths: std::cell::Cell::new(0),
            include_all: policy.include_all,
        }
    }

    /// `true` when `path` stays in the analysis.
    pub fn keeps(&self, path: &str) -> bool {
        let third = self.index.is_third_party(path);
        if third {
            self.excluded_paths.set(self.excluded_paths.get() + 1);
        }
        !third
    }

    pub fn included(&self) -> bool {
        self.include_all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use code_explorer_core::graph::types::{GraphNode, NodeProperties};

    fn file(path: &str, tag: Option<(&str, &str)>) -> GraphNode {
        GraphNode {
            id: format!("File:{path}"),
            label: NodeLabel::File,
            properties: NodeProperties {
                name: path.rsplit('/').next().unwrap().to_string(),
                file_path: path.to_string(),
                third_party: tag.map(|t| t.0.to_string()),
                third_party_reason: tag.map(|t| t.1.to_string()),
                ..Default::default()
            },
        }
    }

    fn sample() -> KnowledgeGraph {
        let mut g = KnowledgeGraph::new();
        g.add_node(file(
            "Scripts/jquery-1.10.2.js",
            Some(("vendored", "bannière NuGet")),
        ));
        g.add_node(file("src/Api.cs", Some(("generated", "en-tête"))));
        g.add_node(file("src/Home.cs", None));
        // Looks like a library, proven nothing: stays.
        g.add_node(file("Scripts/bootstrap-customer.js", None));
        // Lock file: provable by path alone, even in an old snapshot.
        g.add_node(file("web/package-lock.json", None));
        g
    }

    #[test]
    fn summary_lists_each_file_with_its_proof() {
        let g = sample();
        let s = summarize(&g, &ThirdPartyPolicy::default());
        let paths: Vec<&str> = s.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "Scripts/jquery-1.10.2.js",
                "src/Api.cs",
                "web/package-lock.json"
            ]
        );
        assert_eq!(s.files[0].reason, "bannière NuGet");
        assert!(
            s.mention().starts_with("3 fichiers tiers exclus"),
            "{}",
            s.mention()
        );
        let inc = summarize(
            &g,
            &ThirdPartyPolicy {
                include_all: true,
                ..Default::default()
            },
        );
        assert_eq!(inc.excluded_count(), 0);
        assert!(inc.mention().contains("INCLUS"));
    }

    #[test]
    fn the_consultant_decisions_are_listed_as_such() {
        let g = sample();
        let s = summarize(
            &g,
            &ThirdPartyPolicy {
                keep: vec!["src/Api.cs".into()],
                // `jquery` is already proven: its proof is not overwritten.
                drop: vec!["src/Home.cs".into(), "Scripts/jquery-1.10.2.js".into()],
                ..Default::default()
            },
        );
        let by_path: std::collections::HashMap<&str, &TaggedFile> =
            s.files.iter().map(|f| (f.path.as_str(), f)).collect();
        assert!(!by_path.contains_key("src/Api.cs"), "kept file is back");
        assert_eq!(by_path["src/Home.cs"].kind, ThirdPartyKind::Declared);
        assert!(by_path["src/Home.cs"]
            .reason
            .contains("décision du consultant"));
    }

    #[test]
    fn git_filter_without_index_knows_only_what_a_path_proves() {
        let dir = std::env::temp_dir().join(format!("ce-gitfilter-noindex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = GitFilter::new(&dir, &ThirdPartyPolicy::default());
        assert!(!f.keeps("web/node_modules/a/b.js"));
        assert!(!f.keeps("web/package-lock.json"));
        // Not proven by its path: kept.
        assert!(f.keeps("Scripts/jquery-1.10.2.min.js"));
        assert!(f.keeps("src/Home.cs"));
        assert_eq!(f.excluded_paths.get(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_file_decisions_are_read() {
        let dir = std::env::temp_dir().join(format!("ce-tp-config-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".codeexplorer")).unwrap();
        std::fs::write(
            dir.join(".codeexplorer/third-party.json"),
            r#"{"keep":["its/"],"drop":["tools/*.js"]}"#,
        )
        .unwrap();
        let args = ThirdPartyArgs {
            exclude_file: vec!["a.cs".into()],
            ..Default::default()
        };
        let p = args.policy(&dir).unwrap();
        assert_eq!(p.keep, vec!["its/"]);
        assert_eq!(p.drop, vec!["a.cs", "tools/*.js"]);
        std::fs::write(dir.join(".codeexplorer/third-party.json"), "{ cassé").unwrap();
        assert!(args.policy(&dir).is_err(), "invalid config is an error");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
