//! Local backend: resolves repos from the registry and dispatches tool calls
//! to the appropriate handler.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime};
use tracing::{info, warn};

use code_explorer_core::graph::types::{NodeLabel, RelationshipType};
use code_explorer_core::graph::KnowledgeGraph;
use code_explorer_core::impact::{analyze_impact_with_options, ImpactNode, ImpactOptions};
use code_explorer_core::storage::repo_manager::{
    self, registry_entry_id, IndexStorage, RegistryEntry,
};
use code_explorer_db::inmemory::cypher::GraphIndexes;
use code_explorer_db::inmemory::fts::{
    fts_result_to_json, may_list_symbols, rank_listed_symbols, FtsIndex, FtsResult,
};
use code_explorer_db::pool::ConnectionPool;
use code_explorer_db::query;
use code_explorer_git::coupling::CouplingError;
use code_explorer_git::hotspots::HotspotError;
use code_explorer_git::ownership::OwnershipError;
use code_explorer_ingest::phases::parsing::context_source;
use code_explorer_search::bm25::BM25SearchResult;
use code_explorer_search::embeddings::{
    generate_embeddings, load_embeddings, search_semantic, EmbeddingConfig,
};
use code_explorer_search::hybrid;
use code_explorer_search::reranker::{Candidate, LlmReranker, Reranker};

use super::update::{self, IndexUpdates};
use crate::error::{McpError, Result};
use crate::hints;
use code_explorer_core::symbol::selection::select_symbol;

pub type RepoIndexes = (
    RegistryEntry,
    Arc<KnowledgeGraph>,
    Arc<GraphIndexes>,
    Arc<FtsIndex>,
);

const MAX_EDGES_PER_DIRECTION: usize = 1000;

/// Local MCP backend: manages connections and dispatches tool calls.
pub struct LocalBackend {
    /// HTTP chat mode never follows the global registry or discovers other repos.
    scoped: bool,
    default_repo: Option<String>,
    current_dir: Option<PathBuf>,
    sfd_tools: bool,
    all_tools: bool,
    /// Absent unless the host opted in: this backend then cannot write an index.
    updates: Option<IndexUpdates>,
    pool: ConnectionPool,
    registry: Vec<RegistryEntry>,
    index_storage: IndexStorage,
    /// Registry file this backend mirrors. Overridable so tests (and embedders)
    /// can point at a sandbox registry without touching process-wide env vars.
    registry_path: PathBuf,
    /// Fingerprint of `registry_path` at the time the registry was loaded.
    /// `None` means "not loaded yet, or the file did not exist".
    registry_fingerprint: Option<FileFingerprint>,
    /// Whether this backend mirrors the registry file. Set by `init()`.
    /// A backend whose registry was populated programmatically (embedders,
    /// tests) owns its list and is never overwritten from disk.
    follow_registry_file: bool,
    /// Cached snapshots keyed by absolute snapshot path, shared across tool calls.
    snapshot_cache: HashMap<PathBuf, Arc<KnowledgeGraph>>,
    /// Content fingerprints detect replacements even when size and mtime match.
    snapshot_fingerprints: HashMap<PathBuf, [u8; 32]>,
    /// Cached graph indexes (adjacency lists + label index), built lazily.
    indexes_cache: HashMap<PathBuf, Arc<GraphIndexes>>,
    /// Cached full-text search index, built lazily.
    fts_cache: HashMap<PathBuf, Arc<FtsIndex>>,
    browse_cache: HashMap<PathBuf, Arc<BrowseIndex>>,
    /// Sources already compared with each repository's manifest, so repeated
    /// queries on a clean index only stat files instead of re-hashing them.
    verified_sources: HashMap<PathBuf, code_explorer_ingest::freshness::VerifiedSources>,
    /// Turns a hybrid search query into a vector. Real ONNX inference in
    /// production; tests substitute a deterministic function.
    query_embedder: QueryEmbedder,
}

/// Query-to-vector function used by hybrid `search_code`.
type QueryEmbedder = fn(&str, &EmbeddingConfig) -> Vec<f32>;

fn embed_query(query: &str, config: &EmbeddingConfig) -> Vec<f32> {
    generate_embeddings(&[query.to_string()], config)
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// Semantic neighbours that hybrid `search_code` adds after the lexical
/// matches. Bounded so that `total` counts candidates, not the vector index.
const HYBRID_SEMANTIC_NEIGHBORS: usize = 20;

/// Hybrid fusion outcome. `lexical` holds exactly the BM25 hits, reordered by
/// their combined rank; `neighbors` holds semantic-only hits, best first.
struct HybridOutcome {
    lexical: Vec<FtsResult>,
    neighbors: Vec<FtsResult>,
    applied: bool,
}

#[derive(Default)]
struct BrowseIndex {
    files: Arc<Vec<String>>,
    processes: HashMap<String, Vec<(String, Option<u32>)>>,
    step_counts: HashMap<String, u32>,
}

/// Cheap disk fingerprint (length + mtime) used to detect a file replaced
/// behind the global registry cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileFingerprint {
    len: u64,
    modified: SystemTime,
}

impl FileFingerprint {
    fn read(path: &std::path::Path) -> std::io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        Ok(Self {
            len: metadata.len(),
            modified: metadata.modified()?,
        })
    }
}

/// Stream the snapshot hash without allocating another snapshot-sized buffer.
fn snapshot_fingerprint(path: &std::path::Path) -> std::io::Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(digest.finalize().into())
}

const MAX_QUERY_LIMIT: usize = 100;
const MAX_ANALYTICS_LIMIT: usize = 100;
const MAX_IMPACT_DEPTH: usize = 10;

fn git_history_required_error(tool: &str) -> McpError {
    McpError::InvalidArguments {
        tool: tool.into(),
        reason: "Git analytics require an indexed path inside a Git working tree. Choose a Git-backed project or re-run `code-explorer analyze` from the repository checkout.".into(),
    }
}

fn clamp_limit(raw: Option<u64>, default: usize, max: usize) -> usize {
    raw.map(|v| v as usize).unwrap_or(default).clamp(1, max)
}

fn requested_offset(args: &Value, tool: &str) -> Result<Option<usize>> {
    match args.get("offset") {
        None => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|n| *n <= 1_000_000)
            .map(|n| Some(n as usize))
            .ok_or_else(|| McpError::InvalidArguments {
                tool: tool.into(),
                reason: "offset must be an integer between 0 and 1000000".into(),
            }),
    }
}

