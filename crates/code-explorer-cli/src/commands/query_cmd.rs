//! The `query` command: search the knowledge graph via the in-memory snapshot.

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::types::{GraphNode, NodeLabel, RelationshipType};
use code_explorer_core::graph::KnowledgeGraph;
use code_explorer_core::storage::repo_manager::IndexStorage;
use code_explorer_core::symbol::selection::find_symbols;
use code_explorer_db::inmemory::fts::{
    asks_for_files, is_exact_name, is_listed_symbol, listed_symbol_terms, may_list_symbols,
    promote_listed_symbols, FtsIndex, FtsResult, LEXICAL_CANDIDATE_POOL,
};
use code_explorer_search::bm25::BM25SearchResult;
use code_explorer_search::fusion;
use code_explorer_search::reranker::{Candidate, LlmReranker, Reranker};

/// When `--rerank` is active, we pull a larger BM25 top-K to give the LLM a
/// broader pool to reorder, then truncate to `limit` after reranking.
const RERANK_CANDIDATE_POOL: usize = 20;

/// Why `--rerank` shows one page only; shared by the refusal and the note.
const RERANK_SINGLE_PAGE: &str = "--rerank ne pagine pas (le modèle réordonne les candidats à chaque appel) : augmenter --limit (50 au plus) ou relancer sans --rerank pour paginer";

/// Size of the ranked list that a page is cut from. It never depends on the
/// page number: page 2 must rank the same list as page 1, otherwise it
/// refuses the `--list-id` that page 1 advertised.
fn candidate_pool(
    page_size: usize,
    offset_requested: bool,
    reordered: bool,
    lists_names: bool,
    node_count: usize,
) -> usize {
    if offset_requested || lists_names && !reordered {
        // Rank and filter the same complete pool on every page. Named
        // declarations may score below thousands of rows: the first page
        // must not depend on whether `--offset` was given.
        node_count
    } else if reordered {
        // Fusion and LLM reranking reorder a bounded head of the list; the
        // `--page` walk stops at its end.
        (page_size + 1).max(RERANK_CANDIDATE_POOL)
    } else {
        // Retrieve enough candidates before demoting third-party files,
        // otherwise a vendor-heavy top-K can hide every application result.
        // `page_window` keeps `--page` walks within this bound.
        LEXICAL_CANDIDATE_POOL
    }
}

