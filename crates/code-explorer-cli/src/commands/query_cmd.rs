//! The `query` command: search the knowledge graph via the in-memory snapshot.

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};

use code_explorer_core::graph::types::{GraphNode, NodeLabel, RelationshipType};
use code_explorer_core::graph::KnowledgeGraph;
use code_explorer_core::storage::repo_manager::IndexStorage;
use code_explorer_core::symbol::selection::find_symbols;
use code_explorer_db::inmemory::fts::{is_exact_name, FtsIndex, FtsResult};
use code_explorer_search::bm25::BM25SearchResult;
use code_explorer_search::fusion;
use code_explorer_search::reranker::{Candidate, LlmReranker, Reranker};

/// When `--rerank` is active, we pull a larger BM25 top-K to give the LLM a
/// broader pool to reorder, then truncate to `limit` after reranking.
const RERANK_CANDIDATE_POOL: usize = 20;

pub struct QueryOptions<'a> {
    pub limit: usize,
    pub file_type: Option<&'a str>,
    pub page: usize,
    pub offset: Option<usize>,
    pub compact: bool,
    pub include_third_party: bool,
    pub rerank: bool,
    pub hybrid_mode: bool,
}

pub async fn run(
    query: &str,
    repo: Option<&str>,
    index_storage: &IndexStorage,
    options: QueryOptions<'_>,
) -> anyhow::Result<()> {
    let QueryOptions {
        limit,
        file_type,
        page,
        offset,
        compact,
        include_third_party,
        rerank,
        hybrid_mode,
    } = options;
    if query.trim().is_empty() {
        anyhow::bail!(
            "Search query cannot be empty. Provide a symbol or search terms, for example: code-explorer query \"normalize_name\"."
        );
    }
    let offset_requested = offset.is_some();
    let (offset, page_size, pool) = page_window(page, limit, offset)?;
    let repo_path = resolve_repo_path_with(repo, index_storage)?;
    let storage = index_storage.paths(&repo_path)?;
    crate::commands::utils::check_and_warn_stale_index(&repo_path, &storage.storage_path);
    let snap = code_explorer_db::snapshot::snapshot_path(&storage.storage_path);

    if !snap.exists() {
        return Err(anyhow::anyhow!(
            "No graph snapshot found. Run 'code-explorer analyze' here, or use --repo PATH / cd to an indexed repository."
        ));
    }

    let graph = code_explorer_db::snapshot::load_snapshot(&snap)?;
    if print_comment_query(
        &graph,
        query,
        file_type,
        offset,
        page_size,
        page,
        offset_requested,
    ) {
        return Ok(());
    }
    super::utils::warn_if_no_symbols(&graph);
    if let Some(symbol) = callers_intent(query) {
        let callers = indexed_callers(&graph, &symbol, file_type);
        if !callers.is_empty() {
            print_callers(
                &repo_path,
                &symbol,
                &callers,
                (offset, page_size),
                page,
                compact,
                offset_requested,
            );
            return Ok(());
        }
        // An empty caller list would hide what the plain search can still find.
        eprintln!("Aucun appelant indexé pour {symbol} ; recherche normale.");
    }
    let fts = FtsIndex::build(&graph);

    // Pull a larger pool when reranking or fusing so there's room to reorder.
    let mut pool = if rerank || hybrid_mode {
        pool.max(RERANK_CANDIDATE_POOL)
    } else {
        pool
    };
    if asks_for_files(query) && !rerank && !hybrid_mode {
        pool = pool.max(200);
    }
    // Retrieve enough candidates before demoting third-party files, otherwise
    // a vendor-heavy top-K can hide every application result.
    if offset_requested {
        // Rank and filter the same complete pool on every page.
        pool = graph.iter_nodes().count();
    } else if !rerank && !hybrid_mode {
        pool = pool.max(5000);
    }
    let bm25 = fts.search_with_options(&graph, query, None, file_type, pool, include_third_party);
    let live_matches = if !rerank && !hybrid_mode {
        let mut matches = live_declaration_hits(&graph, &repo_path, query, file_type);
        if offset_requested {
            matches.sort_by(|a, b| {
                (&a.file_path, a.start_line, &a.node_id).cmp(&(
                    &b.file_path,
                    b.start_line,
                    &b.node_id,
                ))
            });
        }
        matches.extend(shell_declaration_hits(&repo_path, query, file_type));
        matches
    } else {
        Vec::new()
    };

    // Hybrid: fuse BM25 with semantic via RRF BEFORE any LLM rerank.
    let fused: Vec<FtsResult> = if hybrid_mode {
        match run_hybrid(query, &bm25, &graph, Path::new(&storage.storage_path), pool) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Warning: hybrid path failed ({e}); falling back to BM25-only.");
                bm25.clone()
            }
        }
    } else {
        bm25.clone()
    };

    let rerank_candidates = rerank && !fused.is_empty();
    let mut candidates = if rerank_candidates {
        match run_reranker(query, &fused).await {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Warning: reranker failed, falling back to pre-rerank order: {e}");
                fts_to_candidates(&fused)
            }
        }
    } else {
        fts_to_candidates(&fused)
    };
    // A source line supplements the graph when it lacks an exact symbol match.
    let has_exact_symbol = candidates
        .iter()
        .any(|candidate| candidate.label != "File" && is_exact_name(&candidate.name, query));
    if !has_exact_symbol && (candidates.is_empty() || (!rerank && !hybrid_mode)) {
        let source_matches =
            source_code_hits(&graph, &repo_path, query, file_type, offset_requested);
        if !source_matches.is_empty() {
            let source_paths: HashSet<&str> = source_matches
                .iter()
                .map(|candidate| candidate.file_path.as_str())
                .collect();
            candidates.retain(|candidate| !source_paths.contains(candidate.file_path.as_str()));
            candidates.splice(0..0, source_matches);
        }
    }
    if !live_matches.is_empty() {
        candidates.splice(0..0, live_matches);
    }
    if let Some(extension) = file_type {
        candidates.retain(|candidate| {
            candidate.file_path.to_ascii_lowercase().ends_with(&format!(
                ".{}",
                extension.trim_start_matches('.').to_ascii_lowercase()
            ))
        });
    }
    if asks_for_files(query) {
        distinct_files(&mut candidates);
    }
    if candidates.is_empty() {
        println!("No results for '{query}'.");
        return Ok(());
    }

    let third_party = code_explorer_core::config::third_party::ThirdPartyIndex::from_graph(
        &graph,
        &code_explorer_core::config::third_party::ThirdPartyPolicy::default(),
    );
    let mut classified = std::collections::HashMap::new();
    let mut is_third_party = |path: &str| -> bool {
        *classified.entry(path.to_string()).or_insert_with(|| {
            third_party.is_third_party(path) || third_party_file(&repo_path, path)
        })
    };
    candidates.sort_by_key(|candidate| {
        (
            !is_exact_name(&candidate.name, query),
            !include_third_party && is_third_party(&candidate.file_path),
        )
    });
    let start = offset.min(candidates.len());
    let end = (start + page_size).min(candidates.len());
    let display = &candidates[start..end];
    if offset_requested && display.is_empty() {
        println!("No results for '{query}' at offset {offset}.");
        return Ok(());
    }
    if offset_requested && compact {
        println!("Results {}-{} for '{}':", start + 1, end, query);
    } else if offset_requested {
        println!(
            "Found {} results for '{}' (offset {}):",
            display.len(),
            query,
            offset
        );
    } else if compact {
        println!(
            "Results {}-{} for '{}' (page {}):",
            start + usize::from(!display.is_empty()),
            end,
            query,
            page
        );
    } else {
        println!(
            "Found {} results for '{}' (page {}):",
            display.len(),
            query,
            page
        );
    }
    let mut mods: Vec<&str> = Vec::new();
    if hybrid_mode {
        mods.push("hybrid BM25+semantic RRF");
    }
    if rerank_candidates {
        mods.push("LLM rerank");
    }
    if !mods.is_empty() {
        println!("  ({}, pool={})", mods.join(" + "), pool);
    }
    if !compact {
        println!();
    }
    for (i, r) in display.iter().enumerate() {
        let loc = match (r.start_line, r.end_line) {
            (Some(s), Some(e)) => format!("{}:{}-{}", r.file_path, s, e),
            (Some(s), None) => format!("{}:{}", r.file_path, s),
            _ => r.file_path.clone(),
        };
        let evidence = source_excerpt(&repo_path, &r.file_path, r.start_line).map(|line| {
            if r.label != "File" && !line.contains(&r.name) {
                "(extrait non concordant ; index potentiellement perime)".to_string()
            } else {
                line
            }
        });
        if compact {
            println!(
                "{} [{:<10}] {} | {}",
                loc,
                r.label,
                r.name,
                evidence.unwrap_or_default()
            );
        } else {
            println!(
                "  {:>3}. [{:<10}] {:<30}  {}",
                offset + i + 1,
                r.label,
                r.name,
                loc
            );
            if let Some(line) = evidence {
                println!("       preuve: {}", line);
            }
        }
    }
    if candidates.len() > end && !offset_requested {
        println!("Next page: --page {}", page + 1);
    }
    if !include_third_party {
        let hidden = candidates[end..]
            .iter()
            .filter(|c| is_third_party(&c.file_path))
            .count();
        if hidden > 0 {
            println!(
                "{hidden} résultats tiers masqués au-delà de cette page (utiliser --include-third-party)."
            );
        }
    }

    if candidates.len() > end && offset_requested {
        println!("page suivante : --offset {end}");
    }
    Ok(())
}