/// Fingerprint of a complete ordered result list. Pages of one walk share it;
/// a different value means the list changed (sources edited, index rebuilt).
fn list_fingerprint<I, S>(identities: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for identity in identities {
        hasher.update(identity.as_ref().as_bytes());
        hasher.update([0]);
    }
    hasher.finalize()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Refuse a page whose list no longer matches the `list_id` of the previous
/// page, so that a walk never repeats or skips results silently. Every page
/// after the first must carry it: a bare offset cannot detect a changed list.
fn check_list_id(args: &Value, tool: &str, offset: usize, actual: &str) -> Result<()> {
    let Some(value) = args.get("list_id") else {
        if offset == 0 {
            return Ok(());
        }
        return Err(McpError::InvalidArguments {
            tool: tool.into(),
            reason: "offset > 0 requires list_id from the previous page's _meta.list_id; start at offset 0".into(),
        });
    };
    let expected = value.as_str().ok_or_else(|| McpError::InvalidArguments {
        tool: tool.into(),
        reason: "list_id must be the string returned in _meta.list_id".into(),
    })?;
    if expected == actual {
        return Ok(());
    }
    Err(McpError::InvalidArguments {
        tool: tool.into(),
        reason: format!(
            "the result list changed since list_id {expected} (now {actual}); restart at offset 0"
        ),
    })
}

fn add_page_meta(
    response: &mut Value,
    total: usize,
    offset: usize,
    returned: usize,
    list_id: &str,
) {
    let has_more = offset.saturating_add(returned) < total;
    let meta = response["_meta"].as_object_mut().expect("metadata object");
    meta.insert("list_id".into(), json!(list_id));
    meta.insert("total".into(), json!(total));
    meta.insert("returned".into(), json!(returned));
    meta.insert("offset".into(), json!(offset));
    meta.insert("has_more".into(), json!(has_more));
    if has_more {
        meta.insert("next_offset".into(), json!(offset + returned));
    }
}

fn normalize_repo_lookup_key(raw: &str) -> String {
    let mut key = raw.trim().replace('\\', "/").to_lowercase();
    if let Some(rest) = key.strip_prefix("//?/unc/") {
        key = format!("//{}", rest);
    } else if let Some(rest) = key.strip_prefix("//?/") {
        key = rest.to_string();
    }
    while key.ends_with('/') {
        key.pop();
    }
    key
}

/// Normalized key for a path that exists on disk, resolved through `.`, `..`,
/// symlinks and trailing separators. `None` when the path cannot be resolved
/// (it does not exist, or is not readable).
fn canonical_lookup_key(raw: &str) -> Option<String> {
    let canonical = std::path::Path::new(raw).canonicalize().ok()?;
    Some(normalize_repo_lookup_key(&canonical.display().to_string()))
}

/// Whether a registry entry still has a readable index on disk.
fn index_is_present(entry: &RegistryEntry) -> bool {
    let storage = std::path::Path::new(&entry.storage_path);
    storage.join("meta.json").is_file() && storage.join("graph.bin").is_file()
}

/// Build a registry entry from an index sitting on disk, for a repository the
/// registry does not know about. Returns `None` unless the path is a directory
/// carrying a readable `.codeexplorer/meta.json`.
fn entry_from_disk(raw: &str, index_storage: &IndexStorage) -> Option<RegistryEntry> {
    let path = std::path::Path::new(raw).canonicalize().ok()?;
    if !path.is_dir() {
        return None;
    }
    let storage = index_storage.paths(&path).ok()?.storage_path;
    let meta = repo_manager::load_meta(&storage).ok().flatten()?;
    Some(RegistryEntry {
        name: path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string(),
        path: path.display().to_string(),
        storage_path: storage.display().to_string(),
        indexed_at: meta.indexed_at,
        last_commit: meta.last_commit,
        stats: meta.stats,
    })
}

impl LocalBackend {
    /// Create a new LocalBackend.
    pub fn new() -> Self {
        Self::with_registry_path(repo_manager::get_global_registry_path())
    }

    pub fn with_index_storage(storage: IndexStorage) -> Self {
        let mut backend = Self::with_registry_path(storage.registry_path());
        backend.index_storage = storage;
        backend
    }

    /// Create a backend bound to an explicit registry file.
    pub fn with_registry_path(registry_path: PathBuf) -> Self {
        Self {
            scoped: false,
            default_repo: None,
            current_dir: None,
            sfd_tools: false,
            all_tools: false,
            updates: None,
            pool: ConnectionPool::new(),
            registry: Vec::new(),
            index_storage: IndexStorage::default(),
            registry_path,
            registry_fingerprint: None,
            follow_registry_file: false,
            snapshot_cache: HashMap::new(),
            snapshot_fingerprints: HashMap::new(),
            indexes_cache: HashMap::new(),
            fts_cache: HashMap::new(),
            browse_cache: HashMap::new(),
            verified_sources: HashMap::new(),
            query_embedder: embed_query,
        }
    }

    /// Explicit default for a stdio MCP session; per-call `repo` still wins.
    pub fn with_default_repo(mut self, repo: String) -> Self {
        self.default_repo = Some(repo);
        self
    }

    /// Capture the launch directory once, without changing process-wide cwd.
    pub fn use_current_repo(&mut self) {
        self.current_dir = std::env::current_dir().ok();
    }

    pub fn with_sfd_tools(mut self, enabled: bool) -> Self {
        self.sfd_tools = enabled;
        self
    }

    /// Opt into the full catalog for MCP clients. Internal consumers keep direct dispatch.
    pub fn with_all_tools(mut self, enabled: bool) -> Self {
        self.all_tools = enabled;
        self
    }

    /// Offer `update_index`, which runs `program analyze` on registered
    /// repositories. Meant for a local stdio session: network and chat hosts
    /// must not call this.
    pub fn with_index_updates(mut self, program: PathBuf) -> Self {
        self.updates = Some(IndexUpdates::new(
            program,
            self.index_storage.external_root().map(Path::to_path_buf),
        ));
        self
    }

    /// Whether `name` is `update_index` and this backend may run it.
    pub fn is_index_update(&self, name: &str) -> bool {
        name == "update_index" && self.updates.is_some() && !self.scoped
    }

    pub fn all_tools_enabled(&self) -> bool {
        self.all_tools
    }

    pub fn sfd_tools_enabled(&self) -> bool {
        self.sfd_tools
    }

    /// MCP publication and dispatch share both the selected profile and scope.
    /// Internal chat/desktop consumers still use their direct tool surface.
    pub fn mcp_tool_allowed(&self, name: &str) -> bool {
        if name == "update_index" {
            // The full catalog does not include it: see `with_index_updates`.
            return self.is_index_update(name);
        }
        self.tool_allowed(name)
            && crate::tools::definitions::tool_enabled(name, self.sfd_tools, self.all_tools)
    }

    pub fn mcp_tools_list(&self) -> Value {
        let mut catalogue =
            crate::tools::definitions::tools_list_json_for_profile(self.sfd_tools, self.all_tools);
        if let Some(tools) = catalogue["tools"].as_array_mut() {
            tools.retain(|tool| {
                tool["name"]
                    .as_str()
                    .is_some_and(|name| self.mcp_tool_allowed(name))
            });
            if self.is_index_update("update_index") {
                tools.push(crate::tools::definitions::update_index_definition());
            }
        }
        catalogue
    }

    pub fn for_repo(path: &std::path::Path) -> Result<Self> {
        let entry = entry_from_disk(&path.to_string_lossy(), &IndexStorage::default())
            .filter(index_is_present)
            .ok_or_else(|| {
                McpError::RepoNotFound(
                    "Run code-explorer analyze on the selected repository first".into(),
                )
            })?;
        let mut backend = Self::new();
        backend.scoped = true;
        backend.registry = vec![entry];
        Ok(backend)
    }

    /// In web chat, only indexed files may be read (never .env, index or Git internals).
    pub fn check_source_access(&mut self, repo: &str, path: &str) -> Result<()> {
        if !self.scoped {
            return Ok(());
        }
        let denied = || McpError::InvalidArguments {
            tool: "source".into(),
            reason: "Source unavailable in chat scope".into(),
        };
        let normalized = path.replace('\\', "/");
        let entry = self.resolve_repo(Some(repo))?.clone();
        let root = std::path::Path::new(&entry.path)
            .canonicalize()
            .map_err(|_| denied())?;
        let canonical = root
            .join(&normalized)
            .canonicalize()
            .map_err(|_| denied())?;
        let relative = canonical.strip_prefix(&root).map_err(|_| denied())?;
        let resolved = relative.to_string_lossy().replace('\\', "/");
        let graph = self
            .load_cached_snapshot(&std::path::Path::new(&entry.storage_path).join("graph.bin"))?;
        for candidate in [&normalized, &resolved] {
            if candidate.starts_with('/')
                || candidate.contains(':')
                || candidate.split('/').any(|part| {
                    matches!(part, ".." | ".git" | ".codeexplorer" | ".env")
                        || part.starts_with(".env.")
                })
            {
                return Err(denied());
            }
            let indexed = graph
                .nodes_by_file(candidate)
                .or_else(|| graph.nodes_by_file(&candidate.replace('/', "\\")))
                .is_some_and(|nodes| !nodes.is_empty());
            if !indexed {
                return Err(denied());
            }
        }
        Ok(())
    }

    pub fn tool_allowed(&self, name: &str) -> bool {
        !self.scoped
            || matches!(
                name,
                "list_repos"
                    | "query"
                    | "context"
                    | "impact"
                    | "path"
                    | "search_code"
                    | "read_file"
                    | "cypher"
                    | "get_complexity"
                    | "find_cycles"
                    | "list_endpoints"
            )
    }

    fn invalidate_snapshot_caches(&mut self, key: &std::path::Path) {
        self.snapshot_cache.remove(key);
        self.snapshot_fingerprints.remove(key);
        self.indexes_cache.remove(key);
        self.fts_cache.remove(key);
        self.browse_cache.remove(key);
        if let Some(storage) = key.parent() {
            let _ = self.pool.disconnect(&storage.join("db"));
        }
    }

    /// Load a snapshot from disk, returning a cached `Arc<KnowledgeGraph>` if already loaded.
    ///
    /// Verify content on each lookup: external replacements can preserve size and mtime.
    /// Parsed graphs and their indexes remain cached while the digest is unchanged.
    fn load_cached_snapshot(&mut self, snap_path: &std::path::Path) -> Result<Arc<KnowledgeGraph>> {
        let key = snap_path.to_path_buf();

        // Retry once when an atomic replacement lands between fingerprint and snapshot reads.
        for attempt in 0..2 {
            let fingerprint = match snapshot_fingerprint(snap_path) {
                Ok(fingerprint) => fingerprint,
                Err(error) => {
                    self.invalidate_snapshot_caches(&key);
                    return Err(McpError::Internal(format!(
                        "Failed to inspect graph snapshot: {error}"
                    )));
                }
            };

            if self.snapshot_fingerprints.get(&key) == Some(&fingerprint) {
                if let Some(cached) = self.snapshot_cache.get(&key) {
                    return Ok(Arc::clone(cached));
                }
            } else {
                self.invalidate_snapshot_caches(&key);
            }

            let graph = match code_explorer_db::snapshot::load_snapshot(snap_path) {
                Ok(graph) => graph,
                Err(error) => {
                    self.invalidate_snapshot_caches(&key);
                    return Err(McpError::Internal(format!("Failed to load graph: {error}")));
                }
            };
            let loaded_fingerprint = match snapshot_fingerprint(snap_path) {
                Ok(fingerprint) => fingerprint,
                Err(error) => {
                    self.invalidate_snapshot_caches(&key);
                    return Err(McpError::Internal(format!(
                        "Failed to inspect loaded graph snapshot: {error}"
                    )));
                }
            };

            if loaded_fingerprint != fingerprint {
                self.invalidate_snapshot_caches(&key);
                if attempt == 0 {
                    continue;
                }
                return Err(McpError::Internal(
                    "Graph snapshot changed repeatedly while it was being loaded".to_string(),
                ));
            }

            let arc = Arc::new(graph);
            self.snapshot_fingerprints.insert(key.clone(), fingerprint);
            self.snapshot_cache.insert(key, Arc::clone(&arc));
            return Ok(arc);
        }

        unreachable!("snapshot load loop always returns")
    }

    /// Load snapshot + lazily build GraphIndexes and FtsIndex, returning cached copies.
    fn load_cached_indexes(
        &mut self,
        snap_path: &std::path::Path,
    ) -> Result<(Arc<KnowledgeGraph>, Arc<GraphIndexes>, Arc<FtsIndex>)> {
        let graph = self.load_cached_snapshot(snap_path)?;
        let key = snap_path.to_path_buf();

        let indexes = if let Some(cached) = self.indexes_cache.get(&key) {
            Arc::clone(cached)
        } else {
            let idx = Arc::new(GraphIndexes::build(&graph));
            self.indexes_cache.insert(key.clone(), Arc::clone(&idx));
            idx
        };

        let fts = if let Some(cached) = self.fts_cache.get(&key) {
            Arc::clone(cached)
        } else {
            let fts_idx = Arc::new(FtsIndex::build(&graph));
            self.fts_cache.insert(key, Arc::clone(&fts_idx));
            fts_idx
        };

        Ok((graph, indexes, fts))
    }

    fn browse_index(&mut self, path: &std::path::Path, graph: &KnowledgeGraph) -> Arc<BrowseIndex> {
        self.browse_cache
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                let mut browse = BrowseIndex::default();
                let mut files: Vec<String> = graph
                    .iter_nodes()
                    .filter(|n| n.label == NodeLabel::File)
                    .map(|n| n.properties.file_path.replace('\\', "/"))
                    .filter(|p| !p.is_empty())
                    .collect();
                files.sort();
                files.dedup();
                browse.files = Arc::new(files);
                for rel in graph
                    .iter_relationships()
                    .filter(|r| r.rel_type == RelationshipType::StepInProcess)
                {
                    browse
                        .processes
                        .entry(rel.source_id.clone())
                        .or_default()
                        .push((rel.target_id.clone(), rel.step));
                    *browse.step_counts.entry(rel.target_id.clone()).or_default() += 1;
                }
                Arc::new(browse)
            })
            .clone()
    }

    pub fn indexed_file_paths(&mut self, repo: &str) -> Result<Arc<Vec<String>>> {
        let entry = self.resolve_repo(Some(repo))?;
        let path = PathBuf::from(&entry.storage_path).join("graph.bin");
        let graph = self.load_cached_snapshot(&path)?;
        Ok(self.browse_index(&path, &graph).files.clone())
    }

    /// Resolve an indexed repository and return cached graph/search indexes for it.
    ///
    /// This is used by the HTTP REST transport for browser-native read-only
    /// exploration endpoints. The returned registry entry is cloned so callers
    /// can safely keep repository metadata while the mutable backend borrow is
    /// used to populate caches.
    pub fn load_repo_indexes(&mut self, repo: &str) -> Result<RepoIndexes> {
        let entry = self.resolve_repo(Some(repo))?;
        let snap_path = PathBuf::from(&entry.storage_path).join("graph.bin");
        let (graph, indexes, fts) = self.load_cached_indexes(&snap_path)?;
        Ok((entry, graph, indexes, fts))
    }

    /// Collect enrichment metadata from a node's properties into a JSON value.
    fn collect_enrichment_for_node(graph: &KnowledgeGraph, node_id: &str) -> Value {
        let node = match graph.get_node(node_id) {
            Some(n) => n,
            None => return json!(null),
        };
        let p = &node.properties;
        json!({
            "description": p.description,
            "enrichedBy": p.enriched_by,
            "complexity": p.complexity,
            "isDeadCandidate": if p.liveness_status.is_some() { p.is_dead_candidate } else { None },
            "livenessStatus": p.liveness_status.as_deref().unwrap_or("unknown"),
            "livenessReason": p.liveness_reason.as_deref().unwrap_or(if matches!(node.label, NodeLabel::Function | NodeLabel::Method) {
                "no liveness provenance recorded; reindex to assess static references"
            } else {
                "liveness is not assessed for this symbol kind"
            }),
            "runtimeCoverage": "unknown",
            "traceEvidence": "static-instrumentation-only",
            "isTraced": p.is_traced,
            "traceCallCount": p.trace_call_count,
            "entryPointScore": p.entry_point_score,
            "entryPointReason": p.entry_point_reason,
            "frameworkHint": p.ast_framework_reason,
            "layerType": p.layer_type,
            "httpMethod": p.http_method,
            "routeTemplate": p.route_template,
            "llmSmells": p.llm_smells,
            "llmPatterns": p.llm_patterns,
            "llmRiskScore": p.llm_risk_score,
            "llmRefactoring": p.llm_refactoring,
        })
    }

    /// Read a source file with path-traversal protection.
    fn read_code_snippet(
        repo_path: &std::path::Path,
        file_path: &str,
        start: Option<u32>,
        end: Option<u32>,
    ) -> Option<String> {
        let (_, content) =
            code_explorer_core::source_read::read_source(repo_path, file_path, None).ok()?;
        let lines: Vec<&str> = content.lines().collect();
        let s = start.unwrap_or(1).saturating_sub(1) as usize;
        if s >= lines.len() {
            return Some(String::new());
        }
        let e = end.map(|v| v as usize).unwrap_or(s + 100).max(s);
        Some(lines[s..e.min(lines.len())].join("\n"))
    }

    /// Initialize the backend: load the global registry and discover repos.
    pub fn init(&mut self) -> Result<()> {
        if self.scoped {
            return Ok(());
        }
        self.follow_registry_file = true;
        self.reload_registry()?;
        info!(
            "LocalBackend: loaded {} repos from registry {}",
            self.registry.len(),
            self.registry_path.display()
        );
        Ok(())
    }

    /// Read the registry file and remember its fingerprint.
    fn reload_registry(&mut self) -> Result<()> {
        self.index_storage
            .check_registry()
            .map_err(code_explorer_core::error::CoreError::Io)?;
        self.registry =
            repo_manager::read_registry_from(&self.registry_path).map_err(McpError::Core)?;
        self.registry_fingerprint = FileFingerprint::read(&self.registry_path).ok();
        Ok(())
    }

    /// Re-read the registry when the file on disk changed since it was loaded.
    ///
    /// The registry used to be read once, in `init()`. An MCP server lives for
    /// the whole editor/agent session, so every repository indexed after the
    /// server started stayed invisible to it: `context`/`impact` answered
    /// "Repository not found" while the CLI — which never consults the
    /// registry — answered correctly on the very same index (defect D1).
    /// One `stat` per tool call is enough to keep the two surfaces in sync.
    fn refresh_registry_if_changed(&mut self) {
        if !self.follow_registry_file {
            return;
        }
        let current = FileFingerprint::read(&self.registry_path).ok();
        if current == self.registry_fingerprint {
            return;
        }
        match self.reload_registry() {
            Ok(()) => info!(
                "LocalBackend: registry changed on disk, reloaded {} repos",
                self.registry.len()
            ),
            Err(e) => {
                // A half-written or unreadable registry must not break tools
                // that were already working: keep the previous snapshot.
                warn!("LocalBackend: registry reload failed, keeping previous snapshot: {e}");
            }
        }
    }

    /// Get the current registry.
    pub fn registry(&self) -> &[RegistryEntry] {
        &self.registry
    }

    /// Resolve a repository by name or path.
    ///
    /// If `repo` is None and there's exactly one registered repo, uses that.
    /// Otherwise searches by name or path (case-insensitive), then by
    /// canonical path, then falls back to an index found on disk.
    ///
    /// Returns an owned entry: resolution may synthesise an entry that is not
    /// in the registry, and every caller needs the mutable backend afterwards
    /// to populate caches.
    pub fn resolve_repo(&self, repo: Option<&str>) -> Result<RegistryEntry> {
        match repo {
            None => {
                if !self.scoped {
                    if let Some(repo) = &self.default_repo {
                        return self.resolve_repo(Some(repo));
                    }
                    if let Some(cwd) = &self.current_dir {
                        for path in cwd.ancestors() {
                            if let Some(entry) =
                                entry_from_disk(&path.to_string_lossy(), &self.index_storage)
                                    .filter(index_is_present)
                            {
                                return Ok(entry);
                            }
                        }
                    }
                }
                if self.registry.len() == 1 {
                    self.checked_entry(&self.registry[0])
                } else if self.registry.is_empty() {
                    Err(McpError::RepoNotFound(
                        "No repositories indexed. Run `code-explorer analyze <path>` first.".into(),
                    ))
                } else {
                    Err(McpError::InvalidArguments {
                        tool: "resolve_repo".into(),
                        reason: format!(
                            "Multiple repos indexed ({}). Specify 'repo' parameter.",
                            self.registry.len()
                        ),
                    })
                }
            }
            Some(name_or_path) => {
                if let Some(entry) = self.lookup_registry(name_or_path)? {
                    return self.checked_entry(entry);
                }
                if self.scoped {
                    return Err(McpError::RepoNotFound(
                        "Repository outside the chat scope".into(),
                    ));
                }
                // The argument names a directory that carries its own index but
                // is missing from the registry (registry lost or written under a
                // different CODE_EXPLORER_HOME, index copied with the checkout).
                // The CLI reads such an index without complaining; the MCP
                // server must not be stricter than the CLI on the same data.
                if let Some(entry) = entry_from_disk(name_or_path, &self.index_storage) {
                    info!(
                        "LocalBackend: '{}' is not in the registry but has an index on disk; using it",
                        name_or_path
                    );
                    return Ok(entry);
                }
                Err(self.repo_not_found(name_or_path))
            }
        }
    }

    fn checked_entry(&self, entry: &RegistryEntry) -> Result<RegistryEntry> {
        let mut entry = entry.clone();
        if self.index_storage.is_external() {
            let paths = self
                .index_storage
                .paths(Path::new(&entry.path))
                .map_err(code_explorer_core::error::CoreError::Io)?;
            entry.storage_path = paths.storage_path.display().to_string();
        }
        Ok(entry)
    }

    /// Match a repo argument against the in-memory registry.
    fn lookup_registry(&self, name_or_path: &str) -> Result<Option<&RegistryEntry>> {
        let lookup_key = normalize_repo_lookup_key(name_or_path);
        let matches_key = |e: &RegistryEntry, key: &str| -> bool {
            if registry_entry_id(e) == key {
                return true;
            }
            // Exact name / exact path / suffix on a path-segment boundary.
            // Without the segment guard, "foo" would also match
            // "/repos/myfoo", silently selecting the wrong repo for any name
            // that's a tail substring.
            if e.name.to_lowercase() == key {
                return true;
            }
            let path_key = normalize_repo_lookup_key(&e.path);
            if path_key == key {
                return true;
            }
            !key.contains('/') && path_key.ends_with(&format!("/{}", key))
        };

        let mut matches: Vec<_> = self
            .registry
            .iter()
            .filter(|e| matches_key(e, &lookup_key))
            .collect();

        // Second pass on canonical paths: `.`/`..` segments, trailing slashes,
        // symlinked parents and relative arguments all name the same repo but
        // never match the raw string stored in the registry.
        if matches.is_empty() {
            if let Some(canonical_key) = canonical_lookup_key(name_or_path) {
                matches = self
                    .registry
                    .iter()
                    .filter(|e| {
                        matches_key(e, &canonical_key)
                            || canonical_lookup_key(&e.path).is_some_and(|k| k == canonical_key)
                    })
                    .collect();
            }
        }
        if matches.len() > 1 {
            let choices = matches
                .iter()
                .map(|entry| format!("{} ({})", registry_entry_id(entry), entry.path))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(McpError::InvalidArguments {
                tool: "resolve_repo".into(),
                reason: format!(
                    "Ambiguous repository '{name_or_path}'; use an ID or full path: {choices}"
                ),
            });
        }
        Ok(matches.into_iter().next())
    }

    /// Build the actionable "repository not found" error: what was looked up,
    /// where, and the exact command that fixes it.
    fn repo_not_found(&self, name_or_path: &str) -> McpError {
        let looked_up = canonical_lookup_key(name_or_path)
            .unwrap_or_else(|| normalize_repo_lookup_key(name_or_path));
        let mut message = format!(
            "Repository not found: '{name_or_path}'. Looked up '{looked_up}' in the registry {} ({} indexed repositor{}).",
            self.registry_path.display(),
            self.registry.len(),
            if self.registry.len() == 1 { "y" } else { "ies" }
        );

        let as_path = std::path::Path::new(name_or_path);
        if as_path.is_dir() {
            match self.index_storage.paths(as_path) {
                Ok(paths) => message.push_str(&format!(
                    " The directory exists but has no readable index at '{}'.",
                    paths.meta_path.display()
                )),
                Err(error) => message.push_str(&format!(" {error}.")),
            }
        } else {
            message.push_str(" No such directory on this machine.");
        }

        let suggestions = self.closest_repo_names(name_or_path);
        if !suggestions.is_empty() {
            message.push_str(&format!(" Did you mean: {}?", suggestions.join(", ")));
        }

        message.push_str(&format!(
            " Fix: run `code-explorer analyze {name_or_path}` — the MCP server reloads the \
             registry on the next call, no restart needed."
        ));
        McpError::RepoNotFound(message)
    }

    /// Up to three registry names that plausibly match the argument, so the
    /// caller can retry without listing every indexed repository.
    fn closest_repo_names(&self, name_or_path: &str) -> Vec<String> {
        let key = normalize_repo_lookup_key(name_or_path);
        let needle = key.rsplit('/').next().unwrap_or(&key).to_string();
        if needle.is_empty() {
            return Vec::new();
        }
        self.registry
            .iter()
            .filter(|e| {
                let name = e.name.to_lowercase();
                name.contains(&needle) || needle.contains(&name)
            })
            .take(3)
            .map(|e| e.name.clone())
            .collect()
    }

    /// Dispatch a tool call by name with the given arguments.
    pub async fn call_tool(&mut self, name: &str, args: &Value) -> Result<Value> {
        if !self.tool_allowed(name) {
            return Err(McpError::InvalidArguments {
                tool: name.into(),
                reason: "Tool unavailable in read-only chat mode".into(),
            });
        }
        if crate::tools::definitions::is_sfd_tool(name) && !self.sfd_tools {
            return Err(McpError::UnknownTool(name.to_string()));
        }
        // Pick up repositories indexed since the server started (defect D1).
        self.refresh_registry_if_changed();
        let mut response = match name {
            "list_repos" => self.tool_list_repos(),
            "query" => self.tool_query(args).await,
            "context" => self.tool_context(args).await,
            "impact" => self.tool_impact(args).await,
            "path" => self.tool_path(args).await,
            "detect_changes" => self.tool_detect_changes(args).await,
            "rename" => self.tool_rename(args).await,
            "cypher" => self.tool_cypher(args).await,
            "hotspots" => self.tool_hotspots(args).await,
            "coupling" => self.tool_coupling(args).await,
            "ownership" => self.tool_ownership(args).await,
            "coverage" => self.tool_coverage(args).await,
            "diagram" => self.tool_diagram(args).await,
            "report" => self.tool_report(args).await,
            "search_processes" => self.tool_search_processes(args).await,
            "analyze_execution_trace" => self.tool_analyze_execution_trace(args).await,
            "search_code" => self.tool_search_code(args).await,
            "read_file" => self.tool_read_file(args).await,
            "get_insights" => self.tool_get_insights(args).await,
            "save_memory" => self.tool_save_memory(args).await,
            // Code Quality Suite (Theme A)
            "find_cycles" => self.tool_find_cycles(args).await,
            "find_similar_code" => self.tool_find_similar_code(args).await,
            "list_todos" => self.tool_list_todos(args).await,
            "get_complexity" => self.tool_get_complexity(args).await,
            // Schema & API Inventory (Theme D)
            "list_endpoints" => self.tool_list_endpoints(args).await,
            "list_db_tables" => self.tool_list_db_tables(args).await,
            "list_env_vars" => self.tool_list_env_vars(args).await,
            "get_endpoint_handler" => self.tool_get_endpoint_handler(args).await,
            // SFD doc-authoring workflow (P1.1)
            "list_sfd_pages" => self.tool_list_sfd_pages(args).await,
            "write_sfd_draft" => self.tool_write_sfd_draft(args).await,
            "validate_sfd" => self.tool_validate_sfd(args).await,
            "update_index" => self.start_index_update(args)?.await,
            _ => Err(McpError::UnknownTool(name.to_string())),
        }?;
        if matches!(
            name,
            "query"
                | "context"
                | "impact"
                | "path"
                | "detect_changes"
                | "rename"
                | "cypher"
                | "coverage"
                | "diagram"
                | "report"
                | "search_processes"
                | "analyze_execution_trace"
                | "search_code"
                | "read_file"
                | "get_insights"
                | "find_cycles"
                | "find_similar_code"
                | "list_todos"
                | "get_complexity"
                | "list_endpoints"
                | "list_db_tables"
                | "list_env_vars"
                | "get_endpoint_handler"
        ) {
            let entry = self.resolve_repo(args.get("repo").and_then(Value::as_str))?;
            let path = std::path::Path::new(&entry.path);
            let head = code_explorer_core::storage::git::current_commit(path);
            let commit_changed = head.as_ref().is_some_and(|head| {
                head != &entry.last_commit
                    && !code_explorer_ingest::freshness::only_agent_integration_committed(
                        path,
                        &entry.last_commit,
                        head,
                    )
            });
            let verified = self.verified_sources.entry(path.to_path_buf()).or_default();
            let dirty = if self.index_storage.is_external() {
                code_explorer_ingest::freshness::indexed_sources_changed_in(
                    path,
                    Path::new(&entry.storage_path),
                    verified,
                )
            } else {
                code_explorer_ingest::freshness::indexed_sources_changed_with(path, verified)
            };
            let warning = (commit_changed || dirty).then(|| {
                format!(
                    "index perime (commit {}, HEAD {}{})",
                    entry.last_commit,
                    head.as_deref().unwrap_or("unknown"),
                    if dirty {
                        "; sources modifiees depuis indexation"
                    } else {
                        ""
                    }
                )
            });
            // Many clients keep `_meta` from the model. The check above is done
            // for every answer anyway, so say it where the model reads it.
            if warning.is_some() && matches!(name, "query" | "context" | "impact") {
                let remedy = if self.is_index_update("update_index") {
                    "Call update_index to bring it up to date."
                } else {
                    "Run `code-explorer analyze --incremental --saved-options` to bring it up to date."
                };
                if let Some(content) = response["content"].as_array_mut() {
                    content.push(json!({
                        "type": "text",
                        "text": format!("The index is older than the repository: this answer may miss recent changes. {remedy}")
                    }));
                }
            }
            response["_meta"]["staleWarning"] = json!(warning);
        }
        Ok(response)
    }

    // ─── Tool Implementations ───────────────────────────────────────

    /// Check the arguments of `update_index` and return its work, which no
    /// longer borrows the backend: the server can answer other requests while
    /// it runs.
    pub fn start_index_update(
        &mut self,
        args: &Value,
    ) -> Result<impl std::future::Future<Output = Result<Value>> + Send + 'static> {
        const TOOL: &str = "update_index";
        let invalid = |reason: String| McpError::InvalidArguments {
            tool: TOOL.into(),
            reason,
        };
        let updates = self
            .updates
            .clone()
            .filter(|_| self.is_index_update(TOOL))
            .ok_or_else(|| McpError::UnknownTool(TOOL.into()))?;
        let repo = match args.get("repo") {
            None | Some(Value::Null) => None,
            Some(Value::String(repo)) if !repo.trim().is_empty() => Some(repo.as_str()),
            Some(_) => return Err(invalid("'repo' must be a repository name or path".into())),
        };
        let wait = match args.get("wait_seconds") {
            None | Some(Value::Null) => update::DEFAULT_WAIT_SECONDS,
            Some(value) => value
                .as_u64()
                .filter(|seconds| *seconds <= update::MAX_WAIT_SECONDS)
                .ok_or_else(|| {
                    invalid(format!(
                        "'wait_seconds' must be a whole number from 0 to {}",
                        update::MAX_WAIT_SECONDS
                    ))
                })?,
        };
        self.refresh_registry_if_changed();
        // Other tools also read an index found on disk beside a path. Writing
        // is for repositories somebody registered by analyzing them.
        let entry = self.resolve_repo(repo)?;
        if !self.registry.iter().any(|known| known.path == entry.path) {
            return Err(invalid(format!(
                "'{}' is not a registered repository. Run `code-explorer analyze` on it once.",
                entry.path
            )));
        }
        if !index_is_present(&entry) {
            return Err(invalid(format!(
                "'{}' has no index any more. Run `code-explorer analyze` on it once.",
                entry.path
            )));
        }
        let target = update::Target {
            name: entry.name,
            repo: PathBuf::from(entry.path),
            storage: PathBuf::from(entry.storage_path),
        };
        Ok(async move {
            let answer = updates
                .request(target, std::time::Duration::from_secs(wait))
                .await
                .map_err(|error| McpError::Internal(format!("update_index: {error}")))?;
            Ok(json!({
                "content": [{
                    "type": "text",
                    "text": serde_json::to_string_pretty(&answer).unwrap_or_default()
                }],
                "_meta": { "hint": hints::hint_for(TOOL) }
            }))
        })
    }

    /// List the repositories this server can actually answer about.
    ///
    /// The registry is a record of past `analyze` runs, not a description of
    /// the disk: a deleted index, a `clean`, a removed checkout all leave an
    /// entry behind. Listing those is worse than useless — an agent picks one,
    /// every tool then fails on it. Entries whose index is gone are filtered
    /// out and merely counted.
    fn tool_list_repos(&self) -> Result<Value> {
        let mut stale = 0usize;
        let repos: Vec<Value> = self
            .registry
            .iter()
            .filter(|e| {
                let present = if self.index_storage.is_external() {
                    self.checked_entry(e)
                        .is_ok_and(|entry| index_is_present(&entry))
                } else {
                    index_is_present(e)
                };
                if !present {
                    stale += 1;
                }
                present
            })
            .map(|e| {
                let mut obj = json!({
                    "id": registry_entry_id(e),
                    "name": e.name,
                    "pathExposed": !self.scoped,
                    "indexedAt": e.indexed_at,
                    "lastCommit": e.last_commit,
                });
                if !self.scoped {
                    obj["path"] = json!(e.path);
                }
                if let Some(stats) = &e.stats {
                    obj["stats"] = serde_json::to_value(stats).unwrap_or_default();
                }
                obj
            })
            .collect();

        let mut meta = json!({
            "hint": hints::hint_for("list_repos"),
            "counts": { "listed": repos.len(), "staleEntriesHidden": stale }
        });
        if stale > 0 {
            meta["note"] = Value::String(format!(
                "{stale} registry entr{} no longer ha{} an index on disk and {} hidden; \
                 re-run `code-explorer analyze <path>` to bring one back.",
                if stale == 1 { "y" } else { "ies" },
                if stale == 1 { "s" } else { "ve" },
                if stale == 1 { "was" } else { "were" },
            ));
        }

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&repos).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": meta
        }))
    }

    async fn tool_query(&mut self, args: &Value) -> Result<Value> {
        let query_text = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| {
            McpError::InvalidArguments {
                tool: "query".into(),
                reason: "Missing required 'query' parameter".into(),
            }
        })?;
        if query_text.trim().is_empty() {
            return Err(McpError::InvalidArguments {
                tool: "query".into(),
                reason: "Search query cannot be empty. Provide a symbol or search terms.".into(),
            });
        }

        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let limit = clamp_limit(
            args.get("limit").and_then(|v| v.as_u64()),
            10,
            MAX_QUERY_LIMIT,
        );
        // Clients pinned to the old flat-list shape can opt out of grouping.
        let group_by_process = args
            .get("group_by_process")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };

        let (graph, _indexes, fts) = self.load_cached_indexes(&snap_path)?;
        let offset = requested_offset(args, "query")?;
        // Several words may name declarations that rank far below files: rank
        // every match like the CLI, so that the first page is the same with
        // and without `offset`.
        let lists_names = may_list_symbols(query_text);
        let mut all_results = fts.search(
            &graph,
            query_text,
            None,
            if offset.is_some() || lists_names {
                graph.iter_nodes().count()
            } else {
                limit
            },
        );
        if lists_names {
            let third_party = code_explorer_core::config::third_party::ThirdPartyIndex::from_graph(
                &graph,
                &code_explorer_core::config::third_party::ThirdPartyPolicy::default(),
            );
            rank_listed_symbols(&mut all_results, query_text, |path| {
                third_party.is_third_party(path)
            });
        }
        if offset.is_none() {
            all_results.truncate(limit);
        }
        let total = all_results.len();
        let list_id = list_fingerprint(all_results.iter().map(|hit| hit.node_id.as_str()));
        if let Some(offset) = offset {
            check_list_id(args, "query", offset, &list_id)?;
        }
        let results: Vec<_> = if let Some(offset) = offset {
            all_results.into_iter().skip(offset).take(limit).collect()
        } else {
            all_results
        };

        // Opt-out path: flat results, using the same snapshot FTS data as CLI search.
        if !group_by_process {
            let results_json: Vec<Value> = results.iter().map(fts_result_to_json).collect();
            let mut response = json!({
                "content": [{
                    "type": "text",
                    "text": serde_json::to_string_pretty(&results_json).unwrap_or_else(|_| "[]".to_string())
                }],
                "_meta": {
                    "hint": hints::hint_for("query"),
                    "resultCount": results.len(),
                }
            });
            if let Some(offset) = offset {
                add_page_meta(&mut response, total, offset, results.len(), &list_id);
            }
            return Ok(response);
        }

        // Group by Process using the snapshot's STEP_IN_PROCESS edges.
        // Symbols with no process parent go to `definitions` (fallback bucket).
        let mut processes_map: HashMap<String, Value> = HashMap::new();
        let mut process_symbols: Vec<Value> = Vec::new();
        let mut definitions: Vec<Value> = Vec::new();

        let browse = self.browse_index(&snap_path, &graph);
        let symbol_to_processes = &browse.processes;
        let process_step_counts = &browse.step_counts;

        for r in &results {
            let base = fts_result_to_json(r);
            if let Some(parents) = symbol_to_processes.get(&r.node_id) {
                for (proc_id, step_idx) in parents {
                    let mut enriched = base.clone();
                    enriched["process_id"] = json!(proc_id);
                    enriched["step_index"] = json!(step_idx);
                    process_symbols.push(enriched);

                    processes_map.entry(proc_id.clone()).or_insert_with(|| {
                        if let Some(pn) = graph.get_node(proc_id) {
                            let proc_type = pn
                                .properties
                                .process_type
                                .as_ref()
                                .map(|t| format!("{t:?}"))
                                .unwrap_or_else(|| "unknown".into());
                            let name = pn.properties.name.clone();
                            let description = pn.properties.description.clone();
                            json!({
                                "process_id": proc_id,
                                "name": name,
                                "description": description,
                                "process_type": proc_type,
                                "step_count": process_step_counts.get(proc_id).copied().unwrap_or(0),
                            })
                        } else {
                            json!({"process_id": proc_id})
                        }
                    });
                }
            } else {
                definitions.push(base);
            }
        }

        // Sort processes by descending step_count so the most substantial
        // flows show first in the agent's view.
        let mut processes_vec: Vec<Value> = processes_map.into_values().collect();
        processes_vec.sort_by(|a, b| {
            let sa = a.get("step_count").and_then(|v| v.as_u64()).unwrap_or(0);
            let sb = b.get("step_count").and_then(|v| v.as_u64()).unwrap_or(0);
            sb.cmp(&sa).then_with(|| {
                if offset.is_some() {
                    a["process_id"].as_str().cmp(&b["process_id"].as_str())
                } else {
                    std::cmp::Ordering::Equal
                }
            })
        });

        let mut response = json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&json!({
                    "processes": processes_vec,
                    "process_symbols": process_symbols,
                    "definitions": definitions,
                })).unwrap_or_else(|_| "{}".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("query"),
                "resultCount": results.len(),
                "processCount": processes_vec.len(),
            }
        });
        if let Some(offset) = offset {
            add_page_meta(&mut response, total, offset, results.len(), &list_id);
        }
        Ok(response)
    }

    async fn tool_context(&mut self, args: &Value) -> Result<Value> {
        let name = args.get("name").and_then(|v| v.as_str()).ok_or_else(|| {
            McpError::InvalidArguments {
                tool: "context".into(),
                reason: "Missing required 'name' parameter".into(),
            }
        })?;

        let exclude_tests = args
            .get("exclude_tests")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let include_source = match args.get("include_source") {
            None => false,
            Some(value) => value.as_bool().ok_or_else(|| McpError::InvalidArguments {
                tool: "context".into(),
                reason: "include_source must be a boolean".into(),
            })?,
        };
        let is_excluded = |n: &code_explorer_core::graph::types::GraphNode| {
            exclude_tests && code_explorer_core::test_paths::is_test_symbol(&n.properties)
        };
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let uid = args.get("uid").and_then(|v| v.as_str());
        let file_filter = args.get("file").and_then(|v| v.as_str());

        // Previously this tool issued a Cypher query using map literals
        // (`collect(DISTINCT {rel: ..., target: ...})`). The default
        // in-memory Cypher executor does not support map literal syntax,
        // so the query always failed to parse on real data. Implement the
        // 360° lookup directly against the loaded snapshot — same pattern
        // as `tool_impact` below.
        let entry = self.resolve_repo(repo_name)?;
        let snap_path = std::path::Path::new(&entry.storage_path).join("graph.bin");
        let query_start = Instant::now();
        let graph = self.load_cached_snapshot(&snap_path)?;

        let node_id = code_explorer_core::symbol::selection::select_symbol_with_test_filter(
            &graph,
            uid.unwrap_or(name),
            file_filter,
            exclude_tests,
        )?
        .map(|n| n.id.clone());

        let Some(node_id) = node_id else {
            let duration = query_start.elapsed();
            return Ok(json!({
                "content": [{
                    "type": "text",
                    "text": format!("Symbol '{}' not found.", name)
                }],
                "_meta": {
                    "hint": hints::hint_for("context"),
                    "durationMs": duration.as_millis() as u64,
                    "enrichment": json!(null)
                }
            }));
        };

        // Build outgoing / incoming relationship lists by iterating the graph.
        // Deduplicate on (rel_type, other_id) to match the old
        // `collect(DISTINCT ...)` semantics.
        let mut outgoing_seen = std::collections::HashSet::new();
        let mut incoming_seen = std::collections::HashSet::new();
        let mut outgoing: Vec<Value> = Vec::new();
        let mut incoming: Vec<Value> = Vec::new();
        for rel in graph.iter_relationships() {
            if exclude_tests
                && [&rel.source_id, &rel.target_id]
                    .iter()
                    .any(|id| graph.get_node(id).is_some_and(&is_excluded))
            {
                continue;
            }
            let rel_type = rel.rel_type.as_str();
            if rel.source_id == node_id
                && outgoing_seen.insert((rel_type, rel.target_id.clone()))
                && outgoing.len() < MAX_EDGES_PER_DIRECTION
            {
                let target_name = graph
                    .get_node(&rel.target_id)
                    .map(|n| n.properties.name.clone())
                    .unwrap_or_default();
                outgoing.push(json!({
                    "rel": rel_type,
                    "target": target_name,
                    "targetId": rel.target_id,
                    "confidence": rel.confidence,
                    "reason": rel.reason,
                }));
            }
            if rel.target_id == node_id
                && incoming_seen.insert((rel_type, rel.source_id.clone()))
                && incoming.len() < MAX_EDGES_PER_DIRECTION
            {
                let source_name = graph
                    .get_node(&rel.source_id)
                    .map(|n| n.properties.name.clone())
                    .unwrap_or_default();
                incoming.push(json!({
                    "rel": rel_type,
                    "source": source_name,
                    "sourceId": rel.source_id,
                    "confidence": rel.confidence,
                    "reason": rel.reason,
                }));
            }
        }

        let outgoing_total = outgoing_seen.len();
        let incoming_total = incoming_seen.len();
        let outgoing_truncated = outgoing_total > outgoing.len();
        let incoming_truncated = incoming_total > incoming.len();
        if outgoing_truncated {
            tracing::warn!(
                total = outgoing_total,
                "context: truncating outgoing edges to {}",
                MAX_EDGES_PER_DIRECTION
            );
        }
        if incoming_truncated {
            tracing::warn!(
                total = incoming_total,
                "context: truncating incoming edges to {}",
                MAX_EDGES_PER_DIRECTION
            );
        }

        let node = graph.get_node(&node_id).expect("node_id was just resolved");
        let p = &node.properties;
        let mut node_json = json!({
            "id": node.id,
            "label": node.label.as_str(),
            "name": p.name,
            "filePath": p.file_path,
            "startLine": p.start_line,
            "endLine": p.end_line,
            "livenessStatus":p.liveness_status.as_deref().unwrap_or("unknown"),
            "livenessReason": if exclude_tests { None } else { p.liveness_reason.as_ref() },
        });
        let details = context_source::for_node(
            std::path::Path::new(&entry.path),
            &graph,
            node,
            include_source,
            || self.check_source_access(&entry.path, &p.file_path).is_ok(),
        );
        if let Some(signature) = details.signature {
            node_json["signature"] = json!(signature);
        }
        if let Some(source) = details.source {
            match source {
                Ok(excerpt) => {
                    node_json["source"] = json!(excerpt.text);
                    node_json["source_truncated"] = json!(excerpt.truncated);
                }
                Err(reason) => node_json["source_unavailable"] = json!(reason),
            }
        }

        let mut enrichment = Self::collect_enrichment_for_node(&graph, &node_id);
        if exclude_tests {
            enrichment["livenessReason"] = Value::Null;
        }
        let duration = query_start.elapsed();
        if duration.as_secs() > 5 {
            tracing::warn!(
                node_id = %node_id,
                duration_ms = duration.as_millis() as u64,
                "Slow context lookup detected"
            );
        }

        let dispatches_to: Vec<_> = graph.iter_relationships().filter(|r| r.target_id == node_id && r.rel_type == RelationshipType::Implements)
                .filter(|r| graph.get_node(&r.source_id).is_some_and(|n| n.label == NodeLabel::Method && !is_excluded(n)))
                .map(|r| {
                    let owners: Vec<_> = graph.iter_relationships().filter(|owner| owner.target_id == r.source_id && owner.rel_type == RelationshipType::HasMethod)
                        .map(|owner| owner.source_id.as_str()).collect();
                    let registrations: Vec<_> = graph.iter_relationships().filter(|di| owners.contains(&di.target_id.as_str()) && di.rel_type == RelationshipType::DependsOn)
                        .filter_map(|di| graph.get_node(&di.source_id)).filter(|n| n.properties.framework.as_deref() == Some("aspnet-di") && !is_excluded(n))
                        .map(|n| json!({"id":n.id,"filePath":n.properties.file_path,"startLine":n.properties.start_line})).collect();
                    json!({"targetId":r.source_id,"confidence":r.confidence,"reason":r.reason,
                        "kind":"structural-dispatch-candidate", "diRegistrations":registrations})
                }).collect();

        let results = vec![json!({
            "n": node_json,
            "outgoing": outgoing,
            "outgoing_total": outgoing_total,
            "outgoing_truncated": outgoing_truncated,
            "incoming": incoming,
            "incoming_total": incoming_total,
            "incoming_truncated": incoming_truncated,
            "dispatchesTo": dispatches_to,
        })];

        Ok(json!({
            "content": [{
                "type": "text",
                "text": query::format_query_result(&results)
            }],
            "_meta": {
                "hint": hints::hint_for("context"),
                "durationMs": duration.as_millis() as u64,
                "enrichment": enrichment
            }
        }))
    }

    async fn tool_path(&mut self, args: &Value) -> Result<Value> {
        let invalid = |reason: String| McpError::InvalidArguments {
            tool: "path".into(),
            reason,
        };
        let parameters = args
            .as_object()
            .ok_or_else(|| invalid("Parameters must be an object".into()))?;
        for name in parameters.keys() {
            if !matches!(name.as_str(), "from" | "to" | "rel" | "max_depth" | "repo") {
                return Err(invalid(format!(
                    "Unknown parameter '{name}'; use 'rel' for the relationship"
                )));
            }
        }
        if args.get("repo").is_some_and(|value| !value.is_string()) {
            return Err(invalid("repo must be a string".into()));
        }
        let from = args
            .get("from")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("Missing required 'from' parameter".into()))?;
        let to = args
            .get("to")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("Missing required 'to' parameter".into()))?;
        let rel = match args.get("rel") {
            None => "CALLS",
            Some(value) => value
                .as_str()
                .ok_or_else(|| invalid("rel must be a relationship name".into()))?,
        };
        let relation = RelationshipType::from_str_type(rel)
            .ok_or_else(|| invalid(format!("Unknown relationship '{rel}'")))?;
        let max_depth = match args.get("max_depth") {
            None => code_explorer_core::path::DEFAULT_MAX_DEPTH,
            Some(value) => value
                .as_u64()
                .filter(|n| *n <= code_explorer_core::path::MAX_DEPTH as u64)
                .ok_or_else(|| {
                    invalid(format!(
                        "max_depth must be an integer between 0 and {}",
                        code_explorer_core::path::MAX_DEPTH
                    ))
                })? as usize,
        };
        let snap_path = {
            let entry = self.resolve_repo(args.get("repo").and_then(Value::as_str))?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;
        let result = code_explorer_core::path::find_path(&graph, from, to, relation, max_depth)
            .map_err(|e| match e {
                code_explorer_core::path::PathError::Ambiguous(ambiguity) => {
                    McpError::AmbiguousSymbol(ambiguity)
                }
                other => invalid(other.to_string()),
            })?;
        Ok(json!({
            "content": [{"type": "text", "text": serde_json::to_string_pretty(&result)?}],
            "_meta": {"found": result.found, "relation": rel, "maxDepth": max_depth}
        }))
    }

    async fn tool_impact(&mut self, args: &Value) -> Result<Value> {
        let target = args.get("target").and_then(|v| v.as_str()).ok_or_else(|| {
            McpError::InvalidArguments {
                tool: "impact".into(),
                reason: "Missing required 'target' parameter".into(),
            }
        })?;

        if target.trim().is_empty() {
            return Err(McpError::InvalidArguments {
                tool: "impact".into(),
                reason: "Impact target cannot be empty. Provide a symbol name or ID.".into(),
            });
        }

        let exclude_tests = args
            .get("exclude_tests")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let direction = args
            .get("direction")
            .and_then(|v| v.as_str())
            .unwrap_or("both");
        let max_depth = args
            .get("max_depth")
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
            .clamp(1, MAX_IMPACT_DEPTH as u64) as usize;

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;
        let target_node = code_explorer_core::symbol::selection::select_symbol_with_test_filter(
            &graph,
            target,
            None,
            exclude_tests,
        )?
        .ok_or_else(|| McpError::Internal(format!("Symbol '{target}' not found")))?;
        let expand_owners = args
            .get("expand_owners")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let impact = analyze_impact_with_options(
            graph.as_ref(),
            &target_node.id,
            max_depth,
            ImpactOptions {
                expand_owners,
                exclude_tests,
            },
        )
        .ok_or_else(|| McpError::Internal(format!("Symbol '{}' not found in graph", target)))?;

        let format_rows = |rows: &[ImpactNode]| -> Vec<Value> {
            rows.iter()
                .filter_map(|impact_node| {
                    let node = graph.get_node(&impact_node.id)?;
                    Some(json!({
                        "name": node.properties.name,
                        "id": node.id,
                        "filePath": node.properties.file_path,
                        "label": node.label.as_str(),
                        "depth": impact_node.depth,
                    }))
                })
                .collect()
        };

        let mut all_results: Vec<Value> = Vec::new();

        if direction == "upstream" || direction == "both" {
            let callers = format_rows(&impact.upstream.nodes);
            all_results.push(json!({
                "direction": "upstream",
                "callers": callers,
                "warning": "Results may be incomplete; 0 is not proof of absence because static analysis can miss relationships.",
            }));
        }

        if direction == "downstream" || direction == "both" {
            let callees = format_rows(&impact.downstream.nodes);
            all_results.push(json!({
                "direction": "downstream",
                "callees": callees,
                "warning": "Results may be incomplete; 0 is not proof of absence because static analysis can miss relationships.",
            }));
        }

        // Collect enrichment for the target node(s)
        let enrichment = Self::collect_enrichment_for_node(&graph, &impact.target.id);

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&all_results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("impact"),
                "warning": "A zero count is not proof of absence; static analysis can miss relationships.",
                "target": target,
                "direction": direction,
                "maxDepth": max_depth,
                "expandOwners": expand_owners,
                "matchedTargetId": impact.target.id,
                "counts": {
                    "upstream": impact.upstream.total(),
                    "downstream": impact.downstream.total(),
                    "total": impact.upstream.total() + impact.downstream.total()
                },
                "depthCounts": {
                    "upstream": impact.upstream.depth_counts,
                    "downstream": impact.downstream.depth_counts
                },
                "enrichment": enrichment
            }
        }))
    }

    async fn tool_detect_changes(&mut self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let max_upstream_depth = args
            .get("max_upstream_depth")
            .and_then(|v| v.as_u64())
            .unwrap_or(3)
            .clamp(1, MAX_IMPACT_DEPTH as u64) as usize;

        let (repo_path, snap_path) = {
            let entry = self.resolve_repo(repo_name)?;
            (
                std::path::PathBuf::from(&entry.path),
                std::path::Path::new(&entry.storage_path).join("graph.bin"),
            )
        };

        // Parse `git diff --unified=0 HEAD` to get file + line-range hunks.
        let diff_hunks = collect_git_diff_hunks(&repo_path, !self.index_storage.is_external());
        let untracked_files = collect_git_untracked(&repo_path);
        let changed_files: Vec<String> = diff_hunks.iter().map(|(p, _)| p.clone()).collect();

        // Load graph; if absent, degrade gracefully to a file-list response.
        let graph = match self.load_cached_snapshot(&snap_path) {
            Ok(g) => g,
            Err(_) => {
                return Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&json!({
                            "summary": {
                                "changed_files": changed_files.len(),
                                "changed_count": 0,
                                "affected_count": 0,
                                "risk_level": classify_risk(0, 0, changed_files.len()),
                            },
                            "changed_files": changed_files,
                            "untracked_files": untracked_files,
                            "note": "No graph snapshot available — run `code-explorer analyze` to enable symbol/process mapping.",
                            "modified": changed_files,
                            "untracked": untracked_files,
                            "totalChanges": changed_files.len() + untracked_files.len(),
                        })).unwrap_or_default()
                    }],
                    "_meta": {"hint": hints::hint_for("detect_changes")}
                }));
            }
        };

        // Identify directly-changed symbols: nodes whose line range overlaps a diff hunk.
        let mut changed_symbols: Vec<Value> = Vec::new();
        let mut changed_node_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        for (file_path, ranges) in &diff_hunks {
            let Some(node_ids) = graph.nodes_by_file(file_path) else {
                continue;
            };
            for nid in node_ids {
                let Some(node) = graph.get_node(nid) else {
                    continue;
                };
                let ns = node.properties.start_line.unwrap_or(0);
                let ne = node.properties.end_line.unwrap_or(u32::MAX);
                if ranges
                    .iter()
                    .any(|(rs, re)| ranges_overlap(ns, ne, *rs, *re))
                {
                    changed_symbols.push(json!({
                        "id": nid,
                        "name": node.properties.name,
                        "label": node.label.as_str(),
                        "filePath": file_path,
                        "startLine": ns,
                        "endLine": ne,
                    }));
                    changed_node_ids.insert(nid.clone());
                }
            }
        }

        // Build reverse causal adjacency (same filter as tool_impact).
        let want_rel = |rt: RelationshipType| {
            matches!(
                rt,
                RelationshipType::Calls
                    | RelationshipType::CallsAction
                    | RelationshipType::CallsService
                    | RelationshipType::Imports
                    | RelationshipType::Uses
                    | RelationshipType::DependsOn
                    | RelationshipType::Inherits
                    | RelationshipType::Implements
                    | RelationshipType::Extends
                    | RelationshipType::Overrides
                    | RelationshipType::RendersView
                    | RelationshipType::HandlesRoute
                    | RelationshipType::Fetches
                    | RelationshipType::MapsToEntity
            )
        };
        let mut reverse: HashMap<String, Vec<String>> = HashMap::new();
        let mut step_in_process: HashMap<String, Vec<(String, Option<u32>)>> = HashMap::new();
        for rel in graph.iter_relationships() {
            if want_rel(rel.rel_type) {
                reverse
                    .entry(rel.target_id.clone())
                    .or_default()
                    .push(rel.source_id.clone());
            }
            if rel.rel_type == RelationshipType::StepInProcess {
                step_in_process
                    .entry(rel.source_id.clone())
                    .or_default()
                    .push((rel.target_id.clone(), rel.step));
            }
        }

        // BFS upstream from changed nodes to collect transitively-affected nodes.
        let mut affected: std::collections::HashSet<String> = changed_node_ids.clone();
        let mut queue: std::collections::VecDeque<(String, usize)> = changed_node_ids
            .iter()
            .map(|id| (id.clone(), 0usize))
            .collect();
        while let Some((node, depth)) = queue.pop_front() {
            if depth >= max_upstream_depth {
                continue;
            }
            if let Some(neighbors) = reverse.get(&node) {
                for n in neighbors {
                    if affected.insert(n.clone()) {
                        queue.push_back((n.clone(), depth + 1));
                    }
                }
            }
        }

        // Collect affected processes: any Process that has a step node in `affected`.
        let mut affected_process_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        for nid in &affected {
            if let Some(procs) = step_in_process.get(nid) {
                for (pid, _) in procs {
                    affected_process_ids.insert(pid.clone());
                }
            }
        }
        let affected_processes: Vec<Value> = affected_process_ids
            .iter()
            .filter_map(|pid| {
                let pn = graph.get_node(pid)?;
                Some(json!({
                    "id": pid,
                    "name": pn.properties.name,
                    "description": pn.properties.description,
                    "stepCount": pn.properties.step_count,
                }))
            })
            .collect();

        // Sample the top-N non-direct affected nodes so agents see concrete
        // examples of the blast radius without exploding response size.
        let mut affected_sample: Vec<Value> = Vec::new();
        for nid in affected
            .iter()
            .filter(|id| !changed_node_ids.contains(*id))
            .take(25)
        {
            if let Some(n) = graph.get_node(nid) {
                affected_sample.push(json!({
                    "id": nid,
                    "name": n.properties.name,
                    "label": n.label.as_str(),
                    "filePath": n.properties.file_path,
                }));
            }
        }

        let risk_level = classify_risk(
            changed_symbols.len(),
            affected.len().saturating_sub(changed_symbols.len()),
            affected_processes.len(),
        );

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&json!({
                    "summary": {
                        "changed_files": changed_files.len(),
                        "changed_count": changed_symbols.len(),
                        "affected_count": affected.len().saturating_sub(changed_symbols.len()),
                        "affected_processes": affected_processes.len(),
                        "risk_level": risk_level,
                    },
                    "changed_files": changed_files,
                    "untracked_files": untracked_files,
                    "changed_symbols": changed_symbols,
                    "affected_sample": affected_sample,
                    "affected_processes": affected_processes,
                    // Backward-compat fields for older MCP clients:
                    "modified": changed_files,
                    "untracked": untracked_files,
                    "totalChanges": changed_files.len() + untracked_files.len(),
                })).unwrap_or_default()
            }],
            "_meta": {
                "hint": hints::hint_for("detect_changes"),
                "riskLevel": risk_level,
            }
        }))
    }

    async fn tool_rename(&mut self, args: &Value) -> Result<Value> {
        let target = args.get("target").and_then(|v| v.as_str()).ok_or_else(|| {
            McpError::InvalidArguments {
                tool: "rename".into(),
                reason: "Missing required 'target' parameter".into(),
            }
        })?;

        let new_name = args
            .get("new_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "rename".into(),
                reason: "Missing required 'new_name' parameter".into(),
            })?;

        if !code_explorer_core::symbol::is_valid_replacement_name(new_name) {
            return Err(McpError::InvalidArguments {
                tool: "rename".into(),
                reason: "new_name must be a single valid identifier, without whitespace or source syntax".into(),
            });
        }

        // dry_run defaults to true — the tool never mutates files unless the
        // caller explicitly opts in. Apply path is intentionally deferred;
        // agents should feed the returned patches to their editor.
        let dry_run = args
            .get("dry_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if self.index_storage.is_external() && !dry_run {
            return Err(McpError::InvalidArguments {
                tool: "rename".into(),
                reason: "Applying a rename is unavailable with --storage-dir; use dry_run=true to preview edits".into(),
            });
        }

        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let (repo_path, snap_path) = {
            let entry = self.resolve_repo(repo_name)?;
            (
                std::path::PathBuf::from(&entry.path),
                std::path::Path::new(&entry.storage_path).join("graph.bin"),
            )
        };

        let graph = self.load_cached_snapshot(&snap_path)?;

        let target_node = select_symbol(&graph, target, None)?
            .ok_or_else(|| McpError::Internal(format!("Symbol '{target}' not found")))?;
        let target_ids = std::collections::HashSet::from([target_node.id.clone()]);
        let target = target_node.properties.name.as_str();
        if let Some(kind) = code_explorer_core::symbol::unsupported_rename_target(target_node) {
            return Err(McpError::InvalidArguments {
                tool: "rename".into(),
                reason: format!(
                    "'{target}' is {kind}; whole-word replacement cannot rename it safely"
                ),
            });
        }

        // Collect source node ids of every edge pointing AT the target.
        // We restrict to edges that semantically imply a textual name use.
        let ref_edges: Vec<(String, RelationshipType)> = graph
            .iter_relationships()
            .filter(|r| target_ids.contains(&r.target_id))
            .filter(|r| {
                matches!(
                    r.rel_type,
                    RelationshipType::Calls
                        | RelationshipType::Uses
                        | RelationshipType::Imports
                        | RelationshipType::Inherits
                        | RelationshipType::Implements
                        | RelationshipType::Extends
                        | RelationshipType::Overrides
                        | RelationshipType::CallsAction
                        | RelationshipType::CallsService
                )
            })
            .map(|r| (r.source_id.clone(), r.rel_type))
            .collect();

        // `graph_edits` = token occurrences inside a node whose relationship
        // to the target is graph-confirmed. Confidence 0.9–1.0.
        let mut graph_edits: Vec<Value> = Vec::new();
        let mut covered: std::collections::HashSet<(String, u32, u32)> =
            std::collections::HashSet::new();

        let word_re = regex::Regex::new(&format!(r"\b{}\b", regex::escape(target))).ok();

        // 1) Definition sites.
        for tid in &target_ids {
            if let Some(tn) = graph.get_node(tid) {
                if let Some(re) = word_re.as_ref() {
                    for edit in scan_node_occurrences(&repo_path, tn, re, new_name) {
                        let key = (
                            edit.get("file")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            edit.get("line").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                            edit.get("col").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                        );
                        if covered.insert(key) {
                            let mut ed = edit;
                            ed["confidence"] = json!(1.0);
                            ed["reason"] = json!("definition");
                            graph_edits.push(ed);
                        }
                    }
                }
            }
        }

        // 2) Reference sites (scoped by source node's line range).
        let mut seen_sources = std::collections::HashSet::new();
        for (src_id, rel_type) in &ref_edges {
            if !seen_sources.insert(src_id.clone()) {
                continue;
            }
            let Some(src) = graph.get_node(src_id) else {
                continue;
            };
            if let Some(re) = word_re.as_ref() {
                for edit in scan_node_occurrences(&repo_path, src, re, new_name) {
                    let key = (
                        edit.get("file")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        edit.get("line").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                        edit.get("col").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                    );
                    if covered.insert(key) {
                        let mut ed = edit;
                        ed["confidence"] = json!(0.9);
                        ed["reason"] = json!(format!("reference via {}", rel_type.as_str()));
                        graph_edits.push(ed);
                    }
                }
            }
        }

        // `text_search_edits` = everything else ripgrep finds for \btarget\b
        // that isn't already in graph_edits. Lower confidence — the agent
        // should review. Respects .gitignore via the `ignore` crate.
        let text_search_edits: Vec<Value> = if let Some(re) = word_re.as_ref() {
            scan_repo_for_identifier(&repo_path, re, new_name, &covered)
        } else {
            Vec::new()
        };

        let files_affected: std::collections::HashSet<String> = graph_edits
            .iter()
            .chain(text_search_edits.iter())
            .filter_map(|e| e.get("file").and_then(|v| v.as_str()).map(String::from))
            .collect();

        // Apply phase: only when dry_run=false AND every edit is high-confidence.
        // Never auto-apply text_search_edits — they require human review.
        let applied = if !dry_run && !graph_edits.is_empty() {
            Some(
                apply_edits_to_disk(&repo_path, &graph_edits)
                    .map_err(|e| McpError::Internal(format!("rename failed: {e}")))?,
            )
        } else {
            None
        };

        let target_nodes_json: Vec<Value> = target_ids
            .iter()
            .filter_map(|id| graph.get_node(id))
            .map(|n| {
                json!({
                    "id": n.id,
                    "name": n.properties.name,
                    "label": n.label.as_str(),
                    "filePath": n.properties.file_path,
                    "startLine": n.properties.start_line,
                    "endLine": n.properties.end_line,
                })
            })
            .collect();

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&json!({
                    "status": "success",
                    "target": target,
                    "new_name": new_name,
                    "dry_run": dry_run,
                    "files_affected": files_affected.len(),
                    "total_edits": graph_edits.len() + text_search_edits.len(),
                    "graph_edits_count": graph_edits.len(),
                    "text_search_edits_count": text_search_edits.len(),
                    "target_nodes": target_nodes_json,
                    "graph_edits": graph_edits,
                    "text_search_edits": text_search_edits,
                    "applied": applied,
                })).unwrap_or_default()
            }],
            "_meta": {
                "hint": hints::hint_for("rename"),
                "dryRun": dry_run,
            }
        }))
    }

    async fn tool_cypher(&mut self, args: &Value) -> Result<Value> {
        let cypher = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| {
            McpError::InvalidArguments {
                tool: "cypher".into(),
                reason: "Missing required 'query' parameter".into(),
            }
        })?;

        // Reject write queries
        if query::is_write_query(cypher) {
            return Err(McpError::WriteQueryRejected);
        }

        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let storage = std::path::PathBuf::from(&self.resolve_repo(repo_name)?.storage_path);
        self.load_cached_snapshot(&storage.join("graph.bin"))?;
        let db_path = storage.join("db");
        let adapter = self.pool.get_or_open(&db_path).map_err(McpError::Db)?;

        let query_start = Instant::now();
        let (mut results, total_rows) = adapter
            .execute_query_with_total(cypher)
            .map_err(McpError::Db)?;
        let duration = query_start.elapsed();

        if duration.as_secs() > 5 {
            tracing::warn!(
                query = %cypher,
                duration_ms = duration.as_millis() as u64,
                "Slow Cypher query detected"
            );
        }

        let truncated = total_rows > 1000;
        if truncated {
            tracing::warn!(
                total_rows = total_rows,
                "Query returned {} results, truncating to 1000",
                total_rows
            );
            results.truncate(1000);
        }

        Ok(json!({
            "content": [{
                "type": "text",
                "text": query::format_query_result(&results)
            }],
            "_meta": {
                "hint": hints::hint_for("cypher"),
                "rowCount": results.len(),
                "totalRows": total_rows,
                "truncated": truncated,
                "durationMs": duration.as_millis() as u64
            }
        }))
    }

    async fn tool_hotspots(&self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let since_days = args
            .get("since_days")
            .and_then(|v| v.as_u64())
            .unwrap_or(90) as u32;
        let limit = args.get("limit").and_then(|v| v.as_u64());
        let limit = clamp_limit(limit, 20, MAX_ANALYTICS_LIMIT);

        let entry = self.resolve_repo(repo_name)?;
        let repo_path = std::path::Path::new(&entry.path);

        let mut hotspots =
            match code_explorer_git::hotspots::analyze_hotspots(repo_path, since_days) {
                Ok(hotspots) => hotspots,
                Err(HotspotError::NotGitRepo(_)) => {
                    return Err(git_history_required_error("hotspots"))
                }
                Err(e) => return Err(McpError::Internal(e.to_string())),
            };

        hotspots.truncate(limit);

        let results: Vec<Value> = hotspots
            .iter()
            .map(|h| serde_json::to_value(h).unwrap_or_default())
            .collect();

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("hotspots"),
                "resultCount": results.len(),
                "sinceDays": since_days
            }
        }))
    }

    async fn tool_coupling(&self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let min_shared = args.get("min_shared").and_then(|v| v.as_u64()).unwrap_or(3) as u32;
        let limit = args.get("limit").and_then(|v| v.as_u64());
        let limit = clamp_limit(limit, 20, MAX_ANALYTICS_LIMIT);

        let entry = self.resolve_repo(repo_name)?;
        let repo_path = std::path::Path::new(&entry.path);

        let mut couplings =
            match code_explorer_git::coupling::analyze_coupling(repo_path, min_shared, Some(180)) {
                Ok(couplings) => couplings,
                Err(CouplingError::NotGitRepo(_)) => {
                    return Err(git_history_required_error("coupling"))
                }
                Err(e) => return Err(McpError::Internal(e.to_string())),
            };

        couplings.truncate(limit);

        let results: Vec<Value> = couplings
            .iter()
            .map(|c| serde_json::to_value(c).unwrap_or_default())
            .collect();

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("coupling"),
                "resultCount": results.len(),
                "minShared": min_shared
            }
        }))
    }

    async fn tool_ownership(&self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let limit = args.get("limit").and_then(|v| v.as_u64());
        let limit = clamp_limit(limit, 20, MAX_ANALYTICS_LIMIT);

        let entry = self.resolve_repo(repo_name)?;
        let repo_path = std::path::Path::new(&entry.path);

        let mut ownerships = match code_explorer_git::ownership::analyze_ownership(repo_path) {
            Ok(ownerships) => ownerships,
            Err(OwnershipError::NotGitRepo(_)) => {
                return Err(git_history_required_error("ownership"));
            }
            Err(e) => return Err(McpError::Internal(e.to_string())),
        };

        ownerships.truncate(limit);

        let results: Vec<Value> = ownerships
            .iter()
            .map(|o| serde_json::to_value(o).unwrap_or_default())
            .collect();

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("ownership"),
                "resultCount": results.len()
            }
        }))
    }

    async fn tool_coverage(&mut self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let target = args.get("target").and_then(|v| v.as_str());

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };

        let graph = self.load_cached_snapshot(&snap_path)?;

        // Build class -> methods index. Dead-code status comes from the
        // `is_dead_candidate` property already computed by the dead-code phase,
        // so we no longer need to recompute incoming-call sets here.
        let mut class_methods: HashMap<String, Vec<String>> = HashMap::new();
        for rel in graph.iter_relationships() {
            if rel.rel_type == RelationshipType::HasMethod {
                class_methods
                    .entry(rel.source_id.clone())
                    .or_default()
                    .push(rel.target_id.clone());
            }
        }

        let result = if let Some(target_name) = target {
            // Single class coverage
            let class_node = select_symbol(&graph, target_name, None)?.filter(|n| {
                matches!(
                    n.label,
                    NodeLabel::Class | NodeLabel::Service | NodeLabel::Controller
                )
            });

            if let Some(cn) = class_node {
                let methods = class_methods.get(&cn.id).cloned().unwrap_or_default();
                let total = methods.len();
                let traced = methods
                    .iter()
                    .filter(|mid| {
                        graph
                            .get_node(mid)
                            .is_some_and(|n| n.properties.is_traced == Some(true))
                    })
                    .count();
                // Use the `is_dead_candidate` property computed by the dead-code phase,
                // which correctly excludes entry points, tests, interface methods,
                // view scripts, and ControllerAction-paired methods. Recomputing
                // dead-status here from incoming_calls alone overcounts dead methods.
                let dead = methods
                    .iter()
                    .filter(|mid| {
                        graph.get_node(mid).is_some_and(|n| {
                            n.properties.liveness_status.is_some()
                                && n.properties.is_dead_candidate == Some(true)
                        })
                    })
                    .count();

                json!({
                    "class": cn.properties.name,
                    "totalMethods": total,
                    "tracedMethods": traced,
                    "deadCodeCandidates": dead,
                    "unknownUsage": methods.iter().filter(|id| graph.get_node(id).is_some_and(|n| n.properties.liveness_status.as_deref().unwrap_or("unknown") == "unknown")).count(),
                    "runtimeCoverage": "unknown", "traceEvidence": "static-instrumentation-only",
                    "methods": methods.iter().filter_map(|id| graph.get_node(id)).map(|n| json!({"id":n.id,"name":n.properties.name,"livenessStatus":n.properties.liveness_status.as_deref().unwrap_or("unknown"),"livenessReason":n.properties.liveness_reason})).collect::<Vec<_>>(),
                    "coveragePct": if total > 0 { (traced as f64 / total as f64 * 100.0).round() } else { 0.0 }
                })
            } else {
                json!({"error": format!("Class '{}' not found", target_name)})
            }
        } else {
            // Global coverage
            let all_methods: Vec<_> = graph
                .iter_nodes()
                .filter(|n| n.label == NodeLabel::Method || n.label == NodeLabel::Function)
                .collect();
            let total = all_methods.len();
            let traced = all_methods
                .iter()
                .filter(|n| n.properties.is_traced == Some(true))
                .count();
            // Same fix as the per-class branch: use is_dead_candidate from the
            // dead-code phase, which respects entry-point/test/interface exclusions.
            let dead = all_methods
                .iter()
                .filter(|n| {
                    n.properties.liveness_status.is_some()
                        && n.properties.is_dead_candidate == Some(true)
                })
                .count();

            json!({
                "totalMethods": total,
                "tracedMethods": traced,
                "deadCodeCandidates": dead,
                "unknownUsage": all_methods.iter().filter(|n| n.properties.liveness_status.as_deref().unwrap_or("unknown") == "unknown").count(),
                "runtimeCoverage": "unknown", "traceEvidence": "static-instrumentation-only",
                "coveragePct": if total > 0 { (traced as f64 / total as f64 * 100.0).round() } else { 0.0 }
            })
        };

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&result).unwrap_or_default()
            }],
            "_meta": {
                "hint": hints::hint_for("coverage")
            }
        }))
    }

    async fn tool_diagram(&mut self, args: &Value) -> Result<Value> {
        let target = args.get("target").and_then(|v| v.as_str()).ok_or_else(|| {
            McpError::InvalidArguments {
                tool: "diagram".into(),
                reason: "Missing required 'target' parameter".into(),
            }
        })?;

        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let diagram_type = args
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("flowchart");

        // The MCP diagram tool currently only emits Mermaid `graph TD` flowcharts.
        // Reject other types up front instead of silently ignoring them — the
        // previous behaviour echoed `diagramType` in `_meta` while always
        // returning a flowchart, misleading callers.
        if diagram_type != "flowchart" {
            return Err(McpError::InvalidArguments {
                tool: "diagram".into(),
                reason: format!(
                    "Unsupported diagram type '{}'; only 'flowchart' is supported",
                    diagram_type
                ),
            });
        }

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };

        let graph = self.load_cached_snapshot(&snap_path)?;

        let start_node = select_symbol(&graph, target, None)?
            .ok_or_else(|| McpError::Internal(format!("Symbol '{target}' not found")))?;

        // Generate simple flowchart showing calls from this symbol's methods
        let mut lines = Vec::new();
        lines.push("graph TD".to_string());

        let node_id = &start_node.id;
        let node_name = &start_node.properties.name;
        lines.push(format!(
            "    {}[\"{}\"]",
            sanitize_mermaid_id(node_id),
            escape_mermaid_label(node_name)
        ));

        // Pre-build set of child IDs to avoid O(E^2) inner loop
        let child_ids: std::collections::HashSet<&str> = graph
            .iter_relationships()
            .filter(|r| {
                r.source_id == *node_id
                    && matches!(
                        r.rel_type,
                        RelationshipType::HasMethod | RelationshipType::HasAction
                    )
            })
            .map(|r| r.target_id.as_str())
            .collect();

        // Find methods and their calls
        for rel in graph.iter_relationships() {
            if (&rel.source_id == node_id || child_ids.contains(rel.source_id.as_str()))
                && matches!(
                    rel.rel_type,
                    RelationshipType::Calls
                        | RelationshipType::CallsAction
                        | RelationshipType::CallsService
                )
            {
                if let Some(target_node) = graph.get_node(&rel.target_id) {
                    let src_name = graph
                        .get_node(&rel.source_id)
                        .map(|n| n.properties.name.as_str())
                        .unwrap_or("?");
                    lines.push(format!(
                        "    {}[\"{}\"] --> {}[\"{}\"]",
                        sanitize_mermaid_id(&rel.source_id),
                        escape_mermaid_label(src_name),
                        sanitize_mermaid_id(&rel.target_id),
                        escape_mermaid_label(&target_node.properties.name),
                    ));
                }
            }
        }

        if lines.len() == 2 {
            // No calls found, show class members instead
            for rel in graph.iter_relationships() {
                if &rel.source_id == node_id && matches!(rel.rel_type, RelationshipType::HasMethod)
                {
                    if let Some(member) = graph.get_node(&rel.target_id) {
                        lines.push(format!(
                            "    {} --> {}[\"{}\"]",
                            sanitize_mermaid_id(node_id),
                            sanitize_mermaid_id(&rel.target_id),
                            escape_mermaid_label(&member.properties.name),
                        ));
                    }
                }
            }
        }

        let mermaid = lines.join("\n");

        Ok(json!({
            "content": [{
                "type": "text",
                "text": format!("```mermaid\n{}\n```", mermaid)
            }],
            "_meta": {
                "hint": hints::hint_for("diagram"),
                "diagramType": diagram_type,
                "target": target
            }
        }))
    }

    async fn tool_report(&mut self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let (repo_path, snap_path) = {
            let entry = self.resolve_repo(repo_name)?;
            (
                std::path::PathBuf::from(&entry.path),
                std::path::Path::new(&entry.storage_path).join("graph.bin"),
            )
        };
        let repo_path = repo_path.as_path();

        let graph = self.load_cached_snapshot(&snap_path)?;

        let node_count = graph.iter_nodes().count();
        let edge_count = graph.iter_relationships().count();
        let file_count = graph
            .iter_nodes()
            .filter(|n| n.label == NodeLabel::File)
            .count();
        let density = if node_count > 0 {
            edge_count as f64 / node_count as f64
        } else {
            0.0
        };

        // Git analytics
        let hotspots =
            code_explorer_git::hotspots::analyze_hotspots(repo_path, 90).unwrap_or_default();
        let couplings = code_explorer_git::coupling::analyze_coupling(repo_path, 3, Some(180))
            .unwrap_or_default();
        let ownerships =
            code_explorer_git::ownership::analyze_ownership(repo_path).unwrap_or_default();

        // Compute health score (0-100); healthy projects score ~85-95
        let mut score: f64 = 100.0;
        let hot_files = hotspots.iter().filter(|h| h.score > 0.7).count();
        score -= (hot_files as f64) * 3.0;
        let strong_couples = couplings
            .iter()
            .filter(|c| c.coupling_strength > 0.7)
            .count();
        score -= (strong_couples as f64) * 2.0;
        let orphan_files = ownerships.iter().filter(|o| o.ownership_pct < 50.0).count();
        score -= (orphan_files as f64) * 0.5;
        score = score.clamp(0.0, 100.0);

        // Derive the grade from the same rounded value surfaced to the caller
        // so the displayed score and letter grade can't disagree. Previously
        // the grade came from `score as u32` (truncation) while the displayed
        // score rounded to one decimal, so a raw score of 89.95 reported
        // `"90.0" / "B"` — the score crossed the A boundary after rounding
        // but the grade did not. Same bug pattern as health.rs / report.rs.
        let rounded_score = (score * 10.0).round() / 10.0;
        let grade = match rounded_score as u32 {
            90..=100 => "A",
            75..=89 => "B",
            60..=74 => "C",
            40..=59 => "D",
            _ => "E",
        };

        let report = json!({
            "grade": grade,
            "score": rounded_score,
            "graph": {
                "nodes": node_count,
                "edges": edge_count,
                "files": file_count,
                "density": (density * 100.0).round() / 100.0,
            },
            "hotspots": {
                "total": hotspots.len(),
                "critical": hot_files,
                "top3": hotspots.iter().take(3).map(|h| json!({
                    "path": h.path,
                    "score": (h.score * 100.0).round() / 100.0,
                    "commits": h.commit_count,
                })).collect::<Vec<_>>(),
            },
            "coupling": {
                "total": couplings.len(),
                "strong": strong_couples,
            },
            "ownership": {
                "totalFiles": ownerships.len(),
                "orphanedFiles": orphan_files,
            }
        });

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&report).unwrap_or_default()
            }],
            "_meta": {
                "hint": hints::hint_for("report")
            }
        }))
    }

    async fn tool_analyze_execution_trace(&mut self, args: &Value) -> Result<Value> {
        let trace_file = args
            .get("trace_file")
            .and_then(|v| v.as_str())
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "analyze_execution_trace".into(),
                reason: "Missing required 'trace_file' parameter".into(),
            })?;

        let repo_name = args.get("repo").and_then(|v| v.as_str());

        let (repo_path, snap_path) = {
            let entry = self.resolve_repo(repo_name)?;
            (
                std::path::PathBuf::from(&entry.path),
                std::path::Path::new(&entry.storage_path).join("graph.bin"),
            )
        };

        let graph = self.load_cached_snapshot(&snap_path)?;

        let (_, trace_content) =
            code_explorer_core::source_read::read_source(&repo_path, trace_file, None)
                .map_err(|e| McpError::Internal(format!("Failed to read trace file: {e}")))?;

        let steps = code_explorer_core::trace::parse_trace(&trace_content)
            .map_err(|e| McpError::Internal(format!("Failed to parse trace: {}", e)))?;

        let name_to_ids = code_explorer_core::trace::build_name_index(&graph);

        let mut enriched_steps = Vec::new();
        let mut matched = 0;

        for step in steps {
            let mut enriched_step = step.clone();
            let method_name_opt = step
                .get("method")
                .or(step.get("name"))
                .and_then(|v| v.as_str());

            if let Some(full_method_name) = method_name_opt {
                if let Some(node_id) = code_explorer_core::trace::resolve_method_node(
                    &graph,
                    &name_to_ids,
                    full_method_name,
                ) {
                    if let Some(node) = graph.get_node(&node_id) {
                        matched += 1;
                        if let Some(obj) = enriched_step.as_object_mut() {
                            obj.insert("nodeId".to_string(), json!(node_id));
                            obj.insert(
                                "filePath".to_string(),
                                json!(node.properties.file_path.clone()),
                            );
                            obj.insert("startLine".to_string(), json!(node.properties.start_line));
                            obj.insert("endLine".to_string(), json!(node.properties.end_line));

                            if let (Some(start), Some(end)) =
                                (node.properties.start_line, node.properties.end_line)
                            {
                                if end >= start {
                                    if let Some(source) = Self::read_code_snippet(
                                        &repo_path,
                                        &node.properties.file_path,
                                        Some(start),
                                        Some(end),
                                    ) {
                                        obj.insert("sourceCode".to_string(), json!(source));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            enriched_steps.push(enriched_step);
        }

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&json!({
                    "totalSteps": enriched_steps.len(),
                    "matchedSteps": matched,
                    "trace": enriched_steps
                })).unwrap_or_default()
            }],
            "_meta": {
                "hint": hints::hint_for("analyze_execution_trace")
            }
        }))
    }

    async fn tool_search_processes(&mut self, args: &Value) -> Result<Value> {
        struct ProcessSearchRow {
            value: Value,
            step_count: u32,
            name: String,
        }

        let query_text = args
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let query_lower = query_text.to_lowercase();
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let limit = clamp_limit(
            args.get("limit").and_then(|v| v.as_u64()),
            10,
            MAX_QUERY_LIMIT,
        );

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        let mut process_step_counts: HashMap<String, u32> = HashMap::new();
        for rel in graph.iter_relationships() {
            if rel.rel_type == RelationshipType::StepInProcess {
                *process_step_counts
                    .entry(rel.target_id.clone())
                    .or_insert(0) += 1;
            }
        }

        let mut rows: Vec<ProcessSearchRow> = graph
            .iter_nodes()
            .filter(|node| matches!(node.label, NodeLabel::Process))
            .filter(|node| {
                if query_lower.is_empty() {
                    return true;
                }
                node.properties.name.to_lowercase().contains(&query_lower)
                    || node
                        .properties
                        .description
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&query_lower)
            })
            .map(|node| {
                let step_count = process_step_counts.get(&node.id).copied().unwrap_or(0);
                let process_type = node
                    .properties
                    .process_type
                    .as_ref()
                    .map(|t| format!("{t:?}"));
                let process_id = node.id.clone();
                let name = node.properties.name.clone();
                let description = node.properties.description.clone();
                let entry_point_id = node.properties.entry_point_id.clone();
                let terminal_id = node.properties.terminal_id.clone();
                let communities = node.properties.communities.clone();
                ProcessSearchRow {
                    step_count,
                    name: name.clone(),
                    value: json!({
                        "processId": process_id,
                        "name": name,
                        "description": description,
                        "processType": process_type,
                        "stepCount": step_count,
                        "entryPointId": entry_point_id,
                        "terminalId": terminal_id,
                        "communities": communities,
                    }),
                }
            })
            .collect();

        rows.sort_by(|a, b| {
            b.step_count
                .cmp(&a.step_count)
                .then_with(|| a.name.cmp(&b.name))
        });
        rows.truncate(limit);
        let result_count = rows.len();
        let processes: Vec<Value> = rows.into_iter().map(|row| row.value).collect();

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&processes).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("search_processes"),
                "resultCount": result_count
            }
        }))
    }

    // ─── New Tools ─────────────────────────────────────────────────

    async fn tool_search_code(&mut self, args: &Value) -> Result<Value> {
        let start = Instant::now();
        let query_str = args["query"]
            .as_str()
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "search_code".into(),
                reason: "Missing required 'query' parameter".into(),
            })?;
        if query_str.trim().is_empty() {
            return Err(McpError::InvalidArguments {
                tool: "search_code".into(),
                reason: "Search query cannot be empty. Provide a symbol or search terms.".into(),
            });
        }
        let repo_name = args["repo"].as_str();
        let page_limit = clamp_limit(args["limit"].as_u64(), 8, 20);
        let offset = requested_offset(args, "search_code")?;
        let limit = if offset.is_some() {
            usize::MAX
        } else {
            page_limit
        };
        // Post-retrieval LLM reranking (opt-in). Requires ~/.codeexplorer/chat-config.json.
        // On config miss or reranker error we silently fall back to BM25 order.
        let rerank = args
            .get("rerank")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if offset.is_some() && rerank {
            return Err(McpError::InvalidArguments {
                tool: "search_code".into(),
                reason: "offset cannot be combined with nondeterministic reranking".into(),
            });
        }
        if self.scoped && rerank {
            return Err(McpError::InvalidArguments {
                tool: "search_code".into(),
                reason: "Personal reranker is unavailable in chat scope".into(),
            });
        }
        // Hybrid BM25 + semantic RRF fusion (opt-in). Requires `code-explorer embed`
        // to have populated .codeexplorer/embeddings.bin + embeddings.meta.json.
        let hybrid_mode = args
            .get("hybrid")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let entry = self.resolve_repo(repo_name)?;
        let repo_path = std::path::PathBuf::from(&entry.path);
        let storage_path = std::path::PathBuf::from(&entry.storage_path);
        let snap_path = code_explorer_db::snapshot::snapshot_path(&storage_path);
        let (graph, indexes, fts) = self.load_cached_indexes(&snap_path)?;

        let pool_size = if offset.is_some() {
            graph.iter_nodes().count().max(page_limit)
        } else if rerank || hybrid_mode {
            limit.max(20)
        } else {
            limit.saturating_mul(2)
        };
        let fts_results = fts.search(&graph, query_str, None, pool_size);
        // Hybrid mode reorders the lexical hits with their semantic rank and
        // keeps semantic-only neighbours apart: they are appended after every
        // lexical match (BM25, name, literal), so they never hide one and never
        // decide whether the literal fallback runs. The reranker then reorders
        // the lexical hits only, which keeps its input within `pool_size`.
        let HybridOutcome {
            lexical: fts_results,
            neighbors: semantic_neighbors,
            applied: hybrid_applied,
        } = Self::maybe_hybrid_fuse(
            hybrid_mode,
            query_str,
            &graph,
            &storage_path,
            fts_results,
            self.query_embedder,
        )
        .await;
        let fts_results = Self::maybe_rerank_fts(rerank, query_str, fts_results).await;

        // Also try name-contains fallback
        let mut seen = std::collections::HashSet::new();
        let mut results: Vec<Value> = Vec::new();
        let query_lower = query_str.to_lowercase();

        // FTS results first
        for hit in &fts_results {
            if results.len() >= limit {
                break;
            }
            if !seen.insert(hit.node_id.clone()) {
                continue;
            }
            if let Some(node) = graph.get_node(&hit.node_id) {
                if self
                    .check_source_access(&entry.path, &node.properties.file_path)
                    .is_err()
                {
                    continue;
                }
                if offset.is_some() {
                    results.push(json!({
                        "nodeId": hit.node_id, "name": node.properties.name,
                        "label": format!("{:?}", node.label), "filePath": node.properties.file_path,
                        "startLine": node.properties.start_line, "endLine": node.properties.end_line,
                        "score": hit.score,
                    }));
                    continue;
                }
                let snippet = Self::read_code_snippet(
                    &repo_path,
                    &node.properties.file_path,
                    node.properties.start_line,
                    node.properties
                        .end_line
                        .or(node.properties.start_line.map(|s| s + 50)),
                );

                let (callers, callers_total) =
                    Self::collect_neighbors_with_total(&graph, &indexes.incoming, &hit.node_id, 5);
                let (callees, callees_total) =
                    Self::collect_neighbors_with_total(&graph, &indexes.outgoing, &hit.node_id, 5);

                results.push(json!({
                    "nodeId": hit.node_id,
                    "name": node.properties.name,
                    "label": format!("{:?}", node.label),
                    "filePath": node.properties.file_path,
                    "startLine": node.properties.start_line,
                    "endLine": node.properties.end_line,
                    "score": hit.score,
                    "snippet": snippet,
                    "callers_total": callers_total,
                    "callers_truncated": callers_total > callers.len(),
                    "callers": callers,
                    "callees_total": callees_total,
                    "callees_truncated": callees_total > callees.len(),
                    "callees": callees,
                    "enrichment": Self::collect_enrichment_for_node(&graph, &hit.node_id),
                }));
            }
        }

        // Name-contains fallback if FTS gave few results
        if results.len() < limit {
            let mut nodes: Vec<_> = graph.iter_nodes().collect();
            if offset.is_some() {
                nodes.sort_by(|a, b| a.id.cmp(&b.id));
            }
            for node in nodes {
                if results.len() >= limit {
                    break;
                }
                if seen.contains(&node.id) {
                    continue;
                }
                if node.properties.name.to_lowercase().contains(&query_lower) {
                    seen.insert(node.id.clone());
                    if self
                        .check_source_access(&entry.path, &node.properties.file_path)
                        .is_err()
                    {
                        continue;
                    }
                    if offset.is_some() {
                        results.push(json!({
                            "nodeId": node.id, "name": node.properties.name,
                            "label": format!("{:?}", node.label), "filePath": node.properties.file_path,
                            "startLine": node.properties.start_line, "endLine": node.properties.end_line,
                            "score": 0.0,
                        }));
                        continue;
                    }
                    let snippet = Self::read_code_snippet(
                        &repo_path,
                        &node.properties.file_path,
                        node.properties.start_line,
                        node.properties
                            .end_line
                            .or(node.properties.start_line.map(|s| s + 50)),
                    );
                    let (callers, callers_total) =
                        Self::collect_neighbors_with_total(&graph, &indexes.incoming, &node.id, 5);
                    let (callees, callees_total) =
                        Self::collect_neighbors_with_total(&graph, &indexes.outgoing, &node.id, 5);
                    results.push(json!({
                        "nodeId": node.id,
                        "name": node.properties.name,
                        "label": format!("{:?}", node.label),
                        "filePath": node.properties.file_path,
                        "startLine": node.properties.start_line,
                        "endLine": node.properties.end_line,
                        "score": 0.0,
                        "callers_total": callers_total,
                        "callers_truncated": callers_total > callers.len(),
                        "callers": callers,
                        "callees_total": callees_total,
                        "callees_truncated": callees_total > callees.len(),
                        "callees": callees,
                        "snippet": snippet,
                        "enrichment": Self::collect_enrichment_for_node(&graph, &node.id),
                    }));
                }
            }
        }

        // Literal fallback only when symbol retrieval found nothing. Reuse the
        // bounded reader and access checks: no filesystem-wide scan, secrets,
        // or symlinks escaping the repository. Sort paths for stable limits.
        if results.is_empty() {
            let paths: std::collections::BTreeSet<_> = graph
                .iter_nodes()
                .filter(|node| node.label == NodeLabel::File)
                .map(|node| node.properties.file_path.as_str())
                .collect();
            'files: for path in paths {
                if self.check_source_access(&entry.path, path).is_err() {
                    continue;
                }
                let Some(content) =
                    Self::read_code_snippet(&repo_path, path, Some(1), Some(u32::MAX))
                else {
                    continue;
                };
                for (line, text) in content.lines().enumerate() {
                    if text.contains(query_str) {
                        results.push(json!({
                            "name": path, "label": "File", "filePath": path,
                            "startLine": line + 1, "endLine": line + 1,
                            "snippet": text.chars().take(2000).collect::<String>(),
                            "matchType": "literal", "score": 0.0,
                        }));
                        if results.len() >= limit {
                            break 'files;
                        }
                    }
                }
            }
        }

        // Semantic neighbours last, marked so a caller can tell them from
        // lexical evidence: they need not contain the query text.
        for hit in &semantic_neighbors {
            if results.len() >= limit {
                break;
            }
            if !seen.insert(hit.node_id.clone()) {
                continue;
            }
            let Some(node) = graph.get_node(&hit.node_id) else {
                continue;
            };
            if self
                .check_source_access(&entry.path, &node.properties.file_path)
                .is_err()
            {
                continue;
            }
            let mut row = json!({
                "nodeId": hit.node_id, "name": node.properties.name,
                "label": format!("{:?}", node.label), "filePath": node.properties.file_path,
                "startLine": node.properties.start_line, "endLine": node.properties.end_line,
                "score": hit.score, "matchType": "semantic",
            });
            if offset.is_none() {
                // Paged rows are enriched after the page is selected, below.
                let (callers, callers_total) =
                    Self::collect_neighbors_with_total(&graph, &indexes.incoming, &hit.node_id, 5);
                let (callees, callees_total) =
                    Self::collect_neighbors_with_total(&graph, &indexes.outgoing, &hit.node_id, 5);
                row["snippet"] = json!(Self::read_code_snippet(
                    &repo_path,
                    &node.properties.file_path,
                    node.properties.start_line,
                    node.properties
                        .end_line
                        .or(node.properties.start_line.map(|s| s + 50)),
                ));
                row["callers_total"] = json!(callers_total);
                row["callers_truncated"] = json!(callers_total > callers.len());
                row["callers"] = json!(callers);
                row["callees_total"] = json!(callees_total);
                row["callees_truncated"] = json!(callees_total > callees.len());
                row["callees"] = json!(callees);
                row["enrichment"] = Self::collect_enrichment_for_node(&graph, &hit.node_id);
            }
            results.push(row);
        }

        let total = results.len();
        // Literal rows come from the current sources: identify each row by
        // position and matched line so an edit between pages is detected.
        let list_id = list_fingerprint(results.iter().map(|row| {
            [
                "nodeId",
                "label",
                "filePath",
                "startLine",
                "endLine",
                "name",
                "snippet",
            ]
            .map(|key| row[key].to_string())
            .join("\t")
        }));
        if let Some(offset) = offset {
            check_list_id(args, "search_code", offset, &list_id)?;
            results = results.into_iter().skip(offset).take(page_limit).collect();
            // Enrich only the selected symbols; literal rows already contain snippets.
            for row in &mut results {
                let Some(id) = row["nodeId"].as_str().map(str::to_owned) else {
                    continue;
                };
                let Some(node) = graph.get_node(&id) else {
                    continue;
                };
                let snippet = Self::read_code_snippet(
                    &repo_path,
                    &node.properties.file_path,
                    node.properties.start_line,
                    node.properties
                        .end_line
                        .or(node.properties.start_line.map(|s| s + 50)),
                );
                let (callers, callers_total) =
                    Self::collect_neighbors_with_total(&graph, &indexes.incoming, &id, 5);
                let (callees, callees_total) =
                    Self::collect_neighbors_with_total(&graph, &indexes.outgoing, &id, 5);
                row["snippet"] = json!(snippet);
                row["callers_total"] = json!(callers_total);
                row["callers_truncated"] = json!(callers_total > callers.len());
                row["callers"] = json!(callers);
                row["callees_total"] = json!(callees_total);
                row["callees_truncated"] = json!(callees_total > callees.len());
                row["callees"] = json!(callees);
                row["enrichment"] = Self::collect_enrichment_for_node(&graph, &id);
            }
        }
        let duration = start.elapsed();
        let mut response = json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_default()
            }],
            "_meta": {
                "hint": hints::hint_for("search_code"),
                "resultCount": results.len(),
                "durationMs": duration.as_millis() as u64,
                "reranked": rerank,
                "hybrid": hybrid_applied,
            }
        });
        if let Some(offset) = offset {
            add_page_meta(&mut response, total, offset, results.len(), &list_id);
        }
        Ok(response)
    }

    /// Combine BM25 results with semantic neighbours via Reciprocal Rank Fusion.
    /// Lexical hits come back complete, reordered by their fused rank; hits found
    /// only by the semantic side come back separately, best first, capped at
    /// `HYBRID_SEMANTIC_NEIGHBORS`. Falls back to BM25 order with no neighbours
    /// on any failure (missing embeddings file, missing meta, inference error).
    async fn maybe_hybrid_fuse(
        hybrid_mode: bool,
        query_str: &str,
        graph: &std::sync::Arc<code_explorer_core::graph::KnowledgeGraph>,
        storage_path: &std::path::Path,
        fts_results: Vec<FtsResult>,
        embed: QueryEmbedder,
    ) -> HybridOutcome {
        let unfused = |lexical: Vec<FtsResult>| HybridOutcome {
            lexical,
            neighbors: Vec::new(),
            applied: false,
        };
        if !hybrid_mode {
            return unfused(fts_results);
        }
        let emb_path = storage_path.join("embeddings.bin");
        let meta_path = storage_path.join("embeddings.meta.json");
        if !emb_path.exists() || !meta_path.exists() {
            tracing::warn!(
                "hybrid=true but embeddings files missing at {} — run 'code-explorer embed' first; using BM25 order",
                storage_path.display()
            );
            return unfused(fts_results);
        }

        let query_str = query_str.to_string();
        let graph = graph.clone();
        let fts_clone = fts_results.clone();

        // ONNX inference is blocking; run on the blocking pool.
        let outcome = tokio::task::spawn_blocking(
            move || -> anyhow::Result<(Vec<FtsResult>, Vec<FtsResult>)> {
                let cfg: EmbeddingConfig =
                    serde_json::from_str(&std::fs::read_to_string(&meta_path)?)?;
                let store = load_embeddings(&emb_path)?;
                if store.header.dimension != cfg.dimension {
                    anyhow::bail!(
                        "embeddings.bin dim {} differs from meta dim {}",
                        store.header.dimension,
                        cfg.dimension
                    );
                }
                let q_vec = embed(&query_str, &cfg);
                if q_vec.is_empty() || q_vec.iter().all(|&v| v == 0.0) {
                    anyhow::bail!(
                        "query embedding is empty or all zeros (model/tokenizer missing?)"
                    );
                }
                let stored: Vec<(String, Vec<f32>)> = store.entries;
                // Enough semantic candidates to rescore every lexical hit and
                // still leave room for the bounded set of new neighbours.
                let semantic_limit = fts_clone.len().saturating_add(HYBRID_SEMANTIC_NEIGHBORS);
                let mut semantic_results = search_semantic(&q_vec, &stored, semantic_limit);
                if semantic_results.is_empty() {
                    anyhow::bail!("no semantic results are available");
                }
                for s in &mut semantic_results {
                    if let Some(n) = graph.get_node(&s.node_id) {
                        s.file_path = n.properties.file_path.clone();
                        s.name = n.properties.name.clone();
                        s.label = format!("{:?}", n.label);
                        s.start_line = n.properties.start_line;
                        s.end_line = n.properties.end_line;
                    }
                }
                let bm25_wrapped: Vec<BM25SearchResult> = fts_clone
                    .iter()
                    .enumerate()
                    .map(|(i, r)| BM25SearchResult {
                        file_path: r.file_path.clone(),
                        score: r.score,
                        rank: i + 1,
                        node_id: r.node_id.clone(),
                        name: r.name.clone(),
                        label: r.label.clone(),
                        start_line: r.start_line,
                        end_line: r.end_line,
                    })
                    .collect();
                let union_limit = bm25_wrapped.len().saturating_add(semantic_results.len());
                let fused = hybrid::merge_with_rrf(&bm25_wrapped, &semantic_results, union_limit);
                let (lexical, mut neighbors): (Vec<_>, Vec<_>) = fused
                    .into_iter()
                    .partition(|h| h.sources.iter().any(|s| s == "bm25"));
                neighbors.truncate(HYBRID_SEMANTIC_NEIGHBORS);
                let to_fts = |h: hybrid::HybridSearchResult| FtsResult {
                    node_id: h.node_id,
                    score: h.score,
                    name: h.name,
                    file_path: h.file_path,
                    label: h.label,
                    start_line: h.start_line,
                    end_line: h.end_line,
                };
                Ok((
                    lexical.into_iter().map(to_fts).collect(),
                    neighbors.into_iter().map(to_fts).collect(),
                ))
            },
        )
        .await;

        match outcome {
            Ok(Ok((lexical, neighbors))) => HybridOutcome {
                lexical,
                neighbors,
                applied: true,
            },
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "hybrid fuse failed; using BM25 order");
                unfused(fts_results)
            }
            Err(e) => {
                tracing::warn!(error = %e, "hybrid fuse task panicked; using BM25 order");
                unfused(fts_results)
            }
        }
    }

    /// Reorder FTS results via an LLM reranker when opt-in. Silently falls
    /// back to the original BM25 order on any failure (missing config, HTTP
    /// error, parse error, join panic). Never drops results.
    async fn maybe_rerank_fts(
        rerank: bool,
        query_str: &str,
        fts_results: Vec<FtsResult>,
    ) -> Vec<FtsResult> {
        if !rerank || fts_results.len() < 2 {
            return fts_results;
        }
        let config = match crate::llm_config::load_llm_config() {
            Some(c) => c,
            None => {
                tracing::warn!(
                    "rerank=true but ~/.codeexplorer/chat-config.json missing; using BM25 order"
                );
                return fts_results;
            }
        };
        let candidates: Vec<Candidate> = fts_results
            .iter()
            .enumerate()
            .map(|(i, r)| Candidate {
                node_id: r.node_id.clone(),
                name: r.name.clone(),
                label: r.label.clone(),
                file_path: r.file_path.clone(),
                start_line: r.start_line,
                end_line: r.end_line,
                score: r.score,
                rank: i + 1,
                snippet: None,
            })
            .collect();

        let api_key = (!config.api_key.is_empty()).then_some(config.api_key);
        let reranker = LlmReranker::new(config.base_url, config.model, api_key)
            .with_temperature(config.temperature);
        let q = query_str.to_string();
        let reranked =
            match tokio::task::spawn_blocking(move || reranker.rerank(&q, candidates)).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, "reranker failed; using BM25 order");
                    return fts_results;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "reranker task join failed; using BM25 order");
                    return fts_results;
                }
            };

        // Rebuild the FtsResult list in reranker order; any result the LLM
        // omitted gets appended to the tail so nothing is silently lost.
        let mut by_id: HashMap<String, FtsResult> = fts_results
            .into_iter()
            .map(|r| (r.node_id.clone(), r))
            .collect();
        let mut out = Vec::with_capacity(by_id.len());
        for c in reranked {
            if let Some(r) = by_id.remove(&c.node_id) {
                out.push(r);
            }
        }
        out.extend(by_id.into_values());
        out
    }

    async fn tool_read_file(&mut self, args: &Value) -> Result<Value> {
        let start = Instant::now();
        let file_path = args["path"]
            .as_str()
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "read_file".into(),
                reason: "Missing required 'path' parameter".into(),
            })?;
        let repo_name = args["repo"].as_str();
        let start_line = args["start_line"].as_u64().map(|v| v as u32);
        let end_line = args["end_line"].as_u64().map(|v| v as u32);

        let entry = self.resolve_repo(repo_name)?;
        let repo_path = std::path::PathBuf::from(&entry.path);

        self.check_source_access(&entry.path, file_path)?;
        // Read file content
        let content = Self::read_code_snippet(&repo_path, file_path, start_line, end_line)
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "read_file".into(),
                reason: "File is unavailable, sensitive, or outside the selected repository; choose a readable path inside it.".into(),
            })?;

        // Load graph for symbol annotations
        let snap_path = code_explorer_db::snapshot::snapshot_path(&std::path::PathBuf::from(
            &entry.storage_path,
        ));
        let graph = self.load_cached_snapshot(&snap_path)?;

        // Find symbols defined in this file
        let mut symbols: Vec<Value> = Vec::new();
        // Normalize the path for comparison
        let norm_path = file_path.replace('\\', "/");
        if let Some(node_ids) = graph.nodes_by_file(&norm_path) {
            for nid in node_ids {
                if let Some(node) = graph.get_node(nid) {
                    symbols.push(json!({
                        "nodeId": node.id,
                        "name": node.properties.name,
                        "label": format!("{:?}", node.label),
                        "startLine": node.properties.start_line,
                        "endLine": node.properties.end_line,
                        "enrichment": Self::collect_enrichment_for_node(&graph, nid),
                    }));
                }
            }
        }

        // Also try with backslash path on Windows
        if symbols.is_empty() {
            let win_path = file_path.replace('/', "\\");
            if let Some(node_ids) = graph.nodes_by_file(&win_path) {
                for nid in node_ids {
                    if let Some(node) = graph.get_node(nid) {
                        symbols.push(json!({
                            "nodeId": node.id,
                            "name": node.properties.name,
                            "label": format!("{:?}", node.label),
                            "startLine": node.properties.start_line,
                            "endLine": node.properties.end_line,
                            "enrichment": Self::collect_enrichment_for_node(&graph, nid),
                        }));
                    }
                }
            }
        }

        let duration = start.elapsed();
        Ok(json!({
            "content": [{
                "type": "text",
                "text": content
            }],
            "_meta": {
                "hint": hints::hint_for("read_file"),
                "filePath": file_path,
                "startLine": start_line.unwrap_or(1),
                "symbols": symbols,
                "durationMs": duration.as_millis() as u64,
            }
        }))
    }

    async fn tool_get_insights(&mut self, args: &Value) -> Result<Value> {
        let start = Instant::now();
        let symbol = args["symbol"]
            .as_str()
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "get_insights".into(),
                reason: "Missing required 'symbol' parameter".into(),
            })?;
        let repo_name = args["repo"].as_str();

        let entry = self.resolve_repo(repo_name)?;
        let snap_path = code_explorer_db::snapshot::snapshot_path(&std::path::PathBuf::from(
            &entry.storage_path,
        ));
        let (graph, indexes, _fts) = self.load_cached_indexes(&snap_path)?;

        let node_id = select_symbol(&graph, symbol, None)?
            .ok_or_else(|| McpError::Internal(format!("Symbol not found: {symbol}")))?
            .id
            .clone();

        let node = graph
            .get_node(&node_id)
            .ok_or_else(|| McpError::Internal(format!("Node not found: {node_id}")))?;

        let p = &node.properties;
        let enrichment = Self::collect_enrichment_for_node(&graph, &node_id);

        // Get callers/callees
        let callers = Self::collect_neighbors(&graph, &indexes.incoming, &node_id, 10);
        let callees = Self::collect_neighbors(&graph, &indexes.outgoing, &node_id, 10);

        // Find community membership
        let community_info = indexes
            .outgoing
            .get(&node_id)
            .and_then(|edges| {
                edges
                    .iter()
                    .find(|(_, rt)| matches!(rt, RelationshipType::MemberOf))
            })
            .and_then(|(comm_id, _)| graph.get_node(comm_id))
            .map(|comm| {
                json!({
                    "communityId": comm.id,
                    "label": comm.properties.heuristic_label,
                    "description": comm.properties.description,
                    "keywords": comm.properties.keywords,
                })
            });

        let duration = start.elapsed();
        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&json!({
                    "nodeId": node_id,
                    "name": p.name,
                    "label": format!("{:?}", node.label),
                    "filePath": p.file_path,
                    "startLine": p.start_line,
                    "endLine": p.end_line,
                    "enrichment": enrichment,
                    "callers": callers,
                    "callees": callees,
                    "community": community_info,
                })).unwrap_or_default()
            }],
            "_meta": {
                "hint": hints::hint_for("get_insights"),
                "durationMs": duration.as_millis() as u64,
            }
        }))
    }

    async fn tool_save_memory(&mut self, args: &Value) -> Result<Value> {
        let fact = args["fact"]
            .as_str()
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "save_memory".into(),
                reason: "Missing required 'fact' parameter".into(),
            })?;
        const MAX_FACT_BYTES: usize = 64 * 1024;
        if fact.len() > MAX_FACT_BYTES {
            return Err(McpError::InvalidArguments {
                tool: "save_memory".into(),
                reason: format!("fact exceeds {} byte limit", MAX_FACT_BYTES),
            });
        }
        let scope = args["scope"].as_str().unwrap_or("project");
        let repo_name = args["repo"].as_str();

        // Determine storage path
        let memory_dir = if scope == "global" && self.index_storage.is_external() {
            self.registry_path.with_file_name("memory")
        } else if scope == "global" {
            // Global memory: ~/.codeexplorer/memory/
            let home = std::env::var("USERPROFILE")
                .or_else(|_| std::env::var("HOME"))
                .map_err(|_| McpError::Internal("Cannot determine home directory".into()))?;
            std::path::PathBuf::from(home)
                .join(".codeexplorer")
                .join("memory")
        } else {
            // Project memory: .codeexplorer/memory/
            let entry = self.resolve_repo(repo_name)?;
            std::path::PathBuf::from(&entry.storage_path).join("memory")
        };

        if self.index_storage.is_external() {
            self.index_storage
                .check_registry()
                .map_err(code_explorer_core::error::CoreError::Io)?;
            repo_manager::ensure_external_output_not_linked(&memory_dir)
                .map_err(code_explorer_core::error::CoreError::Io)?;
        }

        std::fs::create_dir_all(&memory_dir)
            .map_err(|e| McpError::Internal(format!("Cannot create memory dir: {e}")))?;

        // Reserve a distinct filename atomically, even across processes.
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let memory_file = (0u64..=u64::MAX)
            .find_map(|suffix| {
                use std::io::Write;
                let path = memory_dir.join(format!("fact_{ts}_{suffix}.md"));
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                {
                    Ok(mut file) => {
                        let result = file.write_all(fact.as_bytes());
                        drop(file);
                        if let Err(error) = result {
                            let _ = std::fs::remove_file(&path);
                            Some(Err(error))
                        } else {
                            Some(Ok(path))
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                    Err(error) => Some(Err(error)),
                }
            })
            .ok_or_else(|| McpError::Internal("No memory filename available".into()))?
            .map_err(|e| McpError::Internal(format!("Cannot write memory: {e}")))?;

        Ok(json!({
            "content": [{
                "type": "text",
                "text": format!("Fact saved to {} scope: {}", scope, memory_file.display())
            }],
            "_meta": {
                "hint": hints::hint_for("save_memory")
            }
        }))
    }

    // ─── Code Quality Suite (Theme A) ────────────────────────────────

    async fn tool_find_cycles(&mut self, args: &Value) -> Result<Value> {
        use code_explorer_db::analytics::cycles::{find_cycles, CycleScope};
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let scope_str = args
            .get("scope")
            .and_then(|v| v.as_str())
            .unwrap_or("imports");
        let scope = CycleScope::parse(scope_str).ok_or_else(|| McpError::InvalidArguments {
            tool: "find_cycles".into(),
            reason: format!("Invalid scope '{scope_str}' (expected 'imports' or 'calls')"),
        })?;
        let limit = clamp_limit(
            args.get("limit").and_then(|v| v.as_u64()),
            50,
            MAX_ANALYTICS_LIMIT,
        );

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        let mut cycles = find_cycles(&graph, scope);
        let total_cycles = cycles.len();
        cycles.truncate(limit);
        let results: Vec<Value> = cycles
            .iter()
            .map(|c| serde_json::to_value(c).unwrap_or_default())
            .collect();

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("find_cycles"),
                "scope": scope_str,
                "resultCount": results.len(), "totalCount":total_cycles, "truncated": total_cycles > results.len(),
                "interpretation":"Static SCCs, including possible interface dispatch; not runtime execution paths or deletion advice.",
            }
        }))
    }

    async fn tool_find_similar_code(&mut self, args: &Value) -> Result<Value> {
        use code_explorer_db::analytics::clones::{find_clones, CloneOptions};
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let min_tokens = args
            .get("min_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(30) as usize;
        let threshold = args
            .get("threshold")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.9);
        let limit = clamp_limit(
            args.get("limit").and_then(|v| v.as_u64()),
            50,
            MAX_ANALYTICS_LIMIT,
        );

        let (repo_path, snap_path) = {
            let entry = self.resolve_repo(repo_name)?;
            (
                std::path::PathBuf::from(&entry.path),
                std::path::Path::new(&entry.storage_path).join("graph.bin"),
            )
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        let opts = CloneOptions {
            min_tokens: min_tokens.max(5),
            threshold: threshold.clamp(0.0, 1.0),
            max_clusters: limit,
        };
        let clusters = find_clones(&graph, &repo_path, opts);
        let results: Vec<Value> = clusters
            .iter()
            .map(|c| serde_json::to_value(c).unwrap_or_default())
            .collect();

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("find_similar_code"),
                "minTokens": min_tokens,
                "threshold": threshold,
                "resultCount": results.len(),
            }
        }))
    }

    async fn tool_list_todos(&mut self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let severity_filter = args.get("severity").and_then(|v| v.as_str());
        let limit = clamp_limit(args.get("limit").and_then(|v| v.as_u64()), 200, 500);

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        let mut todos: Vec<Value> = Vec::new();
        for node in graph.iter_nodes() {
            if node.label != NodeLabel::TodoMarker {
                continue;
            }
            let kind = node.properties.todo_kind.clone().unwrap_or_default();
            if let Some(want) = severity_filter {
                if !kind.eq_ignore_ascii_case(want) {
                    continue;
                }
            }
            todos.push(json!({
                "nodeId": node.id,
                "kind": kind,
                "text": node.properties.todo_text,
                "filePath": node.properties.file_path,
                "line": node.properties.start_line,
                "language": node.properties.language,
            }));
        }
        // Sort: FIXME > HACK > TODO > XXX, then by file path.
        todos.sort_by(|a, b| {
            let ka = todo_rank(a.get("kind").and_then(|v| v.as_str()).unwrap_or(""));
            let kb = todo_rank(b.get("kind").and_then(|v| v.as_str()).unwrap_or(""));
            ka.cmp(&kb).then_with(|| {
                a.get("filePath")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .cmp(b.get("filePath").and_then(|v| v.as_str()).unwrap_or(""))
            })
        });
        let total = todos.len();
        todos.truncate(limit);

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&todos).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("list_todos"),
                "resultCount": todos.len(),
                "totalCount": total,
            }
        }))
    }

    async fn tool_get_complexity(&mut self, args: &Value) -> Result<Value> {
        use code_explorer_db::analytics::complexity::{get_complexity, ComplexityOptions};
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let threshold = args.get("threshold").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let top_n = clamp_limit(args.get("limit").and_then(|v| v.as_u64()), 50, 200);

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        let report = get_complexity(&graph, ComplexityOptions { threshold, top_n });
        let body = serde_json::to_value(&report).unwrap_or_default();

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&body).unwrap_or_else(|_| "{}".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("get_complexity"),
                "threshold": threshold,
                "topN": top_n,
            }
        }))
    }

    // ─── Schema & API Inventory (Theme D) ─────────────────────────────

    async fn tool_list_endpoints(&mut self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let want_method = args
            .get("method")
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_uppercase());
        let pattern = args
            .get("pattern")
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_lowercase());
        let limit = clamp_limit(args.get("limit").and_then(|v| v.as_u64()), 200, 500);

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        let mut results: Vec<Value> = Vec::new();
        for node in graph.iter_nodes() {
            if node.label != NodeLabel::ApiEndpoint {
                continue;
            }
            let http = node.properties.http_method.clone().unwrap_or_default();
            let route = node
                .properties
                .route
                .clone()
                .or_else(|| node.properties.route_template.clone())
                .unwrap_or_default();
            if let Some(w) = &want_method {
                if !http.eq_ignore_ascii_case(w) {
                    continue;
                }
            }
            if let Some(pat) = &pattern {
                if !route.to_ascii_lowercase().contains(pat) {
                    continue;
                }
            }
            let handler_name = node
                .properties
                .handler_id
                .as_deref()
                .and_then(|hid| graph.get_node(hid).map(|n| n.properties.name.clone()));
            results.push(json!({
                "nodeId": node.id,
                "httpMethod": http,
                "route": route,
                "framework": node.properties.framework,
                "filePath": node.properties.file_path,
                "startLine": node.properties.start_line,
                "handlerId": node.properties.handler_id,
                "handlerName": handler_name,
            }));
        }
        let total = results.len();
        results.truncate(limit);

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("list_endpoints"),
                "resultCount": results.len(),
                "totalCount": total,
            }
        }))
    }

    async fn tool_list_db_tables(&mut self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let limit = clamp_limit(args.get("limit").and_then(|v| v.as_u64()), 200, 500);

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        // Aggregate column + FK counts.
        let mut col_count: HashMap<String, u32> = HashMap::new();
        let mut fk_count: HashMap<String, u32> = HashMap::new();
        for rel in graph.iter_relationships() {
            match rel.rel_type {
                RelationshipType::HasColumn => {
                    *col_count.entry(rel.source_id.clone()).or_insert(0) += 1;
                }
                RelationshipType::ReferencesTable => {
                    *fk_count.entry(rel.source_id.clone()).or_insert(0) += 1;
                }
                _ => {}
            }
        }

        let mut results: Vec<Value> = Vec::new();
        for node in graph.iter_nodes() {
            if node.label != NodeLabel::DbEntity {
                continue;
            }
            results.push(json!({
                "nodeId": node.id,
                "name": node.properties.name,
                "filePath": node.properties.file_path,
                "columnCount": col_count.get(&node.id).copied().unwrap_or(0),
                "fkCount": fk_count.get(&node.id).copied().unwrap_or(0),
            }));
        }
        let total = results.len();
        results.truncate(limit);

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("list_db_tables"),
                "resultCount": results.len(),
                "totalCount": total,
            }
        }))
    }

    async fn tool_list_env_vars(&mut self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let unused_only = args
            .get("unused_only")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let limit = clamp_limit(args.get("limit").and_then(|v| v.as_u64()), 200, 1000);

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        let mut results: Vec<Value> = Vec::new();
        for node in graph.iter_nodes() {
            if node.label != NodeLabel::EnvVar {
                continue;
            }
            let unused = node.properties.unused.unwrap_or(false);
            if unused_only && !unused {
                continue;
            }
            results.push(json!({
                "nodeId": node.id,
                "name": node.properties.name,
                "declaredIn": node.properties.declared_in,
                "usedInCount": node.properties.used_in_count.unwrap_or(0),
                "unused": unused,
                "undeclared": node.properties.undeclared.unwrap_or(false),
            }));
        }
        let total = results.len();
        results.truncate(limit);

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("list_env_vars"),
                "resultCount": results.len(),
                "totalCount": total,
            }
        }))
    }

    async fn tool_get_endpoint_handler(&mut self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let route = args
            .get("route")
            .and_then(|v| v.as_str())
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "get_endpoint_handler".into(),
                reason: "Missing required 'route' parameter".into(),
            })?
            .to_string();
        let method = args
            .get("method")
            .and_then(|v| v.as_str())
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "get_endpoint_handler".into(),
                reason: "Missing required 'method' parameter".into(),
            })?
            .to_ascii_uppercase();

        let snap_path = {
            let entry = self.resolve_repo(repo_name)?;
            std::path::Path::new(&entry.storage_path).join("graph.bin")
        };
        let graph = self.load_cached_snapshot(&snap_path)?;

        // Find the endpoint.
        let endpoint = graph.iter_nodes().find(|n| {
            n.label == NodeLabel::ApiEndpoint
                && n.properties
                    .http_method
                    .as_deref()
                    .map(|m| m.eq_ignore_ascii_case(&method))
                    .unwrap_or(false)
                && (n.properties.route.as_deref() == Some(route.as_str())
                    || n.properties.route_template.as_deref() == Some(route.as_str()))
        });

        let Some(endpoint) = endpoint else {
            return Ok(json!({
                "content": [{
                    "type": "text",
                    "text": format!("No endpoint found for {} {}", method, route)
                }],
                "_meta": {
                    "hint": hints::hint_for("get_endpoint_handler"),
                    "found": false,
                }
            }));
        };

        // Resolve handler via HandledBy edge.
        let handler_id = graph
            .iter_relationships()
            .find(|r| {
                matches!(r.rel_type, RelationshipType::HandledBy) && r.source_id == endpoint.id
            })
            .map(|r| r.target_id.clone())
            .or_else(|| endpoint.properties.handler_id.clone());

        let mut callers: Vec<Value> = Vec::new();
        let mut callees: Vec<Value> = Vec::new();
        let mut handler_json = Value::Null;

        if let Some(hid) = &handler_id {
            if let Some(handler) = graph.get_node(hid) {
                handler_json = json!({
                    "nodeId": handler.id,
                    "name": handler.properties.name,
                    "label": handler.label.as_str(),
                    "filePath": handler.properties.file_path,
                    "startLine": handler.properties.start_line,
                    "endLine": handler.properties.end_line,
                });
                for rel in graph.iter_relationships() {
                    if !matches!(rel.rel_type, RelationshipType::Calls) {
                        continue;
                    }
                    if rel.target_id == *hid {
                        if let Some(src) = graph.get_node(&rel.source_id) {
                            callers.push(json!({
                                "nodeId": src.id,
                                "name": src.properties.name,
                                "label": src.label.as_str(),
                            }));
                        }
                    }
                    if rel.source_id == *hid {
                        if let Some(tgt) = graph.get_node(&rel.target_id) {
                            callees.push(json!({
                                "nodeId": tgt.id,
                                "name": tgt.properties.name,
                                "label": tgt.label.as_str(),
                            }));
                        }
                    }
                }
            }
        }

        let payload = json!({
            "endpoint": {
                "nodeId": endpoint.id,
                "httpMethod": endpoint.properties.http_method,
                "route": endpoint.properties.route.clone().or(endpoint.properties.route_template.clone()),
                "framework": endpoint.properties.framework,
                "filePath": endpoint.properties.file_path,
                "startLine": endpoint.properties.start_line,
            },
            "handler": handler_json,
            "callers": callers,
            "callees": callees,
        });

        Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
            }],
            "_meta": {
                "hint": hints::hint_for("get_endpoint_handler"),
                "found": true,
                "hasHandler": handler_id.is_some(),
            }
        }))
    }

    /// Count the same call-neighbor entries that can appear in the preview.
    /// Structural edges and unresolved nodes are not callers/callees.
    fn collect_neighbors_with_total(
        graph: &KnowledgeGraph,
        adjacency: &HashMap<String, Vec<(String, RelationshipType)>>,
        node_id: &str,
        limit: usize,
    ) -> (Vec<Value>, usize) {
        let total = adjacency.get(node_id).map_or(0, |edges| {
            edges
                .iter()
                .filter(|(id, rt)| {
                    matches!(
                        rt,
                        RelationshipType::Calls
                            | RelationshipType::CallsAction
                            | RelationshipType::CallsService
                    ) && graph.get_node(id).is_some()
                })
                .count()
        });
        (
            Self::collect_neighbors(graph, adjacency, node_id, limit),
            total,
        )
    }

    /// Collect neighbor names from an adjacency list (incoming or outgoing).
    fn collect_neighbors(
        graph: &KnowledgeGraph,
        adjacency: &HashMap<String, Vec<(String, RelationshipType)>>,
        node_id: &str,
        limit: usize,
    ) -> Vec<Value> {
        adjacency
            .get(node_id)
            .map(|edges| {
                edges
                    .iter()
                    .filter(|(_, rt)| {
                        matches!(
                            rt,
                            RelationshipType::Calls
                                | RelationshipType::CallsAction
                                | RelationshipType::CallsService
                        )
                    })
                    .filter(|(nid, _)| graph.get_node(nid).is_some())
                    .take(limit)
                    .filter_map(|(nid, rt)| {
                        graph.get_node(nid).map(|n| {
                            json!({
                                "nodeId": nid,
                                "name": n.properties.name,
                                "label": format!("{:?}", n.label),
                                "relType": format!("{:?}", rt),
                                "edges": graph.iter_relationships().filter(|r| r.rel_type == *rt
                                    && ((r.source_id == node_id && r.target_id == *nid) || (r.target_id == node_id && r.source_id == *nid)))
                                    .map(|r| json!({"sourceId":r.source_id,"targetId":r.target_id,"confidence":r.confidence,"reason":r.reason})).collect::<Vec<_>>(),
                                "filePath": n.properties.file_path,
                                "startLine": n.properties.start_line,
                                "endLine": n.properties.end_line,
                            })
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    // ─── SFD doc-authoring workflow (P1.1) ────────────────────────────────
    //
    // Three tools delegating to `code_explorer_rag::sfd`. The lib enforces path
    // sandboxing (no `..`, no absolute paths, no traversal outside the docs
    // tree) so we can pass LLM-supplied parameters straight through.

    fn external_sfd_root<'a>(&self, entry: &'a RegistryEntry) -> Option<&'a Path> {
        if self.index_storage.is_external() {
            // The external bucket also uses `.codeexplorer/docs` below its root.
            return Path::new(&entry.storage_path).parent();
        }
        None
    }

    async fn tool_list_sfd_pages(&self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let entry = self.resolve_repo(repo_name)?;
        let repo_path = std::path::Path::new(&entry.path);
        let listing = match self.external_sfd_root(&entry) {
            Some(root) => code_explorer_rag::sfd::list_pages_with(root, false),
            None => code_explorer_rag::sfd::list_pages(repo_path),
        };
        let summary = if listing.missing {
            format!(
                "No docs directory at {} — run `code-explorer generate docs` first.",
                listing.docs_dir.display()
            )
        } else {
            let mut out = format!("Found {} module page(s):\n", listing.pages.len());
            for p in &listing.pages {
                out.push_str(&format!("- {}\n", p));
            }
            if !listing.drafts.is_empty() {
                out.push_str(&format!(
                    "\n{} draft(s) in _drafts/:\n",
                    listing.drafts.len()
                ));
                for d in &listing.drafts {
                    out.push_str(&format!("- {} (draft)\n", d));
                }
            }
            out
        };
        Ok(json!({
            "content": [{ "type": "text", "text": summary }],
            "_meta": {
                "pages": listing.pages,
                "drafts": listing.drafts,
                "docsDir": listing.docs_dir.display().to_string(),
                "missing": listing.missing,
            }
        }))
    }

    async fn tool_write_sfd_draft(&self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let page = args.get("page").and_then(|v| v.as_str()).ok_or_else(|| {
            McpError::InvalidArguments {
                tool: "write_sfd_draft".into(),
                reason: "missing required parameter 'page'".into(),
            }
        })?;
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| McpError::InvalidArguments {
                tool: "write_sfd_draft".into(),
                reason: "missing required parameter 'content'".into(),
            })?;
        let entry = self.resolve_repo(repo_name)?;
        let repo_path = std::path::Path::new(&entry.path);
        let written = match self.external_sfd_root(&entry) {
            Some(root) => code_explorer_rag::sfd::write_draft_with(root, page, content, false),
            None => code_explorer_rag::sfd::write_draft(repo_path, page, content),
        }
        .map_err(|e| McpError::InvalidArguments {
            tool: "write_sfd_draft".into(),
            reason: e.to_string(),
        })?;
        let summary = format!(
            "Draft written: {} ({} bytes). Call `validate_sfd` with `path: \"_drafts\"` \
             to lint it before promotion.",
            written.path.display(),
            written.bytes
        );
        Ok(json!({
            "content": [{ "type": "text", "text": summary }],
            "_meta": {
                "path": written.path.display().to_string(),
                "bytes": written.bytes,
            }
        }))
    }

    async fn tool_validate_sfd(&self, args: &Value) -> Result<Value> {
        let repo_name = args.get("repo").and_then(|v| v.as_str());
        let sub_path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let entry = self.resolve_repo(repo_name)?;
        let repo_path = std::path::Path::new(&entry.path);
        let mut report = match self.external_sfd_root(&entry) {
            Some(root) => code_explorer_rag::sfd::validate_draft_with(root, sub_path, false),
            None => code_explorer_rag::sfd::validate_draft(repo_path, sub_path),
        }
        .map_err(|e| McpError::InvalidArguments {
            tool: "validate_sfd".into(),
            reason: e.to_string(),
        })?;
        report.repo = entry.path;
        let (status, verdict) = if report.total_pages == 0 {
            ("red", "RED — no Markdown pages found")
        } else if report.is_blocked() {
            ("red", "RED — blocked, must fix")
        } else if report.yellow_count > 0 {
            ("yellow", "YELLOW — ships but has style issues")
        } else {
            ("green", "GREEN — ready to ship")
        };
        let mut summary = format!(
            "**Validation: {}**\n\n\
             - {} pages scanned, {} with issues\n\
             - {} RED issues, {} YELLOW issues\n",
            verdict,
            report.total_pages,
            report.pages_with_issues,
            report.red_count,
            report.yellow_count
        );
        if !report.by_kind.is_empty() {
            summary.push_str("\n**Issue kinds:**\n");
            for (kind, count) in &report.by_kind {
                summary.push_str(&format!("- {}: {}\n", kind, count));
            }
        }
        if !report.pages.is_empty() {
            summary.push_str("\n**Top pages with issues:**\n");
            let mut sorted = report.pages.clone();
            sorted.sort_by_key(|b| std::cmp::Reverse(b.issues.len()));
            for page in sorted.iter().take(5) {
                summary.push_str(&format!(
                    "\n*{}* — {} issue(s):\n",
                    page.path,
                    page.issues.len()
                ));
                for iss in page.issues.iter().take(3) {
                    let sev = match iss.severity {
                        code_explorer_rag::validator::Severity::Red => "RED",
                        code_explorer_rag::validator::Severity::Yellow => "YELLOW",
                    };
                    let line = iss
                        .line
                        .map(|n| format!("L{}", n))
                        .unwrap_or_else(|| "-".to_string());
                    summary.push_str(&format!(
                        "  - [{}] {} {}: {}\n",
                        sev, line, iss.kind, iss.detail
                    ));
                }
                if page.issues.len() > 3 {
                    summary.push_str(&format!("  - ... +{} more\n", page.issues.len() - 3));
                }
            }
        }
        let report_json = serde_json::to_value(&report).unwrap_or(json!({}));
        Ok(json!({
            "content": [{ "type": "text", "text": summary }],
            "_meta": {
                "report": report_json,
                "status": status,
            }
        }))
    }
}

fn sanitize_mermaid_id(id: &str) -> String {
    id.replace([':', '/', '.', ' ', '<', '>', '(', ')', '{', '}'], "_")
}

/// Ranking for TODO-kind severity sort (lower = more urgent).
fn todo_rank(kind: &str) -> u8 {
    match kind {
        "FIXME" => 0,
        "HACK" => 1,
        "TODO" => 2,
        "XXX" => 3,
        _ => 4,
    }
}

/// Escape characters that would break a Mermaid `["..."]` label literal.
/// `sanitize_mermaid_id` is for *identifiers*; this is for the *display label*
/// shown to the user, which must preserve the original characters where
/// possible while not breaking Mermaid's parser.
///
/// Previously this only replaced `"` with `#quot;`, which left every other
/// problem character (`&`, `<`, `>`, `[`, `]`) to corrupt the label and broke
/// C# generics like `List<string>`, indexers like `Foo[int]`, and any symbol
/// name containing ampersands. We now use the standard HTML entity form
/// (`&amp;`, `&quot;`, `&lt;`, `&gt;`, `&#91;`, `&#93;`) to match the rest of
/// the codebase (`process_doc.rs`, `process.rs`, `diagram.rs`, `export.rs`,
/// `generate_aspnet.rs`, `generate/utils.rs`).
fn escape_mermaid_label(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('[', "&#91;")
        .replace(']', "&#93;")
}

impl Default for LocalBackend {
    fn default() -> Self {
        Self::new()
    }
}

// ─── Helpers: git diff / range overlap / risk ───────────────────────────

/// Parse `git diff --unified=0 HEAD` into `Vec<(file, Vec<(start_line, end_line)>)>`.
/// Each range is inclusive and uses the NEW line numbering.
fn collect_git_diff_hunks(
    repo_path: &Path,
    allow_optional_locks: bool,
) -> Vec<(String, Vec<(u32, u32)>)> {
    let mut git = code_explorer_core::storage::git::command(repo_path);
    if !allow_optional_locks {
        git.env("GIT_OPTIONAL_LOCKS", "0");
    }
    let output = git.args(["diff", "--unified=0", "HEAD"]).output();
    let stdout = match output {
        Ok(out) if out.status.success() => out.stdout,
        _ => return Vec::new(),
    };
    let text = String::from_utf8_lossy(&stdout);
    parse_diff_hunks(&text)
}

/// Pure parser over a unified-diff text (exposed for unit tests).
fn parse_diff_hunks(text: &str) -> Vec<(String, Vec<(u32, u32)>)> {
    let mut out: Vec<(String, Vec<(u32, u32)>)> = Vec::new();
    let mut current_file: Option<String> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("+++ ") {
            // Strip "b/" prefix git uses. "/dev/null" means a delete.
            let path = rest.trim();
            if path == "/dev/null" {
                current_file = None;
            } else {
                let p = path.strip_prefix("b/").unwrap_or(path);
                current_file = Some(p.to_string());
                out.push((p.to_string(), Vec::new()));
            }
        } else if let Some(rest) = line.strip_prefix("@@ ") {
            // "@@ -20,3 +25,4 @@ …"  →  parse the +25,4 part.
            let Some(file) = current_file.as_ref() else {
                continue;
            };
            if let Some(plus) = rest.split_whitespace().find(|t| t.starts_with('+')) {
                let spec = &plus[1..]; // strip leading '+'
                let (start_str, count_str) = spec.split_once(',').unwrap_or((spec, "1"));
                let start: u32 = start_str.parse().unwrap_or(0);
                let count: u32 = count_str.parse().unwrap_or(1);
                if count == 0 {
                    continue; // pure-deletion hunk, nothing to attribute on the new side
                }
                let end = start + count - 1;
                if let Some((_, ranges)) = out.iter_mut().find(|(f, _)| f == file) {
                    ranges.push((start, end));
                }
            }
        }
    }
    // Drop entries with no ranges (e.g. renames with no content diff).
    out.retain(|(_, ranges)| !ranges.is_empty());
    out
}

fn collect_git_untracked(repo_path: &std::path::Path) -> Vec<String> {
    let out = code_explorer_core::storage::git::command(repo_path)
        .args(["ls-files", "--others", "--exclude-standard"])
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn ranges_overlap(a_start: u32, a_end: u32, b_start: u32, b_end: u32) -> bool {
    a_start <= b_end && b_start <= a_end
}

/// Scan a node's file within `[start_line..end_line]` for occurrences of a
/// regex and return one edit descriptor per match. Returns an empty vec when
/// the file cannot be read or the node has no file path.
fn scan_node_occurrences(
    repo_path: &std::path::Path,
    node: &code_explorer_core::graph::types::GraphNode,
    re: &regex::Regex,
    new_name: &str,
) -> Vec<Value> {
    let file_path = &node.properties.file_path;
    if file_path.is_empty() {
        return Vec::new();
    }
    let Ok((_, content)) = code_explorer_core::source_read::read_source(repo_path, file_path, None)
    else {
        return Vec::new();
    };

    let start = node.properties.start_line.unwrap_or(1).saturating_sub(1) as usize;
    let end = match node.properties.end_line {
        Some(e) => e as usize,
        None => return Vec::new(), // no source range — skip
    };

    let mut edits: Vec<Value> = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        if idx < start || idx > end.saturating_sub(1) {
            continue;
        }
        for m in re.find_iter(line) {
            edits.push(json!({
                "file": file_path,
                "line": (idx + 1) as u32,
                "col": (m.start() + 1) as u32,
                "old_text": m.as_str(),
                "new_text": new_name,
                "snippet": truncate_snippet(line, 160),
            }));
        }
    }
    edits
}

/// Walk the repo (respecting .gitignore) and collect every `\btarget\b`
/// match NOT already present in `covered`.
fn scan_repo_for_identifier(
    repo_path: &std::path::Path,
    re: &regex::Regex,
    new_name: &str,
    covered: &std::collections::HashSet<(String, u32, u32)>,
) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let walker = ignore::WalkBuilder::new(repo_path)
        .hidden(false)
        .git_ignore(true)
        .build();
    for entry in walker.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        // Skip binary-ish extensions cheaply.
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if matches!(
                ext,
                "png"
                    | "jpg"
                    | "jpeg"
                    | "gif"
                    | "ico"
                    | "pdf"
                    | "zip"
                    | "tar"
                    | "gz"
                    | "bin"
                    | "exe"
                    | "dll"
                    | "so"
                    | "dylib"
                    | "jar"
                    | "class"
                    | "o"
                    | "a"
                    | "lib"
                    | "wasm"
                    | "mp4"
                    | "mp3"
                    | "woff"
                    | "woff2"
                    | "ttf"
                    | "eot"
            ) {
                continue;
            }
        }
        let rel = match path.strip_prefix(repo_path) {
            Ok(p) => p.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        let Ok((_, content)) = code_explorer_core::source_read::read_source(repo_path, &rel, None)
        else {
            continue;
        };
        for (idx, line) in content.lines().enumerate() {
            let line_no = (idx + 1) as u32;
            for m in re.find_iter(line) {
                if covered.contains(&(rel.clone(), line_no, (m.start() + 1) as u32)) {
                    continue;
                }
                out.push(json!({
                    "file": rel,
                    "line": line_no,
                    "col": (m.start() + 1) as u32,
                    "old_text": m.as_str(),
                    "new_text": new_name,
                    "snippet": truncate_snippet(line, 160),
                }));
            }
        }
        if out.len() > 500 {
            break; // cap response size for huge repos
        }
    }
    out
}