pub struct QueryOptions<'a> {
    pub limit: usize,
    pub file_type: Option<&'a str>,
    pub page: usize,
    pub offset: Option<usize>,
    pub list_id: Option<&'a str>,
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
        list_id,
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
    let (offset, page_size, _) = page_window(page, limit, offset)?;
    if rerank && page > 1 {
        // The model reorders the candidates anew on every call: a second
        // page would not continue the first one.
        anyhow::bail!("{RERANK_SINGLE_PAGE} ; reprendre à --page 1.");
    }
    if offset_requested && offset > 0 && list_id.is_none() {
        // A bare offset cannot tell whether the list changed since the
        // previous page; the walk would repeat or skip results silently.
        anyhow::bail!(
            "--offset {offset} exige le --list-id affiché par la page précédente (« page suivante : … ») ; commencer par --offset 0."
        );
    }
    if !offset_requested && page > 1 && list_id.is_none() {
        anyhow::bail!(
            "--page {page} exige le --list-id affiché par la page précédente (« Next page: … ») ; reprendre à --page 1."
        );
    }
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
        (offset, page_size),
        page,
        offset_requested,
        list_id,
    )? {
        return Ok(());
    }
    super::utils::warn_if_no_symbols(&graph);
    if let Some(symbol) = callers_intent(query) {
        let callers = indexed_callers(&graph, &symbol, file_type);
        let caller_list = page_list_fingerprint(
            list_fingerprint(callers.iter().map(|caller| caller.id.as_str())),
            page_size,
            offset_requested,
        );
        if !callers.is_empty() {
            check_list_id(list_id, &caller_list, offset_requested)?;
        }
        if offset_requested && !callers.is_empty() && offset >= callers.len() {
            println!("No results for '{query}' at offset {offset}.");
            return Ok(());
        }
        if !callers.is_empty() {
            print_callers(
                &repo_path,
                &symbol,
                &callers,
                CallerPage {
                    window: (offset, page_size),
                    page,
                    compact,
                    offset_requested,
                    list_id: &caller_list,
                },
            );
            return Ok(());
        }
        // An empty caller list would hide what the plain search can still find.
        eprintln!("Aucun appelant indexé pour {symbol} ; recherche normale.");
    }
    let fts = FtsIndex::build(&graph);

    let lists_names = may_list_symbols(query);
    let pool = candidate_pool(
        page_size,
        offset_requested,
        rerank || hybrid_mode,
        lists_names,
        graph.iter_nodes().count(),
    );
    let bm25 = fts.search_with_options(&graph, query, None, file_type, pool, include_third_party);
    let mut live_matches = if !rerank && !hybrid_mode {
        let mut matches = live_declaration_hits(&graph, &repo_path, query, file_type);
        matches.sort_by(|a, b| {
            (&a.file_path, a.start_line, &a.node_id).cmp(&(&b.file_path, b.start_line, &b.node_id))
        });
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
    fn row(candidate: &Candidate) -> (&str, &str) {
        (candidate.label.as_str(), candidate.name.as_str())
    }
    let has_exact_symbol = candidates
        .iter()
        .any(|candidate| is_listed_symbol(row(candidate), &[query]));
    let files_requested = asks_for_files(query);
    let third_party = code_explorer_core::config::third_party::ThirdPartyIndex::from_graph(
        &graph,
        &code_explorer_core::config::third_party::ThirdPartyPolicy::default(),
    );
    let mut classified = std::collections::HashMap::new();
    let mut is_relegated = |path: &str| -> bool {
        !include_third_party
            && *classified.entry(path.to_string()).or_insert_with(|| {
                third_party.is_third_party(path) || third_party_file(&repo_path, path)
            })
    };
    // The query enumerates indexed declarations by name (`Config Schema`).
    let listed_terms = if lists_names && !rerank && !hybrid_mode {
        let eligible: Vec<_> = candidates
            .iter()
            .filter(|candidate| !is_relegated(&candidate.file_path))
            .map(row)
            .collect();
        listed_symbol_terms(query, &eligible)
    } else {
        None
    };
    let names_only = listed_terms.is_some();
    let terms = listed_terms.unwrap_or_default();
    // A source hit can replace graph rows from the same file. Keep the
    // declarations when the query explicitly names symbols in the graph.
    if !(has_exact_symbol || names_only) && (candidates.is_empty() || (!rerank && !hybrid_mode)) {
        let source_matches = source_code_hits(&graph, &repo_path, query, file_type, true);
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
        // If a name appears both inside and beyond the excerpt, we cannot
        // infer which occurrence declares it. Keep the Source row and let it
        // carry the identical File evidence instead of returning both rows.
        coalesce_ambiguous_file_rows(&live_matches, &mut candidates, |row| {
            source_line(&repo_path, &row.file_path, row.start_line)
        });
        // Against the rows actually kept, after the marker scan: a declaration
        // whose indexed node gave way to a File line elsewhere stays listed.
        // This is also needed for the default --page mode: live source and an
        // indexed symbol must not show the same declaration twice there.
        // A File line shows the start of this source line as its evidence below.
        drop_listed_declarations(&mut live_matches, &candidates, |row| {
            source_line(&repo_path, &row.file_path, row.start_line)
        });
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
    if files_requested {
        distinct_files(&mut candidates);
    }
    if candidates.is_empty() {
        let empty_list = page_list_fingerprint(
            list_fingerprint(std::iter::empty::<&str>()),
            page_size,
            offset_requested,
        );
        check_list_id(list_id, &empty_list, offset_requested)?;
        println!("No results for '{query}'.");
        eprintln!(
            "For literal source text, use the MCP tool search_code (literal fallback over indexed files) or run `rg -nF -- '<text>' .` in the source directory."
        );
        return Ok(());
    }

    // A declaration whose name covers the full query, wherever it ranks, must not
    // be buried under every partial homonym; a file near the top can take a
    // slot from an explicitly named declaration. Decide on the rows as they
    // will be shown: third-party rows are relegated below, so they neither
    // hold a top slot nor cover the query here.
    let boost_named_symbols = names_only && {
        let eligible: Vec<_> = candidates
            .iter()
            .filter(|candidate| !is_relegated(&candidate.file_path))
            .map(row)
            .collect();
        promote_listed_symbols(&terms, &eligible)
    };
    candidates.sort_by_key(|candidate| {
        let relegated = is_relegated(&candidate.file_path);
        let exact = is_exact_name(&candidate.name, query)
            || boost_named_symbols && !relegated && is_listed_symbol(row(candidate), &terms);
        (!exact, relegated)
    });
    // Source lines are read live: fingerprint the complete ordered list so a
    // later page can tell whether it still continues the same walk.
    let walk_id = page_list_fingerprint(
        list_fingerprint(candidates.iter().map(|c| {
            format!(
                "{}\t{}\t{}\t{:?}\t{:?}\t{}",
                c.node_id, c.label, c.file_path, c.start_line, c.end_line, c.name
            )
        })),
        page_size,
        offset_requested,
    );
    check_list_id(list_id, &walk_id, offset_requested)?;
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
        let evidence = if let Some(node) = graph.get_node(&r.node_id).filter(|node| {
            let hcl_symbol = node.properties.language == Some(SupportedLanguage::Hcl)
                && node.label != NodeLabel::File;
            let rattle_symbol = node.properties.language == Some(SupportedLanguage::Rattle)
                && matches!(node.label, NodeLabel::Annotation | NodeLabel::CodeElement);
            (hcl_symbol || rattle_symbol) && node.properties.start_line.is_some()
        }) {
            // Terraform addresses and the synthesized names of Rattle contracts
            // and their expression owners need not appear verbatim in source.
            // Check the displayed bytes against the indexed file hash.
            let source = code_explorer_ingest::phases::parsing::context_source::for_node(
                &repo_path,
                &graph,
                node,
                true,
                || true,
            );
            match source.source {
                Some(Ok(excerpt)) => excerpt
                    .text
                    .lines()
                    .next()
                    .map(|line| line.trim().chars().take(EXCERPT_CHARS).collect::<String>()),
                Some(Err(_)) => {
                    Some("(extrait non concordant ; index potentiellement perime)".to_string())
                }
                None => None,
            }
        } else {
            source_excerpt(&repo_path, &r.file_path, r.start_line).map(|line| {
                if r.label != "File" && !line.contains(&r.name) {
                    "(extrait non concordant ; index potentiellement perime)".to_string()
                } else {
                    line
                }
            })
        };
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
    // `--page` walks stop where `page_window` would refuse the next page.
    if candidates.len() > end && !offset_requested && !rerank {
        if page_window(page + 1, page_size, None).is_ok() {
            println!("Next page: --page {} --list-id {walk_id}", page + 1);
        } else {
            println!(
                "Pagination --page limitée aux 5000 premiers résultats ; --offset 0 parcourt la liste complète."
            );
        }
    }
    if candidates.len() > end && rerank {
        println!(
            "{} autres candidats non affichés. {RERANK_SINGLE_PAGE}.",
            candidates.len() - end
        );
    }
    if hybrid_mode && !rerank && !offset_requested && candidates.len() <= end && fused.len() >= pool
    {
        println!(
            "Recherche hybride limitée aux {pool} premiers résultats fusionnés ; --offset 0 parcourt la liste complète."
        );
    }
    if !include_third_party {
        let hidden = candidates[end..]
            .iter()
            .filter(|c| is_relegated(&c.file_path))
            .count();
        if hidden > 0 {
            println!(
                "{hidden} résultats tiers masqués au-delà de cette page (utiliser --include-third-party)."
            );
        }
    }

    if candidates.len() > end && offset_requested {
        println!("page suivante : --offset {end} --list-id {walk_id}");
    }
    Ok(())
}

/// An uppercase marker at the start explicitly selects indexed comments.
/// Kinds are ORed; other words must all occur in the comment's text or path.
fn print_comment_query(
    graph: &KnowledgeGraph,
    query: &str,
    file_type: Option<&str>,
    (offset, limit): (usize, usize),
    page: usize,
    offset_requested: bool,
    list_id: Option<&str>,
) -> anyhow::Result<bool> {
    const KINDS: &[&str] = &["TODO", "FIXME", "HACK", "XXX"];
    let words: Vec<&str> = query.split_whitespace().collect();
    if !words.first().is_some_and(|word| KINDS.contains(word)) {
        return Ok(false);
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
    matches.sort_by_key(|node| {
        (
            &node.properties.file_path,
            node.properties.start_line,
            &node.id,
        )
    });
    let comment_list = page_list_fingerprint(
        list_fingerprint(matches.iter().map(|node| node.id.as_str())),
        limit,
        offset_requested,
    );
    check_list_id(list_id, &comment_list, offset_requested)?;
    if offset_requested && offset >= matches.len() {
        println!("No results for '{query}' at offset {offset}.");
        return Ok(true);
    }
    if offset_requested {
        println!(
            "Indexed comments: {} match(es) — offset {offset}.",
            matches.len()
        );
    } else {
        println!(
            "Indexed comments: {} match(es) — page {page}.",
            matches.len()
        );
    }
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
            println!(
                "page suivante : --offset {} --list-id {comment_list}",
                offset + limit
            );
        } else {
            println!("Next page: --page {} --list-id {comment_list}", page + 1);
        }
    }
    Ok(true)
}