/// An uppercase marker at the start explicitly selects indexed comments.
/// Kinds are ORed; other words must all occur in the comment's text or path.
fn print_comment_query(
    graph: &KnowledgeGraph,
    query: &str,
    file_type: Option<&str>,
    offset: usize,
    limit: usize,
    page: usize,
    offset_requested: bool,
) -> bool {
    const KINDS: &[&str] = &["TODO", "FIXME", "HACK", "XXX"];
    let words: Vec<&str> = query.split_whitespace().collect();
    if !words.first().is_some_and(|word| KINDS.contains(word)) {
        return false;
    }
    let (kinds, terms): (Vec<_>, Vec<_>) = words.into_iter().partition(|word| KINDS.contains(word));
    let terms: Vec<_> = terms.iter().map(|word| word.to_lowercase()).collect();
    let mut matches: Vec<_> = graph
        .iter_nodes()
        .filter(|node| {
            let p = &node.properties;
            let haystack =
                format!("{} {}", p.file_path, p.todo_text.as_deref().unwrap_or("")).to_lowercase();
            node.label == NodeLabel::TodoMarker
                && p.todo_kind
                    .as_deref()
                    .is_some_and(|kind| kinds.contains(&kind))
                && terms.iter().all(|term| haystack.contains(term))
                && file_type.is_none_or(|ext| {
                    Path::new(&p.file_path)
                        .extension()
                        .is_some_and(|actual| actual == ext.trim_start_matches('.'))
                })
        })
        .collect();
    matches.sort_by_key(|node| (&node.properties.file_path, node.properties.start_line));
    println!(
        "Indexed comments: {} match(es) — page {page}.",
        matches.len()
    );
    for node in matches.iter().skip(offset).take(limit) {
        let p = &node.properties;
        let text: String = p
            .todo_text
            .as_deref()
            .unwrap_or("")
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(240)
            .collect();
        println!(
            "{}:{} [{}] {}",
            p.file_path,
            p.start_line.unwrap_or(0),
            p.todo_kind.as_deref().unwrap_or("TODO"),
            text
        );
    }
    if matches.len() > offset.saturating_add(limit) {
        if offset_requested {
            println!("page suivante : --offset {}", offset + limit);
        } else {
            println!("Next page: --page {}", page + 1);
        }
    }
    true
}