fn truncate_snippet(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.len() <= max {
        t.to_string()
    } else {
        // Find the largest char boundary <= max to avoid panicking on multi-byte UTF-8
        let end = t
            .char_indices()
            .take_while(|(i, _)| *i < max)
            .last()
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        format!("{}…", &t[..end])
    }
}

/// Apply graph_edits (high-confidence) to disk. Reads each file once,
/// patches all edits for it, then writes back. Returns per-file counts.
fn apply_edits_to_disk(repo_path: &std::path::Path, edits: &[Value]) -> std::io::Result<Value> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid rename edit");
    let edits: Vec<_> = edits
        .iter()
        .map(|e| {
            Ok(code_explorer_core::rename::Edit {
                file: e
                    .get("file")
                    .and_then(Value::as_str)
                    .ok_or_else(invalid)?
                    .to_string(),
                line: e
                    .get("line")
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(invalid)?,
                col: e
                    .get("col")
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(invalid)?,
                old_text: e
                    .get("old_text")
                    .and_then(Value::as_str)
                    .ok_or_else(invalid)?
                    .to_string(),
                new_text: e
                    .get("new_text")
                    .and_then(Value::as_str)
                    .ok_or_else(invalid)?
                    .to_string(),
            })
        })
        .collect::<std::io::Result<_>>()?;
    let applied = code_explorer_core::rename::apply(&edits, |file| {
        code_explorer_core::source_read::read_source(repo_path, file, None)
            .map_err(std::io::Error::other)
    })?;

    Ok(
        json!({"files": applied.iter().map(|(file, count)| json!({"file": file, "applied": count})).collect::<Vec<_>>()}),
    )
}