/// Fingerprint of a complete ordered result list; pages of one walk share it.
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

/// A page number only identifies an offset together with its page size.
/// Offset walks already specify the absolute start and can change page size.
fn page_list_fingerprint(list_id: String, page_size: usize, offset_requested: bool) -> String {
    if offset_requested {
        list_id
    } else {
        list_fingerprint([list_id, format!("page-size:{page_size}")])
    }
}

/// Refuse a page that would not continue the walk announced by `--list-id`.
fn check_list_id(
    expected: Option<&str>,
    actual: &str,
    offset_requested: bool,
) -> anyhow::Result<()> {
    match expected {
        Some(expected) if expected != actual => {
            let restart = if offset_requested {
                "--offset 0"
            } else {
                "--page 1"
            };
            anyhow::bail!(
                "La liste de résultats a changé depuis la page précédente ou la taille de page diffère (--list-id {expected}, liste actuelle {actual}) : reprendre à {restart}."
            )
        }
        _ => Ok(()),
    }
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

struct CallerPage<'a> {
    window: (usize, usize),
    page: usize,
    compact: bool,
    offset_requested: bool,
    list_id: &'a str,
}

fn print_callers(repo: &Path, symbol: &str, callers: &[&GraphNode], paging: CallerPage<'_>) {
    let CallerPage {
        window,
        page,
        compact,
        offset_requested,
        list_id,
    } = paging;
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
            println!(
                "page suivante : --offset {} --list-id {list_id}",
                window.0 + window.1
            );
        } else {
            println!("Next page: --page {} --list-id {list_id}", page + 1);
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

/// Characters of a trimmed source line that a result shows as its excerpt.
const EXCERPT_CHARS: usize = 120;

fn source_excerpt(repo: &Path, file_path: &str, line: Option<u32>) -> Option<String> {
    Some(
        source_line(repo, file_path, line)?
            .chars()
            .take(EXCERPT_CHARS)
            .collect(),
    )
}

/// The whole trimmed source line that `source_excerpt` cuts.
fn source_line(repo: &Path, file_path: &str, line: Option<u32>) -> Option<String> {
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
    Some(text.trim().to_string())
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

/// A File row and a live declaration on the same line have the same excerpt.
/// If the declaration's name occurs on both sides of the excerpt boundary,
/// keep all live declarations on that line and remove the duplicate File row.
/// This retains both the symbol names and the source evidence without guessing
/// whether the visible occurrence was the declaration or a use.
fn coalesce_ambiguous_file_rows(
    live: &[Candidate],
    listed: &mut Vec<Candidate>,
    file_line: impl Fn(&Candidate) -> Option<String>,
) {
    listed.retain(|file| {
        if file.label != "File" || file.start_line.is_none() {
            return true;
        }
        let Some(line) = file_line(file) else {
            return true;
        };
        !live.iter().any(|declaration| {
            declaration.file_path == file.file_path
                && declaration.start_line == file.start_line
                && excerpt_has_split_occurrences(&line, &declaration.name)
        })
    });
}

/// True when whole occurrences of a name lie on both sides of the excerpt.
fn excerpt_has_split_occurrences(line: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let identifier = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$';
    let mut visible = false;
    let mut outside = false;
    for (at, _) in line.match_indices(name) {
        if line[..at].chars().next_back().is_some_and(identifier)
            || line[at + name.len()..]
                .chars()
                .next()
                .is_some_and(identifier)
        {
            continue;
        }
        if line[..at + name.len()].chars().count() <= EXCERPT_CHARS {
            visible = true;
        } else {
            outside = true;
        }
    }
    visible && outside
}

/// Drop the declarations read from current sources that `listed` already
/// shows. An indexed row shows the same declaration when it has the same
/// file, start line and name; labels and end lines differ between the two
/// readings, so they are not compared. Each indexed row absorbs at most one
/// live line, so declarations sharing a name on other lines stay. A File line
/// of the marker scan shows only the first `EXCERPT_CHARS` characters of the
/// source line `file_line` gives for it: it absorbs a live declaration starting
/// on its line only when that excerpt surely shows the declaration (see
/// `excerpt_shows`). Without a line, it absorbs nothing.
fn drop_listed_declarations(
    live: &mut Vec<Candidate>,
    listed: &[Candidate],
    file_line: impl Fn(&Candidate) -> Option<String>,
) {
    if live.is_empty() {
        return;
    }
    let key = |c: &Candidate| (c.file_path.clone(), c.start_line, c.name.clone());
    let mut remaining: std::collections::HashMap<_, usize> =
        live.iter().map(|c| (key(c), 0)).collect();
    let mut file_lines: std::collections::HashMap<_, Vec<String>> =
        std::collections::HashMap::new();
    for candidate in listed {
        if candidate.label == "File" {
            let on_a_live_line = candidate.start_line.is_some()
                && live.iter().any(|c| {
                    c.file_path == candidate.file_path && c.start_line == candidate.start_line
                });
            if let Some(text) = on_a_live_line.then(|| file_line(candidate)).flatten() {
                file_lines
                    .entry((candidate.file_path.as_str(), candidate.start_line))
                    .or_default()
                    .push(text);
            }
        } else if let Some(count) = remaining.get_mut(&key(candidate)) {
            *count += 1;
        }
    }
    live.retain(|c| {
        if file_lines
            .get(&(c.file_path.as_str(), c.start_line))
            .is_some_and(|lines| lines.iter().any(|line| excerpt_shows(line, &c.name)))
        {
            return false;
        }
        match remaining.get_mut(&key(c)) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        }
    });
}

/// Whether the excerpt of `line` (its first `EXCERPT_CHARS` characters) shows
/// the declaration of `name` that starts on this line. The declaration is one
/// of the occurrences of `name` as a whole identifier of the line, but which
/// one is unknown: a use can come first (`const A = helper; … function
/// helper`). So every such occurrence must end within the excerpt. An
/// occurrence inside a longer identifier does not count (`old_name_v2` does
/// not show `old_name`), nor does a longer identifier the excerpt cuts
/// (`run_job` cut from `run_jobs` does not show `run_job`).
fn excerpt_shows(line: &str, name: &str) -> bool {
    let identifier = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$';
    let mut ends = line
        .match_indices(name)
        .filter(|(at, _)| {
            !line[..*at].chars().next_back().is_some_and(identifier)
                && !line[at + name.len()..]
                    .chars()
                    .next()
                    .is_some_and(identifier)
        })
        .map(|(at, _)| line[..at + name.len()].chars().count())
        .peekable();
    !name.is_empty() && ends.peek().is_some() && ends.all(|end| end <= EXCERPT_CHARS)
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
        || path.ends_with("_test.rt")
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
        ".rs", ".rt", ".cs", ".ts", ".tsx", ".js", ".mjs", ".cjs", ".jsx", ".py", ".go", ".java",
        ".cpp", ".c", ".h",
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
    fn every_page_of_a_walk_ranks_the_same_pool() {
        // The hybrid fusion is cut to this pool (with or without embeddings),
        // so a pool that grew with the page number changed the list itself.
        for (limit, nodes) in [(10, 9_000), (5, 9_000), (50, 12)] {
            let pools: Vec<_> = (1..=4)
                .map(|page| {
                    let (_, page_size, _) = page_window(page, limit, None).unwrap();
                    (
                        candidate_pool(page_size, false, true, false, nodes),
                        candidate_pool(page_size, false, false, false, nodes),
                    )
                })
                .collect();
            assert!(pools.windows(2).all(|pair| pair[0] == pair[1]), "{pools:?}");
            assert_eq!(pools[0], ((limit + 1).max(RERANK_CANDIDATE_POOL), 5000));
        }
        assert_eq!(candidate_pool(10, true, true, false, 9_000), 9_000);
        assert_eq!(candidate_pool(10, true, false, false, 9_000), 9_000);
        // A query that may list declarations ranks every match, with or
        // without offset; fusion and reranking keep their bounded head.
        assert_eq!(candidate_pool(10, false, false, true, 9_000), 9_000);
        assert_eq!(
            candidate_pool(10, false, true, true, 9_000),
            RERANK_CANDIDATE_POOL
        );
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

    #[test]
    fn live_declarations_drop_when_already_listed() {
        let row = |label: &str, name: &str, line: u32, end: u32| Candidate {
            node_id: format!("{label}:src/a.ts:{name}"),
            name: name.to_string(),
            label: label.to_string(),
            file_path: "src/a.ts".to_string(),
            start_line: Some(line),
            end_line: Some(end),
            score: 0.0,
            rank: 0,
            snippet: None,
        };
        // Two `same` declarations on line 1 (minified code), others on lines
        // 4, 6 and 8. Listed: one indexed `same` on line 1, an indexed `same`
        // on line 6 with another range, a marker File line on line 4 whose
        // excerpt shows both declarations of that line.
        let mut live = vec![
            row("Source", "same", 1, 1),
            row("Source", "same", 1, 1),
            row("Source", "same", 4, 4),
            row("Source", "other", 4, 4),
            row("Source", "same", 6, 6),
            row("Source", "same", 8, 8),
        ];
        let listed = vec![
            row("Function", "same", 1, 3),
            row("File", "a.ts", 4, 4),
            row("Method", "same", 6, 9),
            row("Function", "different", 8, 8),
        ];
        drop_listed_declarations(&mut live, &listed, |file| {
            (file.start_line == Some(4)).then(|| "const same = 1, other = 2;".to_string())
        });
        assert_eq!(
            live.iter()
                .map(|c| (c.start_line, c.name.as_str()))
                .collect::<Vec<_>>(),
            vec![(Some(1), "same"), (Some(8), "same")]
        );
    }

    #[test]
    fn live_declarations_stay_when_the_file_excerpt_omits_them() {
        let row = |label: &str, name: &str, line: u32| Candidate {
            node_id: format!("{label}:src/a.ts:{name}"),
            name: name.to_string(),
            label: label.to_string(),
            file_path: "src/a.ts".to_string(),
            start_line: Some(line),
            end_line: Some(line),
            score: 0.0,
            rank: 0,
            snippet: None,
        };
        // The excerpt of line 1 ends before `target_feature`; line 2 shows
        // `old_name` only inside a longer identifier; line 3 has no readable
        // text; the excerpt of line 4 ends with `run_job`, cut from `run_jobs`;
        // the excerpt of line 5 shows `helper_fn` used, declared further on;
        // line 6 shows both the use and the declaration of `w_fn`.
        let mut live = vec![
            row("Source", "START_MARKER", 1),
            row("Source", "target_feature", 1),
            row("Source", "old_name", 2),
            row("Source", "$el", 2),
            row("Source", "unread", 3),
            row("Source", "TR_MARKER", 4),
            row("Source", "run_job", 4),
            row("Source", "helper_fn", 5),
            row("Source", "w_fn", 6),
        ];
        let listed = vec![
            row("File", "a.ts", 1),
            row("File", "a.ts", 2),
            row("File", "a.ts", 3),
            row("File", "a.ts", 4),
            row("File", "a.ts", 5),
            row("File", "a.ts", 6),
        ];
        let minified = format!(
            "export const START_MARKER = \"{}\"; export function target_feature() {{}}",
            "x".repeat(230)
        );
        let cut = format!(
            "export const TR_MARKER = \"{}\"; export function run_jobs() {{}} {}",
            "z".repeat(68),
            "export function run_job() {}"
        );
        let used = format!(
            "export const U_MARKER = helper_fn; const pad = \"{}\"; {}",
            "z".repeat(100),
            "export function helper_fn() {}"
        );
        drop_listed_declarations(&mut live, &listed, |file| match file.start_line {
            Some(1) => Some(minified.clone()),
            Some(2) => Some("let $el = old_name_v2;".to_string()),
            Some(4) => Some(cut.clone()),
            Some(5) => Some(used.clone()),
            Some(6) => Some("const W_MARKER = w_fn; function w_fn() {}".to_string()),
            _ => None,
        });
        assert_eq!(
            live.iter()
                .map(|c| (c.start_line, c.name.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (Some(1), "target_feature"),
                (Some(2), "old_name"),
                (Some(3), "unread"),
                (Some(4), "run_job"),
                (Some(5), "helper_fn")
            ]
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
    resolve_repo_path_with(repo, &super::utils::session_storage()?)
}

pub fn resolve_repo_path_with(
    repo: Option<&str>,
    storage: &IndexStorage,
) -> anyhow::Result<PathBuf> {
    Ok(storage.resolve_repo_root(&repo_start(repo)?))
}

pub(super) fn repo_start(repo: Option<&str>) -> anyhow::Result<PathBuf> {
    Ok(match repo {
        Some(r) => {
            let p = Path::new(r);
            p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
        }
        None => std::env::current_dir()?,
    })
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