fn callers_intent(query: &str) -> Option<String> {
    let words: Vec<_> = query
        .trim()
        .trim_end_matches('?')
        .split_whitespace()
        .collect();
    let symbol = match words.as_slice() {
        [a, b] if b.eq_ignore_ascii_case("callers") => *a,
        [a, b, c]
            if (a.eq_ignore_ascii_case("callers") && b.eq_ignore_ascii_case("of"))
                || (a.eq_ignore_ascii_case("who") && b.eq_ignore_ascii_case("calls"))
                || (a.eq_ignore_ascii_case("qui") && b.eq_ignore_ascii_case("appelle")) =>
        {
            *c
        }
        _ => return None,
    };
    let mut chars = symbol.chars();
    if !matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_' || c == '$')
        || !chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    {
        return None;
    }
    Some(symbol.to_owned())
}

/// Functions and methods with an indexed CALLS edge into a callable named `symbol`.
fn indexed_callers<'g>(
    graph: &'g KnowledgeGraph,
    symbol: &str,
    file_type: Option<&str>,
) -> Vec<&'g GraphNode> {
    let targets: HashSet<_> = find_symbols(graph, symbol)
        .into_iter()
        .filter(|n| {
            n.properties.name.eq_ignore_ascii_case(symbol)
                && matches!(n.label, NodeLabel::Function | NodeLabel::Method)
        })
        .map(|n| n.id.as_str())
        .collect();
    let mut seen = HashSet::new();
    let mut callers: Vec<_> = graph
        .iter_relationships()
        .filter(|r| r.rel_type == RelationshipType::Calls && targets.contains(r.target_id.as_str()))
        .filter_map(|r| graph.get_node(&r.source_id))
        .filter(|n| matches!(n.label, NodeLabel::Function | NodeLabel::Method))
        .filter(|n| seen.insert(n.id.as_str()))
        .filter(|n| file_type.is_none() || is_source_file(&n.properties.file_path, file_type))
        .collect();
    callers.sort_by(|a, b| {
        a.properties
            .file_path
            .cmp(&b.properties.file_path)
            .then(a.properties.start_line.cmp(&b.properties.start_line))
            .then(a.id.cmp(&b.id))
    });
    callers
}

fn print_callers(
    repo: &Path,
    symbol: &str,
    callers: &[&GraphNode],
    window: (usize, usize),
    page: usize,
    compact: bool,
    offset_requested: bool,
) {
    println!("Callers of {symbol}:");
    for (i, caller) in callers.iter().enumerate().skip(window.0).take(window.1) {
        let p = &caller.properties;
        let location = p
            .start_line
            .map(|line| format!("{}:{line}", p.file_path))
            .unwrap_or_else(|| p.file_path.clone());
        let evidence = source_excerpt(repo, &p.file_path, p.start_line).unwrap_or_default();
        if compact {
            println!(
                "{} [{:<10}] {} | {}",
                location,
                caller.label.as_str(),
                p.name,
                evidence
            );
        } else {
            println!(
                "    {}. [{:<10}] {} {}",
                i + 1,
                caller.label.as_str(),
                p.name,
                location
            );
            println!("       preuve: {}", evidence);
        }
    }
    if callers.len() > window.0 + window.1 {
        if offset_requested {
            println!("page suivante : --offset {}", window.0 + window.1);
        } else {
            println!("Next page: --page {}", page + 1);
        }
    }
}