fn classify_risk(direct: usize, transitive: usize, processes: usize) -> &'static str {
    // Heuristic: a change is "high" if it hits a process or >10 transitive
    // dependents; "medium" if it touches 3+ direct symbols or any dependents;
    // "low" otherwise. Mirrors the upstream Code Explorer risk buckets.
    if processes >= 2 || transitive >= 20 {
        "high"
    } else if processes >= 1 || transitive >= 5 || direct >= 3 {
        "medium"
    } else if direct > 0 {
        "low"
    } else {
        "none"
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn memory_saves_in_one_second_do_not_overwrite() {
        let repo = tempfile::tempdir().unwrap();
        let mut backend = super::LocalBackend::new();
        let storage = repo.path().join(".codeexplorer");
        backend.registry.push(super::RegistryEntry {
            name: "fixture".into(),
            path: repo.path().display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        let second = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
        };
        for _ in 0..3 {
            let before = second();
            backend
                .tool_save_memory(&serde_json::json!({"repo":"fixture", "fact":"first"}))
                .await
                .unwrap();
            backend
                .tool_save_memory(&serde_json::json!({"repo":"fixture", "fact":"second"}))
                .await
                .unwrap();
            if before != second() {
                std::fs::remove_dir_all(storage.join("memory")).unwrap();
                continue;
            }
            let mut facts = std::fs::read_dir(storage.join("memory"))
                .unwrap()
                .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
                .collect::<Vec<_>>();
            facts.sort();
            assert_eq!(facts, ["first", "second"]);
            return;
        }
        panic!("could not perform two writes within one second");
    }
    #[test]
    fn duplicate_repo_names_require_id_or_path() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("A").join("projet");
        let second = root.path().join("B").join("projet");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let mut backend = super::LocalBackend::new();
        for path in [&first, &second] {
            backend.registry.push(super::RegistryEntry {
                name: "projet".into(),
                path: path.display().to_string(),
                storage_path: path.join(".codeexplorer").display().to_string(),
                indexed_at: String::new(),
                last_commit: String::new(),
                stats: None,
            });
        }
        let error = backend
            .resolve_repo(Some("projet"))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("Ambiguous")
                && error.contains(&first.display().to_string())
                && error.contains(&second.display().to_string()),
            "{error}"
        );
        for entry in &backend.registry {
            let id = code_explorer_core::storage::repo_manager::registry_entry_id(entry);
            assert_eq!(backend.resolve_repo(Some(&id)).unwrap().path, entry.path);
            assert_eq!(
                backend.resolve_repo(Some(&entry.path)).unwrap().path,
                entry.path
            );
        }
    }
    #[tokio::test]
    async fn cypher_reports_total_and_truncation_at_boundary() {
        for count in [999usize, 1000, 1001] {
            let repo = tempfile::tempdir().unwrap();
            let storage = repo.path().join(".codeexplorer");
            let mut graph = super::KnowledgeGraph::new();
            for i in 0..count {
                graph.add_node(super::tests::test_node(
                    &format!("id:{i}"),
                    super::NodeLabel::Function,
                    &format!("name{i}"),
                    "fixture.rs",
                ));
            }
            code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
            let mut backend = super::LocalBackend::new();
            backend.registry.push(super::RegistryEntry {
                name: "fixture".into(),
                path: repo.path().display().to_string(),
                storage_path: storage.display().to_string(),
                indexed_at: String::new(),
                last_commit: String::new(),
                stats: None,
            });
            let result = backend.tool_cypher(&serde_json::json!({"repo":"fixture", "query":"MATCH (n:Function) RETURN n.name"})).await.unwrap();
            assert_eq!(result["_meta"]["totalRows"], count);
            assert_eq!(result["_meta"]["rowCount"], count.min(1000));
            assert_eq!(result["_meta"]["truncated"], count > 1000);
        }
    }
    #[tokio::test]
    async fn cypher_refreshes_after_snapshot_replacement() {
        let repo = tempfile::tempdir().unwrap();
        let storage = repo.path().join(".codeexplorer");
        let snapshot = storage.join("graph.bin");
        let mut first = super::KnowledgeGraph::new();
        first.add_node(super::tests::test_node(
            "old",
            super::NodeLabel::Function,
            "old_name",
            "a.rs",
        ));
        code_explorer_db::snapshot::save_snapshot(&first, &snapshot).unwrap();
        let mut backend = super::LocalBackend::new();
        backend.registry.push(super::RegistryEntry {
            name: "fixture".into(),
            path: repo.path().display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        let args =
            serde_json::json!({"repo":"fixture", "query":"MATCH (n:Function) RETURN n.name"});
        assert!(backend
            .tool_cypher(&args)
            .await
            .unwrap()
            .to_string()
            .contains("old_name"));
        let mut second = super::KnowledgeGraph::new();
        second.add_node(super::tests::test_node(
            "new",
            super::NodeLabel::Function,
            "new_different_name",
            "a.rs",
        ));
        code_explorer_db::snapshot::save_snapshot(&second, &snapshot).unwrap();
        let result = backend.tool_cypher(&args).await.unwrap().to_string();
        assert!(
            result.contains("new_different_name") && !result.contains("old_name"),
            "{result}"
        );
    }

    #[tokio::test]
    async fn cypher_refreshes_when_snapshot_size_and_mtime_are_preserved() {
        let repo = tempfile::tempdir().unwrap();
        let storage = repo.path().join(".codeexplorer");
        let snapshot = storage.join("graph.bin");
        let mut first = super::KnowledgeGraph::new();
        first.add_node(super::tests::test_node(
            "node",
            super::NodeLabel::Function,
            "Before",
            "a.rs",
        ));
        code_explorer_db::snapshot::save_snapshot(&first, &snapshot).unwrap();
        let mut backend = super::LocalBackend::new();
        backend.registry.push(super::RegistryEntry {
            name: "fixture".into(),
            path: repo.path().display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        let args =
            serde_json::json!({"repo":"fixture", "query":"MATCH (n:Function) RETURN n.name"});
        assert!(backend
            .tool_cypher(&args)
            .await
            .unwrap()
            .to_string()
            .contains("Before"));
        let metadata = std::fs::metadata(&snapshot).unwrap();
        let mut replacement = super::KnowledgeGraph::new();
        replacement.add_node(super::tests::test_node(
            "node",
            super::NodeLabel::Function,
            "After!",
            "a.rs",
        ));
        code_explorer_db::snapshot::save_snapshot(&replacement, &snapshot).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&snapshot)
            .unwrap()
            .set_modified(metadata.modified().unwrap())
            .unwrap();
        assert_eq!(metadata.len(), std::fs::metadata(&snapshot).unwrap().len());
        assert_eq!(
            metadata.modified().unwrap(),
            std::fs::metadata(&snapshot).unwrap().modified().unwrap()
        );
        let after = backend.tool_cypher(&args).await.unwrap().to_string();
        assert!(after.contains("After!"), "{after}");
        assert!(!after.contains("Before"));
    }
    #[test]
    fn rename_scan_refuses_symlinks_when_creation_is_available() {
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("outside.rs"), "Foo\n").unwrap();
        let link = repo.path().join("alias.rs");
        #[cfg(unix)]
        let created = std::os::unix::fs::symlink(outside.path().join("outside.rs"), &link);
        #[cfg(windows)]
        let created = std::os::windows::fs::symlink_file(outside.path().join("outside.rs"), &link);
        #[cfg(not(any(unix, windows)))]
        let created: std::io::Result<()> = Err(std::io::Error::other("unsupported platform"));
        if let Err(error) = created {
            eprintln!("symlink creation unavailable: {error}");
            return;
        }
        let re = regex::Regex::new("Foo").unwrap();
        assert!(
            super::scan_repo_for_identifier(repo.path(), &re, "Bar", &Default::default())
                .is_empty()
        );
        let mut node =
            super::tests::test_node("alias", super::NodeLabel::Function, "Foo", "alias.rs");
        node.properties.start_line = Some(1);
        node.properties.end_line = Some(1);
        assert!(super::scan_node_occurrences(repo.path(), &node, &re, "Bar").is_empty());
    }
    #[test]
    fn rename_scan_refuses_sensitive_and_oversized_files() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join(".env"), "Foo\n").unwrap();
        std::fs::write(
            repo.path().join("large.rs"),
            format!("Foo\n{}", "x".repeat(1024 * 1024)),
        )
        .unwrap();
        std::fs::write(repo.path().join("ok.rs"), "Foo\n").unwrap();
        let re = regex::Regex::new("Foo").unwrap();
        let edits = super::scan_repo_for_identifier(repo.path(), &re, "Bar", &Default::default());
        assert_eq!(
            edits
                .iter()
                .map(|e| e["file"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["ok.rs"]
        );
        let mut node = super::tests::test_node("secret", super::NodeLabel::Function, "Foo", ".env");
        node.properties.start_line = Some(1);
        node.properties.end_line = Some(1);
        assert!(super::scan_node_occurrences(repo.path(), &node, &re, "Bar").is_empty());
    }

    #[tokio::test]
    async fn trace_refuses_sensitive_and_oversized_inputs_and_sources() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = super::KnowledgeGraph::new();
        let mut node = super::tests::test_node("target", super::NodeLabel::Function, "Foo", ".env");
        node.properties.start_line = Some(1);
        node.properties.end_line = Some(1);
        graph.add_node(node);
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        std::fs::write(temp.path().join(".env"), r#"[{"method":"Foo"}]"#).unwrap();
        std::fs::write(temp.path().join("trace.json"), r#"[{"method":"Foo"}]"#).unwrap();
        std::fs::write(
            temp.path().join("large.json"),
            format!(
                "[{{\"method\":\"Foo\",\"padding\":\"{}\"}}]",
                "x".repeat(1024 * 1024)
            ),
        )
        .unwrap();
        let mut backend = super::LocalBackend::new();
        backend.registry.push(super::RegistryEntry {
            name: "repo".into(),
            path: temp.path().display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        for path in [".env", "large.json"] {
            assert!(
                backend
                    .tool_analyze_execution_trace(
                        &serde_json::json!({"repo":"repo", "trace_file":path})
                    )
                    .await
                    .is_err(),
                "{path}"
            );
        }
        let result = backend
            .tool_analyze_execution_trace(
                &serde_json::json!({"repo":"repo", "trace_file":"trace.json"}),
            )
            .await
            .unwrap();
        assert!(!result.to_string().contains("sourceCode"));
        let absolute = temp.path().join("trace.json");
        assert!(backend
            .tool_analyze_execution_trace(
                &serde_json::json!({"repo":"repo", "trace_file":absolute.to_str().unwrap()})
            )
            .await
            .is_ok());
    }
    #[test]
    fn rename_multiple_occurrences_preserve_crlf_and_validate_before_write() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("a.rs"), "é old old\r\n").unwrap();
        let edit = |file, col| serde_json::json!({"file":file,"line":1,"col":col,"old_text":"old","new_text":"new"});
        assert!(
            super::apply_edits_to_disk(repo.path(), &[edit("a.rs", 4), edit("missing.rs", 1)])
                .is_err()
        );
        assert_eq!(
            std::fs::read(repo.path().join("a.rs")).unwrap(),
            "é old old\r\n".as_bytes()
        );
        super::apply_edits_to_disk(repo.path(), &[edit("a.rs", 4), edit("a.rs", 8)]).unwrap();
        assert_eq!(
            std::fs::read(repo.path().join("a.rs")).unwrap(),
            "é new new\r\n".as_bytes()
        );
    }

    #[test]
    fn rename_text_search_keeps_each_uncovered_column() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("a.rs"), "old old old\r\n").unwrap();
        let covered = std::collections::HashSet::from([("a.rs".to_string(), 1, 1)]);
        let edits = super::scan_repo_for_identifier(
            repo.path(),
            &regex::Regex::new("old").unwrap(),
            "new",
            &covered,
        );
        assert_eq!(
            edits
                .iter()
                .map(|e| e["col"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [5, 9]
        );
    }
    use super::*;
    use code_explorer_core::graph::types::{GraphNode, GraphRelationship, NodeProperties};

    #[tokio::test]
    async fn search_code_reports_bm25_when_hybrid_embeddings_are_missing() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = KnowledgeGraph::new();
        for n in 0..3 {
            graph.add_node(test_node(
                &format!("hybrid{n}"),
                NodeLabel::Function,
                "needle",
                "sample.rs",
            ));
        }
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "no-embeddings".into(),
            path: temp.path().display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        let response = backend
            .tool_search_code(
                &json!({"repo": "no-embeddings", "query": "needle", "hybrid": true, "offset": 0}),
            )
            .await
            .unwrap();
        let rows: Vec<Value> =
            serde_json::from_str(response["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(rows.len(), 3, "{response}");
        assert_eq!(response["_meta"]["hybrid"], false, "{response}");
    }

    /// Writes real `embeddings.bin` and `embeddings.meta.json` files, as
    /// `code-explorer embed` does, for the given vectors.
    fn write_test_embeddings(storage: &std::path::Path, entries: Vec<(String, Vec<f32>)>) {
        let dimension = entries[0].1.len();
        code_explorer_search::embeddings::save_embeddings(
            &storage.join("embeddings.bin"),
            &code_explorer_search::embeddings::EmbeddingStore {
                header: code_explorer_search::embeddings::EmbeddingHeader {
                    model_name: "test-axis".into(),
                    dimension,
                    count: entries.len(),
                    generated_at: "2026-04-24T00:00:00Z".into(),
                },
                entries,
            },
        )
        .unwrap();
        let config = EmbeddingConfig {
            model_name: "test-axis".into(),
            dimension,
            ..Default::default()
        };
        std::fs::write(
            storage.join("embeddings.meta.json"),
            serde_json::to_string(&config).unwrap(),
        )
        .unwrap();
    }

    /// Deterministic query vector: every query points along the first axis.
    fn axis_query(_: &str, _: &EmbeddingConfig) -> Vec<f32> {
        vec![1.0, 0.0, 0.0, 0.0]
    }

    /// Stored vector whose similarity to `axis_query` decreases with `rank`.
    fn near_axis(rank: usize) -> Vec<f32> {
        vec![1.0, rank as f32 * 0.05, 0.0, 0.0]
    }

    fn hybrid_backend(temp: &std::path::Path, storage: &std::path::Path) -> LocalBackend {
        let mut backend = LocalBackend::new();
        backend.query_embedder = axis_query;
        backend.registry.push(RegistryEntry {
            name: "hybrid".into(),
            path: temp.display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        backend
    }

    fn rows_of(response: &Value) -> Vec<Value> {
        serde_json::from_str(response["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// Hybrid mode with embeddings present: semantic neighbours always exist,
    /// so they must not suppress the literal fallback nor come before it.
    #[tokio::test]
    async fn hybrid_search_code_keeps_literal_rows_before_semantic_neighbours() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let marker = "Deux réponses sont déjà en cours";
        std::fs::write(
            temp.path().join("checks.ts"),
            format!("export function check() {{\n  throw new Error('{marker}');\n}}\n"),
        )
        .unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node("file", NodeLabel::File, "checks.ts", "checks.ts"));
        let mut vectors = vec![("file".to_string(), near_axis(40))];
        for n in 0..30 {
            let id = format!("other{n:02}");
            graph.add_node(test_node(&id, NodeLabel::Function, &id, "checks.ts"));
            vectors.push((id, near_axis(n)));
        }
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        write_test_embeddings(&storage, vectors);
        let mut backend = hybrid_backend(temp.path(), &storage);

        let response = backend
            .tool_search_code(
                &json!({"repo": "hybrid", "query": marker, "hybrid": true, "limit": 50}),
            )
            .await
            .unwrap();
        let rows = rows_of(&response);
        assert_eq!(response["_meta"]["hybrid"], true, "{response}");
        assert_eq!(rows[0]["matchType"], "literal", "{response}");
        assert_eq!(rows[0]["filePath"], "checks.ts");
        assert_eq!(rows[0]["startLine"], 2);
        assert!(rows[0]["snippet"].as_str().unwrap().contains(marker));
        // One page holds at most 20 rows: the literal one, then neighbours.
        assert_eq!(rows.len(), 20, "{response}");
        assert!(rows[1..].iter().all(|row| row["matchType"] == "semantic"));
        assert_eq!(rows[1]["nodeId"], "other00", "best neighbour first");

        let paged = backend
            .tool_search_code(
                &json!({"repo": "hybrid", "query": marker, "hybrid": true, "limit": 50, "offset": 0}),
            )
            .await
            .unwrap();
        assert_eq!(
            paged["_meta"]["total"],
            1 + HYBRID_SEMANTIC_NEIGHBORS,
            "{paged}"
        );
        assert_eq!(rows_of(&paged), rows);
    }

    /// Paged hybrid search: every BM25 hit is kept, name-contains hits stay
    /// lexical evidence, and `total` counts at most 20 semantic neighbours
    /// rather than the size of the vector index.
    #[tokio::test]
    async fn hybrid_search_code_pages_keep_every_lexical_hit_and_bound_neighbours() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = KnowledgeGraph::new();
        let mut vectors = Vec::new();
        for n in 0..53 {
            let id = format!("needle{n:02}");
            graph.add_node(test_node(&id, NodeLabel::Function, "needle", "sample.rs"));
            // Lexical hits are semantically far: the closest vectors belong to
            // the unrelated nodes, as with a real model on a literal query.
            vectors.push((id, near_axis(100 + n)));
        }
        for n in 0..40 {
            let id = format!("other{n:02}");
            graph.add_node(test_node(&id, NodeLabel::Function, &id, "sample.rs"));
            vectors.push((id, near_axis(n)));
        }
        let lexical: std::collections::BTreeSet<String> = FtsIndex::build(&graph)
            .search(&graph, "needle", None, 1000)
            .into_iter()
            .map(|hit| hit.node_id)
            .collect();
        assert_eq!(lexical.len(), 53);
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        write_test_embeddings(&storage, vectors);
        let mut backend = hybrid_backend(temp.path(), &storage);

        let mut rows = Vec::new();
        let mut offset = 0;
        let mut list_id = Value::Null;
        loop {
            let mut args = json!({"repo": "hybrid", "query": "needle", "hybrid": true, "limit": 7, "offset": offset});
            if offset > 0 {
                args["list_id"] = list_id.clone();
            }
            let page = backend.tool_search_code(&args).await.unwrap();
            assert_eq!(page["_meta"]["hybrid"], true, "{page}");
            assert_eq!(
                page["_meta"]["total"],
                53 + HYBRID_SEMANTIC_NEIGHBORS,
                "{page}"
            );
            list_id = page["_meta"]["list_id"].clone();
            rows.extend(rows_of(&page));
            if !page["_meta"]["has_more"].as_bool().unwrap() {
                break;
            }
            offset = page["_meta"]["next_offset"].as_u64().unwrap() as usize;
        }
        let ids: Vec<String> = rows
            .iter()
            .map(|row| row["nodeId"].as_str().unwrap().to_string())
            .collect();
        let head: std::collections::BTreeSet<String> = ids[..53].iter().cloned().collect();
        assert_eq!(head, lexical, "every BM25 hit, before any neighbour");
        assert!(rows[..53].iter().all(|row| row.get("matchType").is_none()));
        let expected_neighbours: Vec<String> = (0..HYBRID_SEMANTIC_NEIGHBORS)
            .map(|n| format!("other{n:02}"))
            .collect();
        assert_eq!(ids[53..], expected_neighbours[..]);
        assert!(rows[53..].iter().all(|row| row["matchType"] == "semantic"));
    }

    /// A name-contains hit (no BM25 token) is lexical evidence too: it comes
    /// before semantic neighbours even when its vector is the farthest.
    #[tokio::test]
    async fn hybrid_search_code_keeps_name_matches_before_semantic_neighbours() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node(
            "named",
            NodeLabel::Function,
            "parseConfigFile",
            "sample.rs",
        ));
        let mut vectors = vec![("named".to_string(), vec![0.0, 1.0, 0.0, 0.0])];
        for n in 0..25 {
            let id = format!("other{n:02}");
            graph.add_node(test_node(&id, NodeLabel::Function, &id, "sample.rs"));
            vectors.push((id, near_axis(n)));
        }
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        write_test_embeddings(&storage, vectors);
        let mut backend = hybrid_backend(temp.path(), &storage);

        let response = backend
            .tool_search_code(
                &json!({"repo": "hybrid", "query": "seConfigFi", "hybrid": true, "limit": 50}),
            )
            .await
            .unwrap();
        let rows = rows_of(&response);
        assert_eq!(response["_meta"]["hybrid"], true, "{response}");
        assert_eq!(rows[0]["nodeId"], "named", "{response}");
        assert!(rows[0].get("matchType").is_none());
        assert_eq!(rows.len(), 20, "{response}");
        assert!(rows[1..].iter().all(|row| row["matchType"] == "semantic"));
        let paged = backend
            .tool_search_code(
                &json!({"repo": "hybrid", "query": "seConfigFi", "hybrid": true, "limit": 50, "offset": 0}),
            )
            .await
            .unwrap();
        assert_eq!(
            paged["_meta"]["total"],
            1 + HYBRID_SEMANTIC_NEIGHBORS,
            "{paged}"
        );
        assert_eq!(rows_of(&paged), rows);
    }

    #[tokio::test]
    async fn offset_pages_cover_all_results_once() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = KnowledgeGraph::new();
        for n in 0..53 {
            graph.add_node(test_node(
                &format!("node{n:02}"),
                NodeLabel::Function,
                "needle",
                "sample.rs",
            ));
        }
        let expected: Vec<_> = FtsIndex::build(&graph)
            .search(&graph, "needle", None, 100)
            .into_iter()
            .map(|hit| hit.node_id)
            .collect();
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "pages".into(),
            path: temp.path().display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        assert!(backend
            .tool_search_code(&json!({"query": "needle", "offset": 0, "rerank": true}))
            .await
            .is_err());
        assert!(backend
            .tool_query(&json!({"repo": "pages", "query": "needle", "offset": -1}))
            .await
            .is_err());
        for tool in ["query", "search_code"] {
            let mut ids = Vec::new();
            let mut offset = 0;
            let mut list_id = Value::Null;
            loop {
                let mut args = json!({"repo":"pages", "query":"needle", "limit": 7, "offset": offset, "group_by_process": false});
                if offset > 0 {
                    args["list_id"] = list_id.clone();
                }
                let result = backend.call_tool(tool, &args).await.unwrap();
                list_id = result["_meta"]["list_id"].clone();
                let page: Vec<Value> =
                    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
                assert_eq!(result["_meta"]["total"], 53);
                assert_eq!(result["_meta"]["returned"], page.len());
                ids.extend(
                    page.iter()
                        .map(|row| row["nodeId"].as_str().unwrap().to_string()),
                );
                if !result["_meta"]["has_more"].as_bool().unwrap() {
                    break;
                }
                offset = result["_meta"]["next_offset"].as_u64().unwrap() as usize;
            }
            assert_eq!(ids, expected);
            let mut sorted = ids.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), 53);
            let past = backend.call_tool(tool, &json!({"repo":"pages", "query":"needle", "offset": 999, "list_id": list_id, "group_by_process": false})).await.unwrap();
            assert_eq!(past["_meta"]["returned"], 0);
            assert_eq!(past["_meta"]["has_more"], false);
        }
    }

    #[tokio::test]
    async fn query_rejects_blank_text_before_resolving_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        let mut backend = LocalBackend::with_registry_path(dir.path().join("registry.json"));
        for query in ["", "   ", "\t\n", "\u{2003}"] {
            let error = backend
                .tool_query(&json!({ "query": query }))
                .await
                .unwrap_err();
            assert_eq!(error.error_code(), -32602, "{error}");
            assert_eq!(error.slug(), "INVALID_ARGUMENTS");
            assert!(matches!(
                error,
                McpError::InvalidArguments { tool, reason }
                    if tool == "query"
                        && reason.contains("Search query cannot be empty")
                        && reason.contains("symbol or search terms")
            ));
        }
        assert!(!dir.path().join("registry.json").exists());
    }

    #[tokio::test]
    async fn essential_tools_reject_blank_arguments_before_repository_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let mut backend = LocalBackend::with_registry_path(dir.path().join("registry.json"));
        for value in ["", "   ", "\t\n", "\u{2003}"] {
            for (tool, arg) in [("search_code", "query"), ("impact", "target")] {
                let args = json!({arg: value});
                let result = match tool {
                    "search_code" => backend.tool_search_code(&args).await,
                    _ => backend.tool_impact(&args).await,
                };
                let error = result.unwrap_err();
                assert_eq!(error.error_code(), -32602, "{tool}: {error}");
                assert_eq!(error.slug(), "INVALID_ARGUMENTS");
            }
        }
        assert!(!dir.path().join("registry.json").exists());
    }

    #[test]
    fn call_neighbors_exclude_class_ownership_and_imports() {
        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node("class", NodeLabel::Class, "Flask", "src/app.py"));
        graph.add_node(test_node(
            "caller",
            NodeLabel::Function,
            "wsgi_app",
            "src/app.py",
        ));
        let adjacency = HashMap::from([(
            "target".into(),
            vec![
                ("class".into(), RelationshipType::HasMethod),
                ("class".into(), RelationshipType::Imports),
                ("caller".into(), RelationshipType::Calls),
            ],
        )]);
        let neighbors = LocalBackend::collect_neighbors(&graph, &adjacency, "target", 10);
        assert_eq!(neighbors.len(), 1);
        assert_eq!(neighbors[0]["name"], "wsgi_app");
        assert_eq!(neighbors[0]["filePath"], "src/app.py");
    }

    fn test_node(id: &str, label: NodeLabel, name: &str, file_path: &str) -> GraphNode {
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

    fn test_rel(
        id: &str,
        source_id: &str,
        target_id: &str,
        rel_type: RelationshipType,
    ) -> GraphRelationship {
        GraphRelationship {
            id: id.to_string(),
            source_id: source_id.to_string(),
            target_id: target_id.to_string(),
            rel_type,
            confidence: 1.0,
            reason: "test".to_string(),
            step: None,
        }
    }

    #[tokio::test]
    async fn query_warns_about_uncommitted_indexed_source_changes() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path();
        let source = repo.join("sample.rs");
        std::fs::write(&source, "fn hello() {}\n").unwrap();
        let storage = repo.join(".codeexplorer");
        std::fs::create_dir_all(&storage).unwrap();
        let entries = code_explorer_ingest::phases::structure::walk_repository(repo).unwrap();
        let manifest = code_explorer_ingest::manifest::build_manifest_from_entries(&entries);
        code_explorer_ingest::manifest::save_manifest(
            &manifest,
            &code_explorer_ingest::manifest::manifest_path(&storage),
        )
        .unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node(
            "hello",
            NodeLabel::Function,
            "hello",
            "sample.rs",
        ));
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "freshness".into(),
            path: repo.display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        for (tool, args) in [
            ("context", json!({"repo":"freshness", "name":"hello"})),
            ("impact", json!({"repo":"freshness", "target":"hello"})),
            (
                "cypher",
                json!({"repo":"freshness", "query":"MATCH (n:Function) RETURN n.name"}),
            ),
        ] {
            assert!(
                backend.call_tool(tool, &args).await.unwrap()["_meta"]["staleWarning"].is_null()
            );
            std::fs::write(&source, "fn hello() { changed(); }\n").unwrap();
            let result = backend.call_tool(tool, &args).await.unwrap();
            assert!(
                result["_meta"]["staleWarning"].as_str().is_some(),
                "{tool}: {result}"
            );
            std::fs::write(&source, "fn hello() {}\n").unwrap();
        }
        for grouped in [true, false] {
            let args = json!({"repo":"freshness", "query":"hello", "group_by_process":grouped});
            assert!(
                backend.call_tool("query", &args).await.unwrap()["_meta"]["staleWarning"].is_null()
            );
            std::fs::write(&source, "fn hello() { changed(); }\n").unwrap();
            let result = backend.call_tool("query", &args).await.unwrap();
            assert!(
                result["_meta"]["staleWarning"]
                    .as_str()
                    .unwrap()
                    .contains("sources modifiees"),
                "{result}"
            );
            std::fs::write(&source, "fn hello() {}\n").unwrap();
        }
    }

    #[tokio::test]
    async fn symbol_tools_share_exact_identity_and_report_every_ambiguity() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = KnowledgeGraph::new();
        for (id, label, name, path) in [
            ("upper", NodeLabel::Function, "IsFQDN", "src/check.ts"),
            ("lower", NodeLabel::Function, "isFQDN", "src/check.ts"),
            ("prod", NodeLabel::Class, "Basket", "src/Basket.cs"),
            ("test", NodeLabel::Class, "Basket", "tests/Basket.cs"),
        ] {
            graph.add_node(test_node(id, label, name, path));
        }
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "symbols".into(),
            path: temp.path().to_string_lossy().into(),
            storage_path: storage.to_string_lossy().into(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        for tool in [
            "context",
            "impact",
            "rename",
            "coverage",
            "diagram",
            "get_insights",
        ] {
            let result = backend.call_tool(tool, &json!({"repo":"symbols", "name":"Basket", "target":"Basket", "symbol":"Basket", "new_name":"Cart"})).await;
            let error = result.expect_err(tool);
            assert_eq!(error.slug(), "AMBIGUOUS_SYMBOL", "{tool}: {error}");
            assert_eq!(
                error.error_data()["candidates"].as_array().unwrap().len(),
                2,
                "{tool}"
            );
        }
        let result = backend
            .call_tool(
                "context",
                &json!({"repo":"symbols", "name":"isFQDN", "file":"src/check.ts"}),
            )
            .await
            .unwrap();
        let rows: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(rows[0]["n"]["id"], "lower");
        let result = backend
            .call_tool(
                "context",
                &json!({"repo":"symbols", "name":"Basket", "uid":"prod"}),
            )
            .await
            .unwrap();
        let rows: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(rows[0]["n"]["id"], "prod");
    }

    #[tokio::test]
    async fn regression_search_code_finds_literal_in_indexed_sources() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        std::fs::write(
            temp.path().join("checks.ts"),
            "export function check() {\n  throw new Error('adresse non publique refusée');\n}\n",
        )
        .unwrap();
        std::fs::write(
            temp.path().join("unindexed.ts"),
            "adresse non publique refusée",
        )
        .unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node("file", NodeLabel::File, "checks.ts", "checks.ts"));
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "literal".into(),
            path: temp.path().to_string_lossy().into(),
            storage_path: storage.to_string_lossy().into(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        let result = backend
            .call_tool(
                "search_code",
                &json!({"repo":"literal", "query":"adresse non publique refusée"}),
            )
            .await
            .unwrap();
        let rows: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1, "{result}");
        let paged = backend
            .call_tool(
                "search_code",
                &json!({"repo":"literal", "query":"adresse non publique refusée", "offset":0}),
            )
            .await
            .unwrap();
        let paged_rows: Value =
            serde_json::from_str(paged["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(rows, paged_rows);
        assert_eq!(rows[0]["filePath"], "checks.ts");
        assert_eq!(rows[0]["startLine"], 2);
        assert!(rows[0]["snippet"]
            .as_str()
            .unwrap()
            .contains("adresse non publique refusée"));
    }

    /// `search_code` re-reads sources for literal rows. A source edited between
    /// two pages must not shift the announced offset silently: the `list_id`
    /// returned with a page makes the next one refuse a changed list.
    #[tokio::test]
    async fn offset_pages_refuse_a_list_changed_since_list_id() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let marker = "Adresse non publique refusée !";
        let mut graph = KnowledgeGraph::new();
        for name in ["alpha.ts", "beta.ts", "gamma.ts"] {
            let tail = if name == "alpha.ts" {
                String::new()
            } else {
                format!("// {marker}\n")
            };
            std::fs::write(
                temp.path().join(name),
                format!("export const x = 1;\n{tail}"),
            )
            .unwrap();
            graph.add_node(test_node(name, NodeLabel::File, name, name));
        }
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "liste".into(),
            path: temp.path().to_string_lossy().into(),
            storage_path: storage.to_string_lossy().into(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        let page = |result: &Value| {
            let rows: Vec<Value> =
                serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            rows[0]["filePath"].as_str().unwrap().to_string()
        };
        let first = backend
            .call_tool(
                "search_code",
                &json!({"repo":"liste", "query": marker, "limit": 1, "offset": 0}),
            )
            .await
            .unwrap();
        assert_eq!(page(&first), "beta.ts");
        let list_id = first["_meta"]["list_id"].as_str().unwrap().to_string();
        let unchanged = backend
            .call_tool(
                "search_code",
                &json!({"repo":"liste", "query": marker, "limit": 1, "offset": 1, "list_id": list_id}),
            )
            .await
            .unwrap();
        assert_eq!(page(&unchanged), "gamma.ts");
        assert_eq!(unchanged["_meta"]["list_id"], list_id.as_str());
        let bare = backend
            .call_tool(
                "search_code",
                &json!({"repo":"liste", "query": marker, "limit": 1, "offset": 1}),
            )
            .await
            .expect_err("a later page without list_id cannot detect a change");
        assert!(bare.to_string().contains("requires list_id"), "{bare}");

        let alpha = temp.path().join("alpha.ts");
        let source = std::fs::read_to_string(&alpha).unwrap() + &format!("// {marker}\n");
        std::fs::write(&alpha, source).unwrap();
        let changed = backend
            .call_tool(
                "search_code",
                &json!({"repo":"liste", "query": marker, "limit": 1, "offset": 1, "list_id": list_id}),
            )
            .await
            .expect_err("a changed list must be refused");
        assert!(
            changed.to_string().contains("restart at offset 0"),
            "{changed}"
        );
        let restart = backend
            .call_tool(
                "search_code",
                &json!({"repo":"liste", "query": marker, "limit": 1, "offset": 0}),
            )
            .await
            .unwrap();
        assert_eq!(page(&restart), "alpha.ts");
        assert_ne!(restart["_meta"]["list_id"], list_id.as_str());

        // `query` carries the same contract over the indexed list.
        let indexed = backend
            .call_tool(
                "query",
                &json!({"repo":"liste", "query":"gamma", "offset": 0, "group_by_process": false}),
            )
            .await
            .unwrap();
        assert!(indexed["_meta"]["list_id"].is_string(), "{indexed}");
        assert!(backend
            .call_tool(
                "query",
                &json!({"repo":"liste", "query":"gamma", "offset": 0, "list_id": "autre", "group_by_process": false}),
            )
            .await
            .is_err());
    }

    #[tokio::test]
    async fn regression_search_code_reports_neighbor_totals() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = KnowledgeGraph::new();
        // Function uses FTS; Const exercises the name-contains fallback.
        for (id, label, name) in [
            ("hub", NodeLabel::Function, "regressionhub"),
            ("fallback", NodeLabel::Const, "regressionfallback"),
            ("empty", NodeLabel::Function, "regressionempty"),
        ] {
            graph.add_node(test_node(id, label, name, "src/app.rs"));
        }
        for i in 0..8 {
            let id = format!("caller{i}");
            graph.add_node(test_node(&id, NodeLabel::Function, &id, "src/app.rs"));
            for target in ["hub", "fallback"] {
                let kind = [
                    RelationshipType::Calls,
                    RelationshipType::CallsAction,
                    RelationshipType::CallsService,
                ][i % 3];
                graph.add_relationship(test_rel(&format!("{target}{i}"), &id, target, kind));
            }
        }
        // Exactly five callees: not truncated. Non-call relationships don't count.
        for i in 0..5 {
            for source in ["hub", "fallback"] {
                graph.add_relationship(test_rel(
                    &format!("out{source}{i}"),
                    source,
                    &format!("caller{i}"),
                    RelationshipType::Calls,
                ));
            }
        }
        graph.add_relationship(test_rel(
            "not-a-call",
            "empty",
            "hub",
            RelationshipType::Imports,
        ));
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "regression".into(),
            path: temp.path().to_string_lossy().into(),
            storage_path: storage.to_string_lossy().into(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        for (query, total) in [
            ("regressionhub", 8),
            ("regressionfallback", 8),
            ("regressionempty", 0),
        ] {
            let result = backend
                .call_tool("search_code", &json!({"repo":"regression", "query":query}))
                .await
                .unwrap();
            let rows: Value =
                serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            let paged = backend
                .call_tool(
                    "search_code",
                    &json!({"repo":"regression", "query":query, "offset":0}),
                )
                .await
                .unwrap();
            let paged_rows: Value =
                serde_json::from_str(paged["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(rows, paged_rows, "{query}");
            let hit = rows
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["name"] == query)
                .unwrap();
            assert_eq!(hit["callers_total"], total, "{query}: {hit}");
            assert_eq!(
                hit["callers"].as_array().unwrap().len(),
                total.min(5) as usize
            );
            assert_eq!(hit["callers_truncated"], total > 5);
            assert_eq!(hit["callees_total"], if total == 0 { 0 } else { 5 });
            assert_eq!(hit["callees_truncated"], false);
        }
    }

    #[tokio::test]
    async fn regression_exclude_tests_mcp_filters_graph_and_selection() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = KnowledgeGraph::new();
        for (id, name, path, inline) in [
            ("target", "process_order", "src/app.rs", false),
            ("prod", "prod_entry", "src/app.rs", false),
            ("test", "external_test", "tests/app.rs", false),
            ("inline", "inline_test", "src/app.rs", true),
            ("hop", "two_hop_test", "src/app.rs", true),
            ("leaf", "leaf", "src/app.rs", false),
        ] {
            let mut n = test_node(id, NodeLabel::Function, name, path);
            n.properties.is_test = inline.then_some(true);
            graph.add_node(n);
        }
        for (id, source, target) in [
            ("a", "prod", "target"),
            ("b", "test", "target"),
            ("c", "inline", "target"),
            ("d", "hop", "prod"),
            ("e", "target", "leaf"),
        ] {
            graph.add_relationship(test_rel(id, source, target, RelationshipType::Calls));
        }
        // Production must not be reachable through an excluded test bridge.
        graph.add_relationship(test_rel("bridge", "leaf", "test", RelationshipType::Calls));
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "regression".into(),
            path: temp.path().to_string_lossy().into(),
            storage_path: storage.to_string_lossy().into(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        for tool in ["context", "impact"] {
            let mut args = json!({"repo":"regression", "name":"process_order", "target":"process_order", "direction":"upstream"});
            let plain = backend.call_tool(tool, &args).await.unwrap();
            if tool == "impact" {
                assert!(plain["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("0 is not proof of absence"));
                let empty = backend.call_tool("impact", &json!({"repo":"regression", "target":"leaf", "direction":"downstream", "exclude_tests":true})).await.unwrap();
                assert_eq!(empty["_meta"]["counts"]["downstream"], 0);
                assert!(empty["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("0 is not proof of absence"));
            }
            args["exclude_tests"] = json!(false);
            let explicit = backend.call_tool(tool, &args).await.unwrap();
            assert_eq!(
                plain["content"], explicit["content"],
                "default output bytes must stay identical"
            );
            assert!(plain["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("external_test"));
            args["exclude_tests"] = json!(true);
            let filtered = backend.call_tool(tool, &args).await.unwrap();
            let text = filtered["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("prod_entry"), "{text}");
            for name in ["external_test", "inline_test", "two_hop_test"] {
                assert!(!text.contains(name), "{tool} leaked {name}: {text}");
            }
            if tool == "impact" {
                assert!(!text.contains("leaf"), "test bridge must be pruned: {text}");
            }
        }
    }

    #[tokio::test]
    async fn regression_impact_mcp_owner_expansion_opt_in() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path().join(".codeexplorer");
        let mut graph = KnowledgeGraph::new();
        for (id, label) in [
            ("owner", NodeLabel::Class),
            ("method", NodeLabel::Method),
            ("direct", NodeLabel::Function),
            ("consumer", NodeLabel::Function),
        ] {
            graph.add_node(test_node(id, label, id, "src/app.ts"));
        }
        for (id, source, target, kind) in [
            ("a", "owner", "method", RelationshipType::HasMethod),
            ("b", "direct", "method", RelationshipType::Calls),
            ("c", "consumer", "owner", RelationshipType::Calls),
        ] {
            graph.add_relationship(test_rel(id, source, target, kind));
        }
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "regression".into(),
            path: temp.path().to_string_lossy().into(),
            storage_path: storage.to_string_lossy().into(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        let mut args = json!({"repo":"regression","target":"method","direction":"upstream"});
        let plain = backend.call_tool("impact", &args).await.unwrap();
        assert!(!plain["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("consumer"));
        assert_eq!(plain["_meta"]["expandOwners"], false);
        args["expand_owners"] = json!(true);
        let expanded = backend.call_tool("impact", &args).await.unwrap();
        assert!(expanded["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("consumer"));
    }

    #[test]
    fn test_local_backend_new() {
        let backend = LocalBackend::new();
        assert!(backend.registry().is_empty());
    }

    #[test]
    fn test_cached_indexes_refresh_when_snapshot_is_replaced() {
        let storage_dir = std::env::temp_dir().join(format!(
            "code-explorer-mcp-cache-refresh-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let snap_path = storage_dir.join("graph.bin");

        let mut first_graph = KnowledgeGraph::new();
        first_graph.add_node(test_node(
            "Class:src/old.rs:OldSymbol",
            NodeLabel::Class,
            "OldSymbol",
            "src/old.rs",
        ));
        first_graph.add_node(test_node(
            "Method:src/old.rs:old_method",
            NodeLabel::Method,
            "old_method",
            "src/old.rs",
        ));
        first_graph.add_relationship(test_rel(
            "old-membership",
            "Class:src/old.rs:OldSymbol",
            "Method:src/old.rs:old_method",
            RelationshipType::HasMethod,
        ));
        code_explorer_db::snapshot::save_snapshot(&first_graph, &snap_path).unwrap();

        let mut backend = LocalBackend::new();
        let (cached_graph, cached_indexes, cached_fts) =
            backend.load_cached_indexes(&snap_path).unwrap();
        assert!(cached_graph
            .get_node("Class:src/old.rs:OldSymbol")
            .is_some());
        assert!(cached_indexes
            .outgoing
            .contains_key("Class:src/old.rs:OldSymbol"));
        assert_eq!(
            cached_fts
                .search(&cached_graph, "OldSymbol", None, 10)
                .len(),
            1
        );

        let mut replacement_graph = KnowledgeGraph::new();
        replacement_graph.add_node(test_node(
            "Class:src/new.rs:ReplacementSymbolWithLongerName",
            NodeLabel::Class,
            "ReplacementSymbolWithLongerName",
            "src/new.rs",
        ));
        replacement_graph.add_node(test_node(
            "Method:src/new.rs:replacement_method_with_longer_name",
            NodeLabel::Method,
            "replacement_method_with_longer_name",
            "src/new.rs",
        ));
        replacement_graph.add_relationship(test_rel(
            "replacement-membership-with-longer-id",
            "Class:src/new.rs:ReplacementSymbolWithLongerName",
            "Method:src/new.rs:replacement_method_with_longer_name",
            RelationshipType::HasMethod,
        ));
        code_explorer_db::snapshot::save_snapshot(&replacement_graph, &snap_path).unwrap();

        let (refreshed_graph, refreshed_indexes, refreshed_fts) =
            backend.load_cached_indexes(&snap_path).unwrap();

        assert!(!Arc::ptr_eq(&cached_graph, &refreshed_graph));
        assert!(!Arc::ptr_eq(&cached_indexes, &refreshed_indexes));
        assert!(!Arc::ptr_eq(&cached_fts, &refreshed_fts));
        assert!(refreshed_graph
            .get_node("Class:src/new.rs:ReplacementSymbolWithLongerName")
            .is_some());
        assert!(refreshed_graph
            .get_node("Class:src/old.rs:OldSymbol")
            .is_none());
        assert!(refreshed_indexes
            .outgoing
            .contains_key("Class:src/new.rs:ReplacementSymbolWithLongerName"));
        assert!(!refreshed_indexes
            .outgoing
            .contains_key("Class:src/old.rs:OldSymbol"));
        assert_eq!(
            refreshed_fts
                .search(
                    &refreshed_graph,
                    "ReplacementSymbolWithLongerName",
                    None,
                    10,
                )
                .len(),
            1
        );
        assert!(refreshed_fts
            .search(&refreshed_graph, "OldSymbol", None, 10)
            .is_empty());

        std::fs::remove_dir_all(storage_dir).unwrap();
    }

    #[test]
    fn test_cached_snapshot_does_not_survive_snapshot_removal() {
        let storage_dir = std::env::temp_dir().join(format!(
            "code-explorer-mcp-cache-removal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let snap_path = storage_dir.join("graph.bin");
        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node(
            "Class:src/cached.rs:CachedSymbol",
            NodeLabel::Class,
            "CachedSymbol",
            "src/cached.rs",
        ));
        code_explorer_db::snapshot::save_snapshot(&graph, &snap_path).unwrap();

        let mut backend = LocalBackend::new();
        backend.load_cached_indexes(&snap_path).unwrap();
        std::fs::remove_file(&snap_path).unwrap();

        assert!(backend.load_cached_snapshot(&snap_path).is_err());
        assert!(!backend.snapshot_cache.contains_key(&snap_path));
        assert!(!backend.indexes_cache.contains_key(&snap_path));
        assert!(!backend.fts_cache.contains_key(&snap_path));

        std::fs::remove_dir_all(storage_dir).unwrap();
    }

    /// Unique sandbox directory for a test, cleaned up by the caller.
    fn sandbox(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "code-explorer-mcp-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_registry(path: &std::path::Path, entries: &[RegistryEntry]) {
        std::fs::write(path, serde_json::to_string_pretty(entries).unwrap()).unwrap();
    }

    fn entry_for(path: &std::path::Path) -> RegistryEntry {
        RegistryEntry {
            name: path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap()
                .to_string(),
            path: path.display().to_string(),
            storage_path: path.join(".codeexplorer").display().to_string(),
            indexed_at: "2026-09-08T00:00:00Z".to_string(),
            last_commit: "deadbeef".to_string(),
            stats: None,
        }
    }

    fn write_index_meta(repo: &std::path::Path) {
        let storage = repo.join(".codeexplorer");
        std::fs::create_dir_all(&storage).unwrap();
        let meta = repo_manager::RepoMeta {
            repo_path: repo.display().to_string(),
            last_commit: "cafebabe".to_string(),
            indexed_at: "2026-09-08T01:00:00Z".to_string(),
            schema_version: None,
            stats: None,
        };
        std::fs::write(
            storage.join("meta.json"),
            serde_json::to_string_pretty(&meta).unwrap(),
        )
        .unwrap();
    }

    /// D1: a repository indexed *after* the MCP server started must resolve
    /// without restarting the server.
    #[tokio::test]
    async fn test_registry_reload_after_repo_indexed_mid_session() {
        let dir = sandbox("d1-reload");
        let registry_path = dir.join("registry.json");
        write_registry(&registry_path, &[]);

        let repo = dir.join("indexed-later");
        std::fs::create_dir_all(&repo).unwrap();
        write_index_meta(&repo);
        std::fs::write(repo.join(".codeexplorer/graph.bin"), b"{}").unwrap();

        let mut backend = LocalBackend::with_registry_path(registry_path.clone());
        backend.init().unwrap();
        assert!(backend.resolve_repo(Some("indexed-later")).is_err());

        // `code-explorer analyze` runs here, in another process.
        write_registry(&registry_path, &[entry_for(&repo)]);

        // Any tool call refreshes the registry before dispatching.
        let listed = backend.call_tool("list_repos", &json!({})).await.unwrap();
        assert!(serde_json::to_string(&listed)
            .unwrap()
            .contains("indexed-later"));
        let resolved = backend.resolve_repo(Some("indexed-later")).unwrap();
        assert_eq!(resolved.name, "indexed-later");

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A registry that becomes unreadable must not drop repositories that were
    /// already resolving.
    #[tokio::test]
    async fn test_unreadable_registry_keeps_previous_snapshot() {
        let dir = sandbox("d1-corrupt");
        let registry_path = dir.join("registry.json");
        let repo = dir.join("still-there");
        std::fs::create_dir_all(&repo).unwrap();
        write_registry(&registry_path, &[entry_for(&repo)]);

        let mut backend = LocalBackend::with_registry_path(registry_path.clone());
        backend.init().unwrap();
        assert!(backend.resolve_repo(Some("still-there")).is_ok());

        std::fs::write(&registry_path, "{ this is not json").unwrap();
        let _ = backend.call_tool("list_repos", &json!({})).await;
        assert!(backend.resolve_repo(Some("still-there")).is_ok());

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Trailing separators and `.` segments name the same repository.
    #[test]
    fn test_resolve_repo_accepts_non_canonical_path() {
        let dir = sandbox("d1-canonical");
        let repo = dir.join("wt");
        std::fs::create_dir_all(&repo).unwrap();
        let canonical = repo.canonicalize().unwrap();

        let mut backend = LocalBackend::new();
        backend.registry.push(entry_for(&canonical));

        for spelling in [
            repo.display().to_string(),
            format!("{}/", repo.display()),
            format!("{}/./", repo.display()),
            format!("{}/../wt", repo.display()),
        ] {
            let resolved = backend
                .resolve_repo(Some(&spelling))
                .unwrap_or_else(|e| panic!("{spelling} should resolve: {e}"));
            assert_eq!(resolved.name, "wt");
        }

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An index present on disk but absent from the registry still resolves —
    /// the CLI reads it, so the MCP server must too.
    #[test]
    fn test_resolve_repo_falls_back_to_index_on_disk() {
        let dir = sandbox("d1-orphan");
        let repo = dir.join("orphan-index");
        std::fs::create_dir_all(&repo).unwrap();
        write_index_meta(&repo);

        let backend = LocalBackend::with_registry_path(dir.join("registry.json"));
        let resolved = backend
            .resolve_repo(Some(&repo.display().to_string()))
            .unwrap();

        assert_eq!(resolved.name, "orphan-index");
        assert_eq!(resolved.last_commit, "cafebabe");
        assert!(resolved.storage_path.ends_with(".codeexplorer"));

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The residual error must name the path that was searched and the exact
    /// command that repairs the situation.
    #[test]
    fn test_repo_not_found_error_is_actionable() {
        let dir = sandbox("d1-message");
        let repo = dir.join("never-indexed");
        std::fs::create_dir_all(&repo).unwrap();
        let registry_path = dir.join("registry.json");
        write_registry(&registry_path, &[]);

        let mut backend = LocalBackend::with_registry_path(registry_path.clone());
        backend.init().unwrap();
        let message = backend
            .resolve_repo(Some(&repo.display().to_string()))
            .unwrap_err()
            .to_string();

        assert!(message.contains("never-indexed"), "{message}");
        assert!(
            message.contains(&registry_path.display().to_string()),
            "{message}"
        );
        assert!(message.contains("meta.json"), "{message}");
        assert!(message.contains("code-explorer analyze"), "{message}");

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A registry entry whose index was deleted must not be offered: an agent
    /// would pick it and every tool would then fail on it.
    #[tokio::test]
    async fn test_list_repos_hides_entries_whose_index_is_gone() {
        let dir = sandbox("list-stale");
        let registry_path = dir.join("registry.json");

        let alive = dir.join("alive");
        std::fs::create_dir_all(&alive).unwrap();
        write_index_meta(&alive);
        std::fs::write(alive.join(".codeexplorer/graph.bin"), b"{}").unwrap();

        let dead = dir.join("dead");
        std::fs::create_dir_all(&dead).unwrap();

        write_registry(&registry_path, &[entry_for(&alive), entry_for(&dead)]);
        let mut backend = LocalBackend::with_registry_path(registry_path);
        backend.init().unwrap();

        let listed = backend.call_tool("list_repos", &json!({})).await.unwrap();
        let text = listed["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("alive"), "{text}");
        assert!(!text.contains("\"name\": \"dead\""), "{text}");
        assert_eq!(listed["_meta"]["counts"]["listed"], 1);
        assert_eq!(listed["_meta"]["counts"]["staleEntriesHidden"], 1);
        assert!(listed["_meta"]["note"]
            .as_str()
            .unwrap()
            .contains("code-explorer analyze"));

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Deleting an index mid-session must be reflected on the next call, with
    /// no restart.
    #[tokio::test]
    async fn test_deleting_an_index_removes_it_from_the_list_without_a_restart() {
        let dir = sandbox("list-delete");
        let registry_path = dir.join("registry.json");
        let repo = dir.join("ephemeral");
        std::fs::create_dir_all(&repo).unwrap();
        write_index_meta(&repo);
        std::fs::write(repo.join(".codeexplorer/graph.bin"), b"{}").unwrap();
        write_registry(&registry_path, &[entry_for(&repo)]);

        let mut backend = LocalBackend::with_registry_path(registry_path);
        backend.init().unwrap();
        let before = backend.call_tool("list_repos", &json!({})).await.unwrap();
        assert_eq!(before["_meta"]["counts"]["listed"], 1);

        std::fs::remove_dir_all(repo.join(".codeexplorer")).unwrap();

        let after = backend.call_tool("list_repos", &json!({})).await.unwrap();
        assert_eq!(after["_meta"]["counts"]["listed"], 0);
        assert_eq!(after["_meta"]["counts"]["staleEntriesHidden"], 1);

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Light load: 50 sequential `context` calls must keep answering and must
    /// not accumulate cached snapshots, indexes or FTS structures. The cache
    /// sizes and the `Arc` strong counts are the deterministic proxy for a
    /// leak — wall-clock memory is not assertable in a unit test.
    #[tokio::test]
    async fn test_fifty_sequential_context_calls_do_not_accumulate_state() {
        let dir = sandbox("load");
        let repo = dir.join("loaded");
        let storage = repo.join(".codeexplorer");
        std::fs::create_dir_all(&storage).unwrap();

        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node(
            "Function:src/a.rs:hot_symbol",
            NodeLabel::Function,
            "hot_symbol",
            "src/a.rs",
        ));
        graph.add_node(test_node(
            "Function:src/b.rs:caller",
            NodeLabel::Function,
            "caller",
            "src/b.rs",
        ));
        graph.add_relationship(test_rel(
            "r_call",
            "Function:src/b.rs:caller",
            "Function:src/a.rs:hot_symbol",
            RelationshipType::Calls,
        ));
        code_explorer_db::snapshot::save_snapshot(&graph, &storage.join("graph.bin")).unwrap();

        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "loaded".to_string(),
            path: repo.display().to_string(),
            storage_path: storage.display().to_string(),
            indexed_at: "2026-09-08T00:00:00Z".to_string(),
            last_commit: "test".to_string(),
            stats: None,
        });

        let mut strong_after_first = None;
        for round in 0..50 {
            let result = backend
                .call_tool("context", &json!({"repo": "loaded", "name": "hot_symbol"}))
                .await
                .unwrap_or_else(|e| panic!("round {round} failed: {e}"));
            let text = serde_json::to_string(&result).unwrap();
            assert!(text.contains("hot_symbol"), "round {round}: {text}");

            // One repository, one snapshot: nothing may accumulate per call.
            assert_eq!(backend.snapshot_cache.len(), 1, "round {round}");
            assert!(backend.indexes_cache.len() <= 1, "round {round}");
            assert!(backend.fts_cache.len() <= 1, "round {round}");

            let snap_path = storage.join("graph.bin");
            let strong = Arc::strong_count(backend.snapshot_cache.get(&snap_path).unwrap());
            match strong_after_first {
                None => strong_after_first = Some(strong),
                Some(expected) => assert_eq!(
                    strong, expected,
                    "round {round}: a reference to the cached snapshot was retained"
                ),
            }
        }

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn context_signatures_and_opt_in_source_use_indexed_declarations() {
        let repo = tempfile::tempdir().unwrap();
        let fixtures = [
            (
                "lib.rs",
                "identity_rs",
                "pub fn identity_rs<T>(value: T) -> T\nwhere T: Copy",
                "pub fn identity_rs<T>(value: T) -> T\nwhere T: Copy { value }\n",
            ),
            (
                "app.ts",
                "Label.format_ts",
                "format_ts(value: { name: string }): string",
                "class Label { format_ts(value: { name: string }): string { return value.name; } } \
                 class Other { format_ts(): string { return 'other'; } }\n",
            ),
            (
                "app.py",
                "Service.format_py",
                "async def format_py(value: str = 'a:b') -> str:",
                "class Service:\n    @staticmethod\n    async def format_py(value: str = 'a:b') -> str:\n        return value.upper()\n",
            ),
            (
                "app.js",
                "format_js",
                "export function format_js(value)",
                "export function format_js(value) { return value.toUpperCase(); }\n",
            ),
        ];
        let files = fixtures.map(|(path, _, _, source)| (path, source));
        let graph = context_fixture(repo.path(), &files);
        let mut backend = context_backend(repo.path(), &graph);

        for (_, name, signature, _) in fixtures {
            let result = backend
                .call_tool("context", &json!({"name": name}))
                .await
                .unwrap();
            let rows = context_rows(&result);
            let node = &rows[0]["n"];
            assert_eq!(node["signature"], signature, "{name}");
            assert!(node.get("source").is_none(), "{name}");
            assert!(node.get("source_truncated").is_none(), "{name}");

            let result = backend
                .call_tool("context", &json!({"name": name, "include_source": true}))
                .await
                .unwrap();
            let rows = context_rows(&result);
            let node = &rows[0]["n"];
            assert_eq!(node["signature"], signature, "{name}");
            let source = node["source"].as_str().unwrap();
            assert!(source.contains(signature), "{name}: {source}");
            assert!(!source.ends_with(signature), "{name}: {source}");
            assert!(!source.contains("class Other"), "{name}: {source}");
            assert_eq!(node["source_truncated"], false, "{name}");
        }
    }

    #[tokio::test]
    async fn context_caps_source_by_lines_and_utf8_bytes_and_handles_stale_source() {
        let repo = tempfile::tempdir().unwrap();
        let line_source = format!("def many_lines():\n{}", "    pass\n".repeat(125));
        let byte_source = format!("def many_bytes():\n    return 'x{}'\n", "é".repeat(3000));
        let graph = context_fixture(
            repo.path(),
            &[
                ("many_lines.py", &line_source),
                ("many_bytes.py", &byte_source),
            ],
        );
        let mut backend = context_backend(repo.path(), &graph);

        for (name, source) in [("many_lines", &line_source), ("many_bytes", &byte_source)] {
            let result = backend
                .call_tool("context", &json!({"name": name, "include_source": true}))
                .await
                .unwrap();
            let rows = context_rows(&result);
            let node = &rows[0]["n"];
            assert_eq!(node["signature"], format!("def {name}():"));
            assert_eq!(node["source_truncated"], true);
            let excerpt = node["source"].as_str().unwrap();
            assert!(source.starts_with(excerpt));
            assert!(excerpt.lines().count() <= 120 && excerpt.len() <= 4096);
            if name == "many_lines" {
                assert_eq!(excerpt.lines().count(), 120);
            } else {
                assert_eq!(excerpt.len(), 4095);
            }
        }

        std::fs::write(
            repo.path().join("many_bytes.py"),
            "def different():\n    pass\n",
        )
        .unwrap();
        let result = backend
            .call_tool(
                "context",
                &json!({"name": "many_bytes", "include_source": true}),
            )
            .await
            .unwrap();
        let rows = context_rows(&result);
        assert_eq!(rows[0]["n"]["signature"], "many_bytes");
        assert!(rows[0]["n"].get("source").is_none());
    }

    #[tokio::test]
    async fn context_caps_crlf_source_without_a_lone_carriage_return() {
        let repo = tempfile::tempdir().unwrap();
        let source = format!("def crlf_limit():\r\n{}", "    pass\r\n".repeat(120));
        let graph = context_fixture(repo.path(), &[("crlf.py", &source)]);
        let mut backend = context_backend(repo.path(), &graph);
        let reply = backend
            .call_tool(
                "context",
                &json!({"name": "crlf_limit", "include_source": true}),
            )
            .await
            .unwrap();
        let rows = context_rows(&reply);
        let node = &rows[0]["n"];
        let excerpt = node["source"].as_str().unwrap();
        assert_eq!(node["source_truncated"], true);
        assert_eq!(excerpt.lines().count(), 120);
        assert!(source.starts_with(excerpt));
        assert!(
            excerpt.ends_with("    pass"),
            "last line: {:?}",
            excerpt.rsplit('\n').next()
        );
    }

    #[tokio::test]
    async fn context_rejects_a_non_boolean_include_source_argument() {
        let repo = tempfile::tempdir().unwrap();
        let graph = context_fixture(repo.path(), &[("app.py", "def target():\n    pass\n")]);
        let mut backend = context_backend(repo.path(), &graph);
        for invalid in [json!("true"), Value::Null, json!(1), json!([]), json!({})] {
            let result = backend
                .call_tool(
                    "context",
                    &json!({"name":"target", "include_source": invalid}),
                )
                .await;
            let error = result.expect_err("include_source must be a boolean");
            assert_eq!(error.error_code(), -32602, "{error}");
            assert!(error.to_string().contains("include_source"), "{error}");
        }
    }

    #[tokio::test]
    async fn context_explains_unavailability_only_when_source_is_requested() {
        let repo = tempfile::tempdir().unwrap();
        let graph = context_fixture(repo.path(), &[("app.py", "def target():\n    pass\n")]);
        let mut backend = context_backend(repo.path(), &graph);
        std::fs::remove_file(repo.path().join("app.py")).unwrap();
        for include_source in [false, true] {
            let reply = backend
                .call_tool(
                    "context",
                    &json!({"name": "target", "include_source": include_source}),
                )
                .await
                .unwrap();
            let rows = context_rows(&reply);
            let node = &rows[0]["n"];
            assert!(node.get("source").is_none(), "{node}");
            assert!(node.get("source_truncated").is_none(), "{node}");
            assert_eq!(
                node["source_unavailable"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty()),
                include_source,
                "{node}"
            );
        }
    }

    #[tokio::test]
    async fn context_keeps_legacy_signatures_but_requires_verified_excerpts() {
        let repo = tempfile::tempdir().unwrap();
        let mut graph = context_fixture(repo.path(), &[("app.py", "def target():\n    pass\n")]);
        graph
            .get_node_mut("File:app.py")
            .unwrap()
            .properties
            .indexed_source_hash = None;
        let mut backend = context_backend(repo.path(), &graph);

        let reply = backend
            .call_tool(
                "context",
                &json!({"name": "target", "include_source": true}),
            )
            .await
            .unwrap();
        let rows = context_rows(&reply);
        let node = &rows[0]["n"];
        assert_eq!(node["signature"], "def target():");
        assert!(node.get("source").is_none(), "{node}");
        assert!(
            node["source_unavailable"]
                .as_str()
                .unwrap()
                .contains("analyze --force"),
            "{node}"
        );
    }

    #[tokio::test]
    async fn context_refuses_source_for_merged_python_methods() {
        let repo = tempfile::tempdir().unwrap();
        let graph = context_fixture(repo.path(), &[(
            "model.py",
            "class Alpha:\n    def dup_method(self, a):\n        return a\n\nclass Beta:\n    def dup_method(self, b):\n        return b\n",
        )]);
        let mut backend = context_backend(repo.path(), &graph);

        for name in ["Alpha.dup_method", "Beta.dup_method"] {
            let reply = backend
                .call_tool("context", &json!({"name": name, "include_source": true}))
                .await
                .unwrap();
            let rows = context_rows(&reply);
            let node = &rows[0]["n"];
            assert!(node.get("source").is_none(), "{name}: {node}");
            assert_eq!(node["signature"], "dup_method", "{node}");
            assert!(
                node["source_unavailable"]
                    .as_str()
                    .unwrap()
                    .contains("Several Python classes"),
                "{node}"
            );
        }
    }

    /// Names shown by `query` for Terraform, Scala objects, SQL schemas and
    /// shell functions contain a dot; `context` and `impact` must accept them.
    #[tokio::test]
    async fn context_and_impact_accept_dotted_names_shown_by_query() {
        let repo = tempfile::tempdir().unwrap();
        for dir in ["modules/networking", "aws", "src", "db", "scripts"] {
            std::fs::create_dir_all(repo.path().join(dir)).unwrap();
        }
        let graph = context_fixture(
            repo.path(),
            &[
                (
                    "modules/networking/main.tf",
                    "resource \"aws_vpc\" \"main\" {\n  cidr_block = var.vpc_cidr\n}\n",
                ),
                (
                    "modules/networking/outputs.tf",
                    "output \"network_vpc_id\" {\n  value = aws_vpc.main.id\n}\n",
                ),
                (
                    "modules/networking/variables.tf",
                    "variable \"vpc_cidr\" {\n  type = string\n}\n",
                ),
                (
                    "aws/main.tf",
                    "module \"vpc\" {\n  source = \"../modules/networking\"\n}\n\nlocals {\n  tags = { team = \"infra\" }\n}\n",
                ),
                (
                    "aws/outputs.tf",
                    "output \"vpc_id\" {\n  value = module.vpc.vpc_id\n}\n",
                ),
                (
                    "src/Jobs.scala",
                    "object Jobs {\n  def run(): Unit = ()\n}\n",
                ),
                (
                    "db/schema.sql",
                    "CREATE FUNCTION audit.trace() RETURNS integer AS $$\nBEGIN\n  RETURN 1;\nEND;\n$$ LANGUAGE plpgsql;\n",
                ),
                ("scripts/deploy.sh", "deploy.prod() {\n  echo deploying\n}\n"),
                (
                    "scripts/release.sh",
                    "deploy-prod() {\n  echo prod\n}\n\nrelease() {\n  deploy-prod\n  deploy.prod\n}\n",
                ),
            ],
        );
        let mut backend = context_backend(repo.path(), &graph);

        for (input, id, source) in [
            (
                "aws_vpc.main",
                "CodeElement:modules/networking/main.tf:aws_vpc.main",
                "resource \"aws_vpc\" \"main\" {",
            ),
            (
                "modules/networking/main.tf:aws_vpc.main",
                "CodeElement:modules/networking/main.tf:aws_vpc.main",
                "resource \"aws_vpc\" \"main\" {",
            ),
            (
                "var.vpc_cidr",
                "Variable:modules/networking/variables.tf:var.vpc_cidr",
                "variable \"vpc_cidr\" {",
            ),
            (
                "module.vpc",
                "Module:aws/main.tf:module.vpc",
                "module \"vpc\" {",
            ),
            (
                "output.vpc_id",
                "Variable:aws/outputs.tf:output.vpc_id",
                "output \"vpc_id\" {",
            ),
            (
                "local.tags",
                "Variable:aws/main.tf:local.tags",
                "tags = { team = \"infra\" }",
            ),
            (
                "Jobs.run",
                "Method:src/Jobs.scala:Jobs.run",
                "def run(): Unit = ()",
            ),
            (
                "audit.trace",
                "Function:db/schema.sql:audit.trace",
                "CREATE FUNCTION audit.trace()",
            ),
            (
                "deploy.prod",
                "Function:scripts/deploy.sh:deploy.prod",
                "deploy.prod() {",
            ),
        ] {
            let reply = backend
                .call_tool("context", &json!({"name": input, "include_source": true}))
                .await
                .unwrap();
            let text = reply["content"][0]["text"].as_str().unwrap();
            assert!(!text.contains("not found"), "context {input}: {text}");
            let rows = context_rows(&reply);
            let node = &rows[0]["n"];
            assert_eq!(node["id"], id, "context {input}: {node}");
            let excerpt = node["source"].as_str().unwrap_or_default();
            assert!(excerpt.contains(source), "context {input}: {node}");

            let impact = backend
                .call_tool("impact", &json!({"target": input, "direction": "both"}))
                .await;
            let impact = impact.unwrap_or_else(|error| panic!("impact {input}: {error}"));
            let text = impact["content"][0]["text"].as_str().unwrap();
            assert!(!text.contains("not found"), "impact {input}: {text}");
        }

        let reply = backend
            .call_tool("context", &json!({"name": "aws/main.tf:aws_vpc.main"}))
            .await
            .unwrap();
        let text = reply["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("not found"), "{text}");

        // `for_repo` serves a scoped backend without `rename`; register the
        // same index in an unscoped one. A whole-word rename of a Terraform
        // address or a dotted file name would rewrite `aws_vpc.main.id` into
        // `vpc2.id`: refuse it. Shell function names keep their rename.
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "dotted".into(),
            path: repo.path().to_string_lossy().into(),
            storage_path: repo.path().join(".codeexplorer").to_string_lossy().into(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        for target in [
            "aws_vpc.main",
            "CodeElement:modules/networking/main.tf:aws_vpc.main",
            "variables.tf",
        ] {
            let result = backend
                .call_tool(
                    "rename",
                    &json!({"repo": "dotted", "target": target, "new_name": "vpc2"}),
                )
                .await;
            let error = result.expect_err(target);
            assert_eq!(error.slug(), "INVALID_ARGUMENTS", "{target}: {error}");
            assert!(
                error.to_string().contains("whole-word replacement cannot"),
                "{target}: {error}"
            );
        }
        for (target, name, definition) in [
            ("deploy.prod", "deploy.prod", "deploy.prod() {"),
            (
                "Function:scripts/deploy.sh:deploy.prod",
                "deploy.prod",
                "deploy.prod() {",
            ),
            ("deploy-prod", "deploy-prod", "deploy-prod() {"),
        ] {
            let reply = backend
                .call_tool(
                    "rename",
                    &json!({"repo": "dotted", "target": target, "new_name": "ship"}),
                )
                .await
                .unwrap_or_else(|error| panic!("rename {target}: {error}"));
            let text = reply["content"][0]["text"].as_str().unwrap();
            let preview: Value = serde_json::from_str(text).unwrap();
            assert_eq!(preview["status"], "success", "rename {target}: {text}");
            let edits: Vec<&Value> = preview["graph_edits"]
                .as_array()
                .unwrap()
                .iter()
                .chain(preview["text_search_edits"].as_array().unwrap())
                .collect();
            assert!(
                edits
                    .iter()
                    .any(|edit| edit["snippet"].as_str() == Some(definition)),
                "rename {target}: {text}"
            );
            assert!(
                edits.iter().any(|edit| {
                    edit["file"] == "scripts/release.sh" && edit["snippet"].as_str() == Some(name)
                }),
                "rename {target}: {text}"
            );
            assert!(
                edits.iter().all(|edit| edit["old_text"] == name),
                "rename {target}: {text}"
            );
        }
    }

    #[tokio::test]
    async fn context_totals_count_distinct_filtered_edges_before_limiting_each_direction() {
        let repo = tempfile::tempdir().unwrap();
        let mut graph = KnowledgeGraph::new();
        let hub = "Function:hub.rs:hub";
        graph.add_node(test_node(hub, NodeLabel::Function, "hub", "hub.rs"));
        for index in 0..MAX_EDGES_PER_DIRECTION + 2 {
            let path = if index == MAX_EDGES_PER_DIRECTION + 1 {
                "tests/peer.rs"
            } else {
                "peer.rs"
            };
            let name = format!("peer{index}");
            let id = format!("Function:{path}:{name}");
            graph.add_node(test_node(&id, NodeLabel::Function, &name, path));
            graph.add_relationship(test_rel(
                &format!("out{index}"),
                hub,
                &id,
                RelationshipType::Calls,
            ));
            if index != MAX_EDGES_PER_DIRECTION {
                graph.add_relationship(test_rel(
                    &format!("in{index}"),
                    &id,
                    hub,
                    RelationshipType::Calls,
                ));
            }
        }
        graph.add_relationship(test_rel(
            "duplicate-out",
            hub,
            "Function:peer.rs:peer0",
            RelationshipType::Calls,
        ));
        graph.add_relationship(test_rel(
            "duplicate-in",
            "Function:peer.rs:peer0",
            hub,
            RelationshipType::Calls,
        ));
        let mut backend = context_backend(repo.path(), &graph);

        for exclude_tests in [false, true] {
            let result = backend
                .call_tool(
                    "context",
                    &json!({"name": "hub", "exclude_tests": exclude_tests}),
                )
                .await
                .unwrap();
            let rows = context_rows(&result);
            let row = &rows[0];
            let excluded = usize::from(exclude_tests);
            assert_eq!(
                row["outgoing_total"],
                MAX_EDGES_PER_DIRECTION + 2 - excluded
            );
            assert_eq!(
                row["incoming_total"],
                MAX_EDGES_PER_DIRECTION + 1 - excluded
            );
            assert_eq!(row["outgoing_truncated"], true);
            assert_eq!(row["incoming_truncated"], !exclude_tests);
            for direction in ["outgoing", "incoming"] {
                assert_eq!(
                    row[direction].as_array().unwrap().len(),
                    MAX_EDGES_PER_DIRECTION
                );
            }
        }
    }

    fn context_rows(result: &Value) -> Value {
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    fn context_fixture(repo: &std::path::Path, files: &[(&str, &str)]) -> KnowledgeGraph {
        use code_explorer_core::config::languages::SupportedLanguage;
        use code_explorer_ingest::phases::{parsing, structure};

        let files: Vec<_> = files
            .iter()
            .map(|&(path, source)| {
                std::fs::write(repo.join(path), source).unwrap();
                structure::FileEntry {
                    path: path.into(),
                    content: source.into(),
                    size: source.len(),
                    language: SupportedLanguage::from_filename(path),
                }
            })
            .collect();
        let mut graph = KnowledgeGraph::new();
        structure::create_structure_nodes(&mut graph, &files);
        parsing::parse_files(&mut graph, &files, None).unwrap();
        graph
    }

    fn context_backend(repo: &std::path::Path, graph: &KnowledgeGraph) -> LocalBackend {
        let storage = repo.join(".codeexplorer");
        code_explorer_db::snapshot::save_snapshot(graph, &storage.join("graph.bin")).unwrap();
        repo_manager::save_meta(
            &storage,
            &repo_manager::RepoMeta {
                repo_path: repo.display().to_string(),
                last_commit: "fixture".into(),
                indexed_at: "2026-12-02T00:00:00Z".into(),
                stats: None,
                schema_version: None,
            },
        )
        .unwrap();
        LocalBackend::for_repo(repo).unwrap()
    }

    #[test]
    fn first_hour_default_repo_priorities_and_scope() {
        let dir = sandbox("default-repo");
        let project = dir.join("project");
        std::fs::create_dir_all(project.join("subdir")).unwrap();
        write_index_meta(&project);
        std::fs::write(project.join(".codeexplorer/graph.bin"), b"{}").unwrap();
        let other = entry_for(&dir.join("other"));
        let third = entry_for(&dir.join("third"));
        let mut backend = LocalBackend::with_registry_path(dir.join("registry.json"));
        backend.registry = vec![entry_for(&project), other.clone(), third.clone()];
        // Simulate a captured launch cwd without changing the process cwd.
        backend.current_dir = Some(project.join("subdir"));
        assert_eq!(
            std::path::Path::new(&backend.resolve_repo(None).unwrap().path)
                .canonicalize()
                .unwrap(),
            project.canonicalize().unwrap()
        );
        backend = backend.with_default_repo("other".into());
        assert_eq!(backend.resolve_repo(None).unwrap().path, other.path);
        assert_eq!(
            backend.resolve_repo(Some("third")).unwrap().path,
            third.path
        );
        backend.default_repo = None;
        // The temporary directory may itself be inside an indexed checkout.
        // Disable cwd selection when testing ambiguous registry fallback.
        backend.current_dir = None;
        assert!(backend.resolve_repo(None).is_err());
        backend.registry = vec![other.clone()];
        assert_eq!(backend.resolve_repo(None).unwrap().path, other.path);
        // Web chat keeps its existing single-repository boundary.
        backend.scoped = true;
        backend.current_dir = Some(project);
        backend.default_repo = Some(third.path);
        assert_eq!(backend.resolve_repo(None).unwrap().path, other.path);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_resolve_repo_empty() {
        let backend = LocalBackend::new();
        let result = backend.resolve_repo(None);
        assert!(result.is_err());
    }

    #[test]
    fn test_git_history_required_error_is_user_facing() {
        let message = git_history_required_error("hotspots").to_string();

        assert!(message.contains("Git analytics require"));
        assert!(!message.contains("fatal:"));
    }

    #[test]
    fn test_resolve_repo_not_found() {
        let backend = LocalBackend::new();
        let result = backend.resolve_repo(Some("nonexistent"));
        assert!(result.is_err());
    }

    #[test]
    fn test_resolve_repo_by_public_id() {
        let mut backend = LocalBackend::new();
        let entry = RegistryEntry {
            name: "code-explorer".to_string(),
            path: "D:/Repos/code-explorer".to_string(),
            storage_path: "D:/Repos/code-explorer/.codeexplorer".to_string(),
            indexed_at: "2026-05-06T05:00:00Z".to_string(),
            last_commit: "unknown".to_string(),
            stats: None,
        };
        let id = registry_entry_id(&entry);
        backend.registry.push(entry);

        let resolved = backend.resolve_repo(Some(&id)).unwrap();

        assert_eq!(resolved.name, "code-explorer");
        assert_eq!(resolved.path, "D:/Repos/code-explorer");
    }

    #[test]
    fn test_resolve_repo_accepts_windows_verbatim_path_equivalent() {
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "sample-repo".to_string(),
            path: r"\\?\C:\repos\sample-repo".to_string(),
            storage_path: r"\\?\C:\repos\sample-repo\.codeexplorer".to_string(),
            indexed_at: "2024-01-01".to_string(),
            last_commit: "abc123".to_string(),
            stats: None,
        });

        let resolved = backend.resolve_repo(Some(r"C:\repos\sample-repo")).unwrap();

        assert_eq!(resolved.name, "sample-repo");
    }

    #[tokio::test]
    async fn test_unknown_tool() {
        let mut backend = LocalBackend::new();
        let result = backend.call_tool("nonexistent", &json!({})).await;
        assert!(matches!(result, Err(McpError::UnknownTool(_))));
    }

    #[tokio::test]
    async fn test_impact_both_traverses_membership_edges_like_cli() {
        let repo_dir = std::env::temp_dir().join(format!(
            "code-explorer-mcp-impact-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let storage_dir = repo_dir.join(".codeexplorer");

        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node(
            "Function:src/caller.ts:start",
            NodeLabel::Function,
            "start",
            "src/caller.ts",
        ));
        graph.add_node(test_node(
            "Class:src/agent.ts:Agent",
            NodeLabel::Class,
            "Agent",
            "src/agent.ts",
        ));
        graph.add_node(test_node(
            "Method:src/agent.ts:executePlan",
            NodeLabel::Method,
            "executePlan",
            "src/agent.ts",
        ));
        graph.add_node(test_node(
            "Class:src/planner.ts:Planner",
            NodeLabel::Class,
            "Planner",
            "src/planner.ts",
        ));
        graph.add_node(test_node(
            "Method:src/planner.ts:createPlan",
            NodeLabel::Method,
            "createPlan",
            "src/planner.ts",
        ));
        graph.add_relationship(test_rel(
            "r_agent_method",
            "Class:src/agent.ts:Agent",
            "Method:src/agent.ts:executePlan",
            RelationshipType::HasMethod,
        ));
        graph.add_relationship(test_rel(
            "r_caller_agent",
            "Function:src/caller.ts:start",
            "Class:src/agent.ts:Agent",
            RelationshipType::Calls,
        ));
        graph.add_relationship(test_rel(
            "r_method_planner",
            "Method:src/agent.ts:executePlan",
            "Class:src/planner.ts:Planner",
            RelationshipType::Calls,
        ));
        graph.add_relationship(test_rel(
            "r_planner_method",
            "Class:src/planner.ts:Planner",
            "Method:src/planner.ts:createPlan",
            RelationshipType::HasMethod,
        ));

        code_explorer_db::snapshot::save_snapshot(&graph, &storage_dir.join("graph.bin")).unwrap();

        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "test-impact".to_string(),
            path: repo_dir.to_string_lossy().to_string(),
            storage_path: storage_dir.to_string_lossy().to_string(),
            indexed_at: "2026-06-19T00:00:00Z".to_string(),
            last_commit: "test".to_string(),
            stats: None,
        });

        let result = backend
            .call_tool(
                "impact",
                &json!({
                    "repo": "test-impact",
                    "target": "executePlan",
                    "direction": "both",
                    "expand_owners": true,
                    "max_depth": 5
                }),
            )
            .await
            .unwrap();

        let text = result["content"][0]["text"].as_str().unwrap();
        let rows: Value = serde_json::from_str(text).unwrap();
        let callers = rows[0]["callers"].as_array().unwrap();
        let callees = rows[1]["callees"].as_array().unwrap();

        assert!(callers.iter().any(|n| n["name"] == "Agent"));
        assert!(callers.iter().any(|n| n["name"] == "start"));
        assert!(callees.iter().any(|n| n["name"] == "Planner"));
        assert!(callees.iter().any(|n| n["name"] == "createPlan"));
        assert_eq!(result["_meta"]["counts"]["upstream"], 2);
        assert_eq!(result["_meta"]["counts"]["downstream"], 2);
        assert_eq!(result["_meta"]["counts"]["total"], 4);
        let narrow = backend.call_tool("impact", &json!({
            "repo": "test-impact", "target": "executePlan", "direction": "both", "expand_owners": false
        })).await.unwrap();
        assert_eq!(narrow["_meta"]["counts"]["upstream"], 0);
        assert_eq!(narrow["_meta"]["counts"]["downstream"], 2);
        assert_eq!(narrow["_meta"]["expandOwners"], false);

        std::fs::remove_dir_all(repo_dir).unwrap();
    }

    /// Prose repositories: a Markdown heading must be reachable through the
    /// MCP surface, not only through the CLI.
    #[tokio::test]
    async fn test_search_code_and_context_reach_document_headings() {
        let repo_dir = std::env::temp_dir().join(format!(
            "code-explorer-mcp-prose-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let storage_dir = repo_dir.join(".codeexplorer");
        std::fs::create_dir_all(&storage_dir).unwrap();
        std::fs::create_dir_all(repo_dir.join("chapters")).unwrap();
        std::fs::write(
            repo_dir.join("chapters/one.md"),
            "# Wandering albatross\n\nbody\n",
        )
        .unwrap();

        let mut graph = KnowledgeGraph::new();
        graph.add_node(test_node(
            "File:chapters/one.md",
            NodeLabel::File,
            "one.md",
            "chapters/one.md",
        ));
        graph.add_node(test_node(
            "Section:chapters/one.md#Wandering albatross",
            NodeLabel::Section,
            "Wandering albatross",
            "chapters/one.md",
        ));
        graph.add_relationship(test_rel(
            "defines_one",
            "File:chapters/one.md",
            "Section:chapters/one.md#Wandering albatross",
            RelationshipType::Defines,
        ));
        code_explorer_db::snapshot::save_snapshot(&graph, &storage_dir.join("graph.bin")).unwrap();

        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "prose-repo".to_string(),
            path: repo_dir.to_string_lossy().to_string(),
            storage_path: storage_dir.to_string_lossy().to_string(),
            indexed_at: "2026-09-08T00:00:00Z".to_string(),
            last_commit: "test".to_string(),
            stats: None,
        });

        let search = backend
            .call_tool(
                "search_code",
                &json!({"repo": "prose-repo", "query": "albatross"}),
            )
            .await
            .unwrap();
        let text = serde_json::to_string(&search).unwrap();
        assert!(text.contains("Wandering albatross"), "{text}");

        let context = backend
            .call_tool(
                "context",
                &json!({"repo": "prose-repo", "name": "Wandering albatross"}),
            )
            .await
            .unwrap();
        let text = serde_json::to_string(&context).unwrap();
        assert!(text.contains("chapters/one.md"), "{text}");

        std::fs::remove_dir_all(repo_dir).unwrap();
    }

    #[test]
    fn test_read_code_snippet_clamps_start_after_file_end() {
        let repo_dir = std::env::temp_dir().join(format!(
            "code-explorer-read-snippet-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(repo_dir.join("src")).unwrap();
        std::fs::write(
            repo_dir.join("src").join("sample.rs"),
            "alpha\nbeta\ngamma\n",
        )
        .unwrap();

        let snippet = LocalBackend::read_code_snippet(&repo_dir, "src/sample.rs", Some(20), None);

        assert_eq!(snippet.as_deref(), Some(""));
        std::fs::remove_dir_all(repo_dir).unwrap();
    }

    #[tokio::test]
    async fn test_cypher_write_rejected() {
        let mut backend = LocalBackend::new();
        // Initialize with a dummy entry so resolve_repo works
        backend.registry.push(RegistryEntry {
            name: "test".to_string(),
            path: "/tmp/test".to_string(),
            storage_path: "/tmp/test/.codeexplorer".to_string(),
            indexed_at: "2024-01-01".to_string(),
            last_commit: "abc123".to_string(),
            stats: None,
        });

        let result = backend
            .call_tool("cypher", &json!({"query": "CREATE (n:File {id: '1'})"}))
            .await;
        assert!(matches!(result, Err(McpError::WriteQueryRejected)));
    }

    #[test]
    fn test_parse_diff_hunks_single_file() {
        let diff = "\
diff --git a/src/foo.ts b/src/foo.ts
index 1111111..2222222 100644
--- a/src/foo.ts
+++ b/src/foo.ts
@@ -10,3 +10,5 @@
@@ -40,0 +42,1 @@
";
        let parsed = parse_diff_hunks(diff);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "src/foo.ts");
        assert_eq!(parsed[0].1, vec![(10, 14), (42, 42)]);
    }

    #[test]
    fn test_parse_diff_hunks_pure_deletion_skipped() {
        // A hunk with +count=0 is a pure deletion and has no new-side lines
        // to attribute. Parser must skip it instead of emitting (line, line-1).
        let diff = "\
+++ b/a.rs
@@ -5,3 +5,0 @@
";
        let parsed = parse_diff_hunks(diff);
        assert!(
            parsed.is_empty(),
            "pure-deletion hunk should not produce a range"
        );
    }

    #[test]
    fn test_parse_diff_hunks_multiple_files() {
        let diff = "\
+++ b/a.ts
@@ -1 +1,2 @@
+++ b/b.ts
@@ -5,2 +5,3 @@
@@ -20 +21 @@
";
        let parsed = parse_diff_hunks(diff);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "a.ts");
        assert_eq!(parsed[0].1, vec![(1, 2)]);
        assert_eq!(parsed[1].0, "b.ts");
        assert_eq!(parsed[1].1, vec![(5, 7), (21, 21)]);
    }

    #[test]
    fn test_classify_risk_levels() {
        assert_eq!(classify_risk(0, 0, 0), "none");
        assert_eq!(classify_risk(1, 0, 0), "low");
        assert_eq!(classify_risk(3, 0, 0), "medium");
        assert_eq!(classify_risk(1, 6, 0), "medium");
        assert_eq!(classify_risk(0, 0, 1), "medium");
        assert_eq!(classify_risk(0, 0, 2), "high");
        assert_eq!(classify_risk(0, 20, 0), "high");
    }

    #[test]
    fn test_ranges_overlap() {
        assert!(ranges_overlap(10, 20, 15, 25));
        assert!(ranges_overlap(10, 20, 5, 15));
        assert!(ranges_overlap(10, 20, 10, 10));
        assert!(ranges_overlap(10, 20, 20, 20));
        assert!(!ranges_overlap(10, 20, 21, 30));
        assert!(!ranges_overlap(10, 20, 0, 9));
    }

    #[test]
    fn test_truncate_snippet() {
        assert_eq!(truncate_snippet("  hello  ", 10), "hello");
        assert_eq!(truncate_snippet("abcdef", 3), "abc…");
    }
    #[tokio::test]
    async fn rename_rejects_code_injection_before_resolving_repo() {
        let mut backend = LocalBackend::new();
        for name in [
            "Bar();\nmalicious()",
            "Bar;evil",
            "../Bar",
            " Bar",
            "Bar ",
            "",
            "Bar/*x*/",
            "123Bar",
        ] {
            let err = backend
                .tool_rename(&json!({"target":"Foo", "new_name":name, "dry_run":false}))
                .await
                .unwrap_err();
            assert!(
                matches!(err, McpError::InvalidArguments { .. }),
                "{name:?}: {err}"
            );
        }
    }

    #[tokio::test]
    async fn read_file_outside_repo_gives_actionable_argument_error() {
        let repo = tempfile::tempdir().unwrap();
        let mut backend = LocalBackend::new();
        backend.registry.push(RegistryEntry {
            name: "sample".into(),
            path: repo.path().to_string_lossy().into(),
            storage_path: repo.path().join(".codeexplorer").to_string_lossy().into(),
            indexed_at: String::new(),
            last_commit: String::new(),
            stats: None,
        });
        let error = backend
            .tool_read_file(&json!({"repo":"sample", "path":"../outside"}))
            .await
            .unwrap_err();
        assert!(matches!(error, McpError::InvalidArguments { .. }));
        assert!(error
            .to_string()
            .contains("outside the selected repository"));
        assert!(!error.hint().starts_with("Retry"));
    }

    #[test]
    fn read_file_keeps_secret_files_out_of_model_evidence() {
        let repo = std::env::temp_dir().join(format!(
            "ce-sensitive-read-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join(".env"), "SECRET=hunter2").unwrap();
        std::fs::write(repo.join("control.rs"), "fn control() {}").unwrap();
        assert!(LocalBackend::read_code_snippet(&repo, ".env", None, None).is_none());
        assert!(
            LocalBackend::read_code_snippet(&repo, "control.rs", None, None)
                .unwrap()
                .contains("control")
        );
        std::fs::remove_dir_all(repo).unwrap();
    }
}
