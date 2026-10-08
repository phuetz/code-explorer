//! Shared handling of third-party, minified and generated files.
//!
//! The classifier lives in `code_explorer_core::config::third_party`; this
//! module is what the commands share: recomputing the dead-code flags with the
//! requested setting, the "N fichiers tiers exclus" line, and a path filter for
//! the git analytics (hotspots, coupling, ownership).

use std::collections::BTreeMap;
use std::path::Path;

use code_explorer_core::config::third_party::{classify_path, ThirdPartyIndex, ThirdPartyKind};
use code_explorer_core::graph::types::NodeLabel;
use code_explorer_core::graph::KnowledgeGraph;

/// One file left out of the analyses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedFile {
    pub path: String,
    pub kind: ThirdPartyKind,
    /// The rule that matched, so a reader can check the exclusion.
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
        _ => "autres",
    }
}

/// List the third-party `File` nodes of a graph.
pub fn summarize(graph: &KnowledgeGraph, included: bool) -> ThirdPartySummary {
    let index = ThirdPartyIndex::from_graph(graph);
    let mut files: Vec<TaggedFile> = graph
        .iter_nodes()
        .filter(|n| n.label == NodeLabel::File)
        .filter_map(|n| {
            let path = &n.properties.file_path;
            let kind = index.kind_of(path)?;
            let reason = classify_path(path)
                .map(|c| c.reason.to_string())
                .unwrap_or_else(|| {
                    "contenu du fichier (en-tête déclarant du code généré, ou minifié)".to_string()
                });
            Some(TaggedFile {
                path: path.replace('\\', "/"),
                kind,
                reason,
            })
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    ThirdPartySummary { included, files }
}

/// Recompute the dead-code flags of a loaded graph for the requested setting
/// (no re-indexing: the tags are in the snapshot) and list what was set aside.
pub fn apply(graph: &mut KnowledgeGraph, include: bool) -> ThirdPartySummary {
    code_explorer_ingest::phases::dead_code::mark_dead_code(graph, include);
    summarize(graph, include)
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

/// Path filter for the git analytics. With an index it knows the tags written
/// at indexing time (file heads included); without one, the path rules alone.
pub struct GitFilter {
    include: bool,
    index: ThirdPartyIndex,
    pub excluded_paths: std::cell::Cell<usize>,
}

impl GitFilter {
    pub fn new(repo_path: &Path, include: bool) -> Self {
        let index = if include {
            ThirdPartyIndex::default()
        } else {
            load_graph(repo_path)
                .map(|g| ThirdPartyIndex::from_graph(&g))
                .unwrap_or_default()
        };
        Self {
            include,
            index,
            excluded_paths: std::cell::Cell::new(0),
        }
    }

    /// `true` when `path` stays in the analysis.
    pub fn keeps(&self, path: &str) -> bool {
        if self.include {
            return true;
        }
        let third = self.index.is_third_party(path);
        if third {
            self.excluded_paths.set(self.excluded_paths.get() + 1);
        }
        !third
    }

    pub fn included(&self) -> bool {
        self.include
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use code_explorer_core::graph::types::{GraphNode, NodeProperties};

    fn file(path: &str, tag: Option<&str>) -> GraphNode {
        GraphNode {
            id: format!("File:{path}"),
            label: NodeLabel::File,
            properties: NodeProperties {
                name: path.rsplit('/').next().unwrap().to_string(),
                file_path: path.to_string(),
                third_party: tag.map(str::to_string),
                ..Default::default()
            },
        }
    }

    #[test]
    fn summary_counts_tags_and_path_rules() {
        let mut g = KnowledgeGraph::new();
        g.add_node(file("Scripts/jquery-1.10.2.js", None)); // path rule
        g.add_node(file("src/Api.cs", Some("generated"))); // head tag
        g.add_node(file("src/Home.cs", None));
        let s = summarize(&g, false);
        assert_eq!(s.files.len(), 2);
        assert_eq!(s.excluded_count(), 2);
        assert!(
            s.mention().starts_with("2 fichiers tiers exclus"),
            "{}",
            s.mention()
        );
        let inc = summarize(&g, true);
        assert_eq!(inc.excluded_count(), 0);
        assert!(inc.mention().contains("INCLUS"));
    }

    #[test]
    fn git_filter_without_index_uses_path_rules() {
        let dir = std::env::temp_dir().join("ce-gitfilter-noindex-test");
        std::fs::create_dir_all(&dir).unwrap();
        let f = GitFilter::new(&dir, false);
        assert!(!f.keeps("Scripts/jquery-1.10.2.min.js"));
        assert!(f.keeps("src/Home.cs"));
        assert_eq!(f.excluded_paths.get(), 1);
        let all = GitFilter::new(&dir, true);
        assert!(all.keeps("Scripts/jquery-1.10.2.min.js"));
    }
}