fn third_party_file(repo: &Path, path: &str) -> bool {
    let relative = Path::new(path.split('#').next().unwrap_or(path));
    if relative.is_absolute()
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return false;
    }
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    if normalized
        .split('/')
        .any(|part| matches!(part, "vendor" | "third_party" | "node_modules"))
        || normalized.contains(".min.")
    {
        return true;
    }
    let full = repo.join(relative);
    if let Ok(file) = std::fs::File::open(&full) {
        if BufReader::new(file)
            .lines()
            .any(|line| line.is_ok_and(|line| line.len() >= 1000))
        {
            return true;
        }
    }
    // Attributes are applied in directory order; later matches override earlier ones.
    let mut vendored = false;
    let mut dir = repo.to_path_buf();
    let parents: Vec<_> = relative
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .collect();
    for depth in 0..=parents.len() {
        if depth > 0 {
            dir.push(parents[depth - 1].as_os_str());
        }
        let Ok(attributes) = std::fs::read_to_string(dir.join(".gitattributes")) else {
            continue;
        };
        let Ok(local) = full.strip_prefix(&dir) else {
            continue;
        };
        let local = local.to_string_lossy().replace('\\', "/");
        for line in attributes
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let mut fields = line.split_whitespace();
            let Some(pattern) = fields.next() else {
                continue;
            };
            let target = if pattern.contains('/') {
                local.as_str()
            } else {
                local.rsplit('/').next().unwrap_or("")
            };
            if glob::Pattern::new(pattern.trim_start_matches('/')).is_ok_and(|p| p.matches(target))
            {
                for attr in fields {
                    match attr {
                        "linguist-vendored" | "linguist-vendored=true" => vendored = true,
                        "-linguist-vendored" | "!linguist-vendored" | "linguist-vendored=false" => {
                            vendored = false
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    vendored
}

fn page_window(
    page: usize,
    limit: usize,
    requested_offset: Option<usize>,
) -> anyhow::Result<(usize, usize, usize)> {
    if page == 0 || limit == 0 || limit > 50 {
        anyhow::bail!("--page must be >= 1 and --limit must be between 1 and 50");
    }
    let offset = match requested_offset {
        Some(offset) => offset,
        None => (page - 1)
            .checked_mul(limit)
            .ok_or_else(|| anyhow::anyhow!("page overflow"))?,
    };
    let pool = offset
        .checked_add(limit + 1)
        .ok_or_else(|| anyhow::anyhow!("page overflow"))?;
    if requested_offset.is_some() && offset > 1_000_000 {
        anyhow::bail!("--offset must be at most 1000000");
    }
    if requested_offset.is_none() && pool > 5000 {
        anyhow::bail!("at most 5000 search results can be paged");
    }
    Ok((offset, limit, pool))
}

fn source_excerpt(repo: &Path, file_path: &str, line: Option<u32>) -> Option<String> {
    let line = line?.checked_sub(1)? as usize;
    let relative = Path::new(file_path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let file = std::fs::File::open(repo.join(relative)).ok()?;
    let text = BufReader::new(file).lines().nth(line)?.ok()?;
    let excerpt: String = text.trim().chars().take(120).collect();
    Some(excerpt)
}

fn asks_for_files(query: &str) -> bool {
    query
        .to_ascii_lowercase()
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .any(|word| matches!(word, "fichier" | "fichiers" | "file" | "files"))
}

fn distinct_files(candidates: &mut Vec<Candidate>) {
    let mut seen = HashSet::new();
    candidates.retain(|candidate| seen.insert(candidate.file_path.clone()));
}

/// When a question names concrete code markers, inspect source files for the
/// markers together. This finds implementations whose symbol names omit them
/// (for example PRAGMA constants), while keeping the scan bounded.
fn source_code_hits(
    graph: &KnowledgeGraph,
    repo: &Path,
    query: &str,
    file_type: Option<&str>,
    stable: bool,
) -> Vec<Candidate> {
    let marker_boundary = |ch: char| !ch.is_ascii_alphanumeric() && ch != '_';
    let markers: Vec<String> = query
        .split(marker_boundary)
        .filter(|word| {
            word.len() >= 3
                && (word.contains('_') || word.chars().all(|ch| ch.is_ascii_uppercase()))
        })
        .take(4)
        .map(|word| word.to_ascii_lowercase())
        .collect();
    let single_marker = markers.len() == 1 && markers[0].len() >= 8 && markers[0].contains('_');
    if markers.len() < 2 && !single_marker {
        return Vec::new();
    }
    let contains_marker = |text: &str, marker: &str| {
        if single_marker {
            text.split(marker_boundary).any(|word| word == marker)
        } else {
            text.contains(marker)
        }
    };
    let mut paths = HashSet::new();
    let mut bytes_read = 0u64;
    let mut hits = Vec::new();
    let mut files: Vec<_> = graph
        .iter_nodes()
        .filter(|node| node.label == NodeLabel::File)
        .collect();
    if stable {
        files.sort_by(|a, b| {
            (&a.properties.file_path, &a.id).cmp(&(&b.properties.file_path, &b.id))
        });
    }
    for node in files {
        let path = node.properties.file_path.as_str();
        if !paths.insert(path) || is_test_source(path) || !is_source_file(path, file_type) {
            continue;
        }
        let relative = Path::new(path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            continue;
        }
        let remaining = 64_000_000u64 - bytes_read;
        if remaining == 0 {
            break;
        }
        let Ok((_, content)) = code_explorer_core::source_read::read_source(
            repo,
            path,
            Some(remaining.min(1_000_000)),
        ) else {
            continue;
        };
        bytes_read += content.len() as u64;
        let lower = content.to_ascii_lowercase();
        if !markers.iter().all(|marker| contains_marker(&lower, marker)) {
            continue;
        }
        let line = content
            .lines()
            .enumerate()
            .find(|(_, text)| {
                let text = text.to_ascii_lowercase();
                markers.iter().all(|marker| contains_marker(&text, marker))
            })
            .or_else(|| {
                content.lines().enumerate().find(|(_, text)| {
                    let text = text.to_ascii_lowercase();
                    markers.iter().any(|marker| contains_marker(&text, marker))
                })
            })
            .map(|(index, _)| (index + 1) as u32);
        hits.push(Candidate {
            node_id: node.id.clone(),
            name: node.properties.name.clone(),
            label: "File".to_string(),
            file_path: path.to_string(),
            start_line: line,
            end_line: line,
            score: 0.0,
            rank: 0,
            snippet: None,
        });
        if hits.len() >= 10 {
            break;
        }
    }
    hits.sort_by(|a, b| a.file_path.cmp(&b.file_path));
    hits
}

/// Supplement an incomplete snapshot with explicit identifier declarations in current sources.
/// This is deliberately limited to questions naming multiple distinctive code identifiers.
fn live_declaration_hits(
    graph: &KnowledgeGraph,
    repo: &Path,
    query: &str,
    file_type: Option<&str>,
) -> Vec<Candidate> {
    let names: Vec<&str> = query
        .split_whitespace()
        .filter(|word| {
            word.len() >= 3
                && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && (word.contains('_') || word.chars().skip(1).any(|c| c.is_ascii_uppercase()))
        })
        .take(4)
        .collect();
    if names.len() < 2
        || names
            .iter()
            .all(|name| graph.iter_nodes().any(|n| n.properties.name == *name))
    {
        return Vec::new();
    }
    let pattern = format!(
        r"(?m)^\s*(?:(?:export|pub|async|static|readonly|declare|default)\s+)*(?:function|interface|class|struct|enum|fn|const|let|var|type)\s+({})\b",
        names
            .iter()
            .map(|name| regex::escape(name))
            .collect::<Vec<_>>()
            .join("|")
    );
    let Ok(pattern) = regex::Regex::new(&pattern) else {
        return Vec::new();
    };
    let Ok(files) = code_explorer_ingest::phases::structure::walk_repository(repo) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for file in files {
        if !is_source_file(&file.path, file_type)
            || !pattern.is_match(&file.content)
            || third_party_file(repo, &file.path)
        {
            continue;
        }
        // Text selects a small candidate set; the parser confirms declarations so
        // matching text inside comments and strings cannot become a result.
        let mut parsed = KnowledgeGraph::new();
        if code_explorer_ingest::phases::parsing::parse_files(
            &mut parsed,
            std::slice::from_ref(&file),
            None,
        )
        .is_err()
        {
            continue;
        }
        for node in parsed.iter_nodes().filter(|node| {
            names.contains(&node.properties.name.as_str())
                && matches!(
                    node.label,
                    NodeLabel::Function
                        | NodeLabel::Method
                        | NodeLabel::Class
                        | NodeLabel::Interface
                        | NodeLabel::Struct
                        | NodeLabel::Enum
                        | NodeLabel::Const
                        | NodeLabel::Variable
                        | NodeLabel::TypeAlias
                )
        }) {
            hits.push(Candidate {
                node_id: format!("source:{}:{}", file.path, node.properties.name),
                name: node.properties.name.clone(),
                label: "Source".into(),
                file_path: file.path.clone(),
                start_line: node.properties.start_line,
                end_line: node.properties.start_line,
                score: 0.0,
                rank: 0,
                snippet: None,
            });
        }
    }
    hits
}

/// Find shell function declarations without interpreting or executing scripts.
fn shell_declaration_hits(repo: &Path, query: &str, file_type: Option<&str>) -> Vec<Candidate> {
    if file_type.is_some_and(|ext| !ext.trim_start_matches('.').eq_ignore_ascii_case("sh")) {
        return Vec::new();
    }
    let terms: HashSet<String> = query
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| part.len() >= 3)
        .map(str::to_ascii_lowercase)
        .collect();
    let exact = query.trim();
    let is_identifier = !exact.is_empty()
        && exact
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    if terms.len() < 2 && !is_identifier {
        return Vec::new();
    }
    let pattern = regex::Regex::new(r"(?m)^[ \t]*(?:function[ \t]+([A-Za-z_][A-Za-z0-9_]*)(?:[ \t]*\([ \t]*\))?|([A-Za-z_][A-Za-z0-9_]*)[ \t]*\([ \t]*\)[ \t]*\{)").unwrap();
    let rules = code_explorer_core::config::exclusions::ExclusionRules::for_repo(repo);
    let mut hits = Vec::new();
    for entry in code_explorer_ingest::phases::structure::build_walker(repo, &rules).flatten() {
        if !entry.file_type().is_some_and(|kind| kind.is_file())
            || entry.path().extension().is_none_or(|ext| ext != "sh")
        {
            continue;
        }
        if entry.metadata().map_or(true, |m| m.len() > 2_000_000) {
            continue;
        }
        let Ok(path) = entry.path().strip_prefix(repo) else {
            continue;
        };
        let path = path.to_string_lossy().replace('\\', "/");
        let Ok(content) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let mut candidates = Vec::new();
        for capture in pattern.captures_iter(&content) {
            let Some(name) = capture.get(1).or_else(|| capture.get(2)) else {
                continue;
            };
            let tokens: HashSet<String> = name
                .as_str()
                .split('_')
                .map(str::to_ascii_lowercase)
                .collect();
            let score = tokens.intersection(&terms).count();
            if score < 2 && !is_exact_name(name.as_str(), query) {
                continue;
            }
            let line = (content[..name.start()]
                .bytes()
                .filter(|b| *b == b'\n')
                .count()
                + 1) as u32;
            candidates.push(Candidate {
                node_id: format!("shell:{path}:{}", name.as_str()),
                name: name.as_str().into(),
                label: "Function".into(),
                file_path: path.clone(),
                start_line: Some(line),
                end_line: Some(line),
                score: score as f64,
                rank: 0,
                snippet: None,
            });
        }
        if !candidates.is_empty() && !third_party_file(repo, &path) {
            hits.extend(candidates);
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.file_path.cmp(&b.file_path))
            .then(a.start_line.cmp(&b.start_line))
    });
    hits.truncate(20);
    hits
}

fn is_test_source(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.split(['/', '\\'])
        .any(|part| matches!(part, "test" | "tests" | "__tests__"))
        || path.ends_with("tests.cs")
        || path.ends_with("_test.rs")
        || path.contains(".test.")
        || path.contains(".spec.")
}

fn is_source_file(path: &str, file_type: Option<&str>) -> bool {
    let lower = path.to_ascii_lowercase();
    if let Some(extension) = file_type {
        return lower.ends_with(&format!(
            ".{}",
            extension.trim_start_matches('.').to_ascii_lowercase()
        ));
    }
    [
        ".rs", ".cs", ".ts", ".tsx", ".js", ".mjs", ".cjs", ".jsx", ".py", ".go", ".java", ".cpp",
        ".c", ".h",
    ]
    .iter()
    .any(|extension| lower.ends_with(extension))
}

#[cfg(test)]
mod pagination_tests {
    use super::*;
    use code_explorer_core::graph::types::{GraphNode, NodeProperties};

    #[test]
    fn recognizes_callers_questions() {
        for question in [
            "hideInfoBubble callers",
            "callers of hideInfoBubble",
            "who calls hideInfoBubble",
            "qui appelle hideInfoBubble ?",
        ] {
            assert_eq!(callers_intent(question).as_deref(), Some("hideInfoBubble"));
        }
        assert_eq!(callers_intent("who calls X in file"), None);
        assert_eq!(callers_intent("who calls X.Y"), None);
    }

    #[test]
    fn recognizes_module_sources() {
        assert!(is_source_file("app.mjs", None));
        assert!(is_source_file("app.cjs", None));
    }

    #[test]
    fn pages_are_bounded_and_do_not_overlap() {
        assert_eq!(page_window(1, 10, Some(5000)).unwrap(), (5000, 10, 5011));
        assert_eq!(page_window(1, 10, Some(21)).unwrap(), (21, 10, 32));
        assert_eq!(page_window(1, 10, None).unwrap(), (0, 10, 11));
        assert_eq!(page_window(2, 10, None).unwrap(), (10, 10, 21));
        assert!(page_window(0, 10, None).is_err());
        assert!(page_window(1, 51, None).is_err());
        assert!(page_window(501, 10, None).is_err());
        assert!(page_window(1, 10, Some(1_000_001)).is_err());
    }

    #[test]
    fn evidence_is_read_from_the_declared_line() {
        let dir = std::env::temp_dir().join(format!("ce-query-proof-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sample.rs"), "first\nfn expected() {}\nthird\n").unwrap();
        assert_eq!(
            source_excerpt(&dir, "sample.rs", Some(2)).as_deref(),
            Some("fn expected() {}")
        );
        assert!(source_excerpt(&dir, "../sample.rs", Some(2)).is_none());
        std::fs::remove_file(dir.join("sample.rs")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn code_markers_find_source_files_before_test_files() {
        let dir = std::env::temp_dir().join(format!("ce-query-markers-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(
            dir.join("src/Pragma.cs"),
            "PRAGMA journal_mode=WAL;\nPRAGMA busy_timeout=5000;",
        )
        .unwrap();
        std::fs::write(dir.join("tests/PragmaTests.cs"), "WAL busy_timeout").unwrap();
        let mut graph = KnowledgeGraph::new();
        for path in ["src/Pragma.cs", "tests/PragmaTests.cs"] {
            graph.add_node(GraphNode {
                id: format!("File:{path}"),
                label: NodeLabel::File,
                properties: NodeProperties {
                    name: path.to_string(),
                    file_path: path.to_string(),
                    ..Default::default()
                },
            });
        }
        let hits = source_code_hits(
            &graph,
            &dir,
            "Where are WAL and busy_timeout set?",
            Some("cs"),
            false,
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].file_path, "src/Pragma.cs");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_question_is_detected_in_french_and_english() {
        assert!(asks_for_files("Quels fichiers relient les modules ?"));
        assert!(asks_for_files("Which files configure the database?"));
        assert!(!asks_for_files("Où est définie cette méthode ?"));
    }

    #[test]
    fn single_source_marker_matches_a_complete_identifier() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.rs"),
            "read(CACHE_POLICY_DEFAULT);\nread(CACHE_POLICY);\n// WAL\n",
        )
        .unwrap();
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "file-config".into(),
            label: NodeLabel::File,
            properties: NodeProperties {
                name: "config.rs".into(),
                file_path: "config.rs".into(),
                ..Default::default()
            },
        });
        let hits = source_code_hits(
            &graph,
            dir.path(),
            "Où CACHE_POLICY est-il lu ?",
            None,
            false,
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].start_line, Some(2));
        assert!(source_code_hits(&graph, dir.path(), "WAL", None, false).is_empty());
    }

    #[test]
    fn file_question_returns_one_result_per_source_file() {
        let rows = [("a", "src/a.ts"), ("b", "src/a.ts"), ("c", "src/c.ts")].map(|(name, path)| {
            FtsResult {
                node_id: name.to_string(),
                score: 1.0,
                name: name.to_string(),
                file_path: path.to_string(),
                label: "Function".to_string(),
                start_line: Some(1),
                end_line: Some(1),
            }
        });
        let mut candidates = fts_to_candidates(&rows);
        distinct_files(&mut candidates);
        assert_eq!(
            candidates
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "c"]
        );
    }
}

fn fts_to_candidates(bm25: &[FtsResult]) -> Vec<Candidate> {
    bm25.iter()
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
        .collect()
}

/// Perform BM25+semantic RRF fusion. Loads `.codeexplorer/embeddings.bin` and
/// `embeddings.meta.json` from disk, then delegates to `fusion::hybrid_with_preloaded`.
///
/// Returns the fused results as FtsResult (so downstream rerank/display
/// don't need a different branch). The `score` field on each result is
/// the RRF score (0–1 range), not the BM25 or cosine score.
fn run_hybrid(
    query: &str,
    bm25: &[FtsResult],
    graph: &code_explorer_core::graph::KnowledgeGraph,
    storage_path: &Path,
    top_k: usize,
) -> anyhow::Result<Vec<FtsResult>> {
    let (store, cfg) =
        fusion::try_load_embeddings_from_storage(storage_path)?.ok_or_else(|| {
            let emb_path = storage_path.join("embeddings.bin");
            let meta_path = storage_path.join("embeddings.meta.json");
            anyhow::anyhow!(
                "embeddings not found — run 'code-explorer embed --model <path>' first \
                 (expected {} and {})",
                emb_path.display(),
                meta_path.display()
            )
        })?;

    let bm25_wrapped: Vec<BM25SearchResult> = bm25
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

    let fused =
        fusion::hybrid_with_preloaded(query, &bm25_wrapped, &store.entries, &cfg, graph, top_k)?;

    Ok(fused
        .into_iter()
        .map(|h| FtsResult {
            node_id: h.node_id,
            score: h.score,
            name: h.name,
            file_path: h.file_path,
            label: h.label,
            start_line: h.start_line,
            end_line: h.end_line,
        })
        .collect())
}

async fn run_reranker(query: &str, fts: &[FtsResult]) -> anyhow::Result<Vec<Candidate>> {
    let config = super::generate::load_llm_config().ok_or_else(|| {
        anyhow::anyhow!(
            "--rerank requires an LLM config at ~/.codeexplorer/chat-config.json. \
             Run 'code-explorer config test' to see the expected format."
        )
    })?;

    let candidates = fts_to_candidates(fts);
    let api_key = (!config.api_key.is_empty()).then_some(config.api_key);
    let reranker = LlmReranker::new(config.base_url, config.model, api_key)
        .with_temperature(config.temperature)
        .with_max_candidates(RERANK_CANDIDATE_POOL);

    let q = query.to_string();
    let result = tokio::task::spawn_blocking(move || reranker.rerank(&q, candidates)).await??;
    Ok(result)
}

pub fn resolve_repo_path(repo: Option<&str>) -> anyhow::Result<PathBuf> {
    resolve_repo_path_with(repo, &IndexStorage::default())
}

pub fn resolve_repo_path_with(
    repo: Option<&str>,
    storage: &IndexStorage,
) -> anyhow::Result<PathBuf> {
    let start = match repo {
        Some(r) => {
            let p = Path::new(r);
            p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
        }
        None => std::env::current_dir()?,
    };
    Ok(storage.resolve_repo_root(&start))
}

#[cfg(test)]
mod resolve_repo_path_tests {
    use super::resolve_repo_path;
    use code_explorer_core::storage::repo_manager;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn temp_tree(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ce-repo-root-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_index(dir: &Path) {
        let storage = dir.join(".codeexplorer");
        fs::create_dir_all(&storage).unwrap();
        fs::write(storage.join("meta.json"), "{}\n").unwrap();
        fs::write(storage.join("graph.bin"), b"x").unwrap();
    }

    fn canon(path: &Path) -> PathBuf {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    }

    #[test]
    fn a_subdirectory_uses_the_ancestor_that_has_an_index() {
        let parent = temp_tree("ancestor");
        fs::create_dir_all(parent.join(".git")).unwrap();
        fake_index(&parent);
        let child = parent.join("packages/cli");
        fs::create_dir_all(&child).unwrap();

        let resolved = resolve_repo_path(Some(child.to_str().unwrap())).unwrap();
        assert_eq!(resolved, canon(&parent));
        assert!(repo_manager::has_index(&resolved));
        assert!(!repo_manager::has_index(&child));

        fs::remove_dir_all(&parent).ok();
    }

    #[test]
    fn a_nested_git_repo_without_its_own_index_is_not_the_parent() {
        let parent = temp_tree("nested-git");
        fs::create_dir_all(parent.join(".git")).unwrap();
        fake_index(&parent);
        let nested = parent.join("vendor/plugin");
        fs::create_dir_all(&nested).unwrap();

        let mut kinds = vec!["dir", "file"];
        #[cfg(unix)]
        kinds.push("symlink");
        for kind in kinds {
            let marker = nested.join(".git");
            let _ = fs::remove_file(&marker);
            let _ = fs::remove_dir_all(&marker);
            match kind {
                "dir" => fs::create_dir_all(&marker).unwrap(),
                "file" => fs::write(&marker, "gitdir: /unused\n").unwrap(),
                #[cfg(unix)]
                "symlink" => {
                    let target = parent.join("git-target");
                    fs::write(&target, "gitdir\n").unwrap();
                    std::os::unix::fs::symlink(&target, &marker).unwrap();
                }
                _ => unreachable!(),
            }
            let resolved = resolve_repo_path(Some(nested.to_str().unwrap())).unwrap();
            assert_eq!(resolved, canon(&nested), "kind {kind}");
            assert!(
                !repo_manager::has_index(&resolved),
                "kind {kind} must not announce the parent index"
            );
            assert!(repo_manager::has_index(&parent));
        }

        let deep = nested.join("src");
        fs::create_dir_all(&deep).unwrap();
        let resolved = resolve_repo_path(Some(deep.to_str().unwrap())).unwrap();
        assert_eq!(resolved, canon(&nested));
        assert!(!repo_manager::has_index(&resolved));

        fs::remove_dir_all(&parent).ok();
    }

    #[test]
    fn a_nested_repo_with_its_own_index_wins_over_the_parent() {
        let parent = temp_tree("nested-index");
        fs::create_dir_all(parent.join(".git")).unwrap();
        fake_index(&parent);
        let nested = parent.join("inner");
        fs::create_dir_all(nested.join(".git")).unwrap();
        fake_index(&nested);

        let resolved = resolve_repo_path(Some(nested.to_str().unwrap())).unwrap();
        assert_eq!(resolved, canon(&nested));
        assert!(repo_manager::has_index(&resolved));
        assert_ne!(resolved, canon(&parent));

        fs::remove_dir_all(&parent).ok();
    }
}

#[cfg(test)]
mod third_party_query_tests {
    use super::third_party_file;
    use std::fs;

    #[test]
    fn detects_paths_long_lines_and_attributes() {
        let repo = tempfile::tempdir().unwrap();
        fs::write(
            repo.path().join(".gitattributes"),
            "assets/*.js linguist-vendored\n",
        )
        .unwrap();
        fs::write(repo.path().join("bundle.js"), "x".repeat(1000)).unwrap();
        fs::write(repo.path().join("own.js"), "function own() {}\n").unwrap();
        assert!(third_party_file(repo.path(), "vendor/lib.js"));
        assert!(third_party_file(repo.path(), "third_party/lib.js"));
        assert!(third_party_file(repo.path(), "node_modules/pkg/a.js"));
        assert!(third_party_file(repo.path(), "bundle.js"));
        assert!(third_party_file(repo.path(), "assets/library.js"));
        assert!(!third_party_file(repo.path(), "own.js"));
    }
}
