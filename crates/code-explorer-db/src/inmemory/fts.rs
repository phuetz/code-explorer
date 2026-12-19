//! In-memory full-text search index with BM25 scoring.

use std::collections::{HashMap, HashSet};
use unicode_normalization_alignments::{char::is_combining_mark, UnicodeNormalization};

use code_explorer_core::graph::types::NodeLabel;
use code_explorer_core::graph::KnowledgeGraph;

/// BM25 tuning constants.
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;

/// Labels that are indexed for full-text search.
const FTS_LABELS: &[NodeLabel] = &[
    NodeLabel::Function,
    NodeLabel::Class,
    NodeLabel::Method,
    NodeLabel::Interface,
    NodeLabel::File,
    NodeLabel::Struct,
    NodeLabel::Trait,
    NodeLabel::Enum,
    NodeLabel::Variable,
    NodeLabel::Const,
    NodeLabel::Property,
    NodeLabel::Type,
    NodeLabel::Module,
    NodeLabel::Route,
    NodeLabel::Tool,
    NodeLabel::ApiEndpoint,
    NodeLabel::CodeElement,
    // Annotations (e.g. Java annotations, Rattle contract/ghost clauses).
    NodeLabel::Annotation,
    // Prose: a Markdown/rst heading is the searchable symbol of a document.
    NodeLabel::Section,
    // ASP.NET MVC searchable labels
    NodeLabel::Controller,
    NodeLabel::ControllerAction,
    NodeLabel::View,
    NodeLabel::ScriptFile,
    NodeLabel::UiComponent,
    NodeLabel::Service,
    NodeLabel::Repository,
    NodeLabel::ExternalService,
];

/// A single FTS search result.
#[derive(Debug, Clone)]
pub struct FtsResult {
    pub node_id: String,
    pub score: f64,
    pub name: String,
    pub file_path: String,
    pub label: String,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
}

/// In-memory inverted index with BM25 scoring.
pub struct FtsIndex {
    /// term -> Vec<(node_id, term_frequency)>
    inverted: HashMap<String, Vec<(String, u32)>>,
    /// node_id -> document length (number of tokens)
    doc_lengths: HashMap<String, u32>,
    /// Total number of indexed documents.
    doc_count: usize,
    /// Average document length across the corpus.
    avg_doc_len: f64,
}

impl FtsIndex {
    /// Create an empty FTS index.
    pub fn new() -> Self {
        Self {
            inverted: HashMap::new(),
            doc_lengths: HashMap::new(),
            doc_count: 0,
            avg_doc_len: 0.0,
        }
    }

    /// Build an FTS index from a `KnowledgeGraph`.
    ///
    /// Indexes the `name` and `file_path` properties for nodes whose labels
    /// are in `FTS_LABELS`.
    pub fn build(graph: &KnowledgeGraph) -> Self {
        let mut inverted: HashMap<String, Vec<(String, u32)>> = HashMap::new();
        let mut doc_lengths: HashMap<String, u32> = HashMap::new();
        let mut doc_count: usize = 0;
        let mut total_tokens: usize = 0;

        for node in graph.iter_nodes() {
            if !FTS_LABELS.contains(&node.label) {
                continue;
            }

            // Build document text from name + file_path + optional description
            let mut text = format!("{} {}", node.properties.name, node.properties.file_path);
            if let Some(ref desc) = node.properties.description {
                text.push(' ');
                text.push_str(desc);
            }
            let tokens = tokenize(&text);
            let doc_len = tokens.len() as u32;

            doc_lengths.insert(node.id.clone(), doc_len);
            doc_count += 1;
            total_tokens += tokens.len();

            // Count term frequencies for this document
            let mut tf_map: HashMap<&str, u32> = HashMap::new();
            for token in &tokens {
                *tf_map.entry(token.as_str()).or_insert(0) += 1;
            }

            for (term, tf) in tf_map {
                inverted
                    .entry(term.to_string())
                    .or_default()
                    .push((node.id.clone(), tf));
            }
        }

        let avg_doc_len = if doc_count > 0 {
            (total_tokens as f64 / doc_count as f64).max(1.0)
        } else {
            1.0
        };

        Self {
            inverted,
            doc_lengths,
            doc_count,
            avg_doc_len,
        }
    }

    /// Search the index with a query string.
    ///
    /// `table_filter` can be a label name (e.g. `"Function"`) to restrict results.
    /// Returns up to `limit` results sorted by BM25 score descending.
    pub fn search(
        &self,
        graph: &KnowledgeGraph,
        query: &str,
        table_filter: Option<&str>,
        limit: usize,
    ) -> Vec<FtsResult> {
        self.search_with_file_type(graph, query, table_filter, None, limit)
    }

    /// Search with an optional source extension (for example `rs`, `.ts`, `cs`).
    pub fn search_with_file_type(
        &self,
        graph: &KnowledgeGraph,
        query: &str,
        table_filter: Option<&str>,
        file_type: Option<&str>,
        limit: usize,
    ) -> Vec<FtsResult> {
        self.search_with_options(graph, query, table_filter, file_type, limit, false)
    }

    /// Search with the optional third-party path penalty disabled.
    pub fn search_with_options(
        &self,
        graph: &KnowledgeGraph,
        query: &str,
        table_filter: Option<&str>,
        file_type: Option<&str>,
        limit: usize,
        include_third_party: bool,
    ) -> Vec<FtsResult> {
        let symbol = trim_symbol(query);
        let single_identifier = !symbol.is_empty()
            && symbol
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
        let raw_tokens = tokenize_query(if single_identifier { symbol } else { query });
        // Natural questions often inflect identifiers: "converted" vs Convert,
        // "parsed" vs Parse. Only use a base form actually present in this
        // index, and preserve exact one-token symbol lookups.
        let indexed = |token: &str| {
            if raw_tokens.len() > 1 {
                self.indexed_form(token)
            } else {
                token.to_string()
            }
        };
        let mut query_tokens: Vec<String> = raw_tokens.iter().map(|token| indexed(token)).collect();
        query_tokens.sort();
        query_tokens.dedup();
        if query_tokens.is_empty() {
            return Vec::new();
        }

        // Accumulate BM25 scores per document
        let mut scores: HashMap<&str, f64> = HashMap::new();
        let mut matched_terms: HashMap<&str, usize> = HashMap::new();
        // A compound identifier (camelCase, snake_case, digits) matches its
        // whole token or all of its parts, otherwise unrelated symbols leak
        // into results. Whole and parts are told apart before inflection:
        // `parseFiles` keeps `parseFile` (whole) and `parse_files` (parts).
        let compound = single_identifier && raw_tokens.len() > 1;
        let whole_raw = symbol.to_lowercase();
        let whole = indexed(&whole_raw);
        let parts: HashSet<String> = raw_tokens
            .iter()
            .filter(|token| **token != whole_raw)
            .map(|token| indexed(token))
            .collect();
        let mut matched_parts: HashMap<&str, usize> = HashMap::new();
        let mut matched_whole: HashSet<&str> = HashSet::new();

        for token in &query_tokens {
            if let Some(postings) = self.inverted.get(token.as_str()) {
                let df = postings.len() as f64;
                let idf = ((self.doc_count as f64 - df + 0.5) / (df + 0.5) + 1.0)
                    .ln()
                    .max(0.0);

                for (doc_id, tf) in postings {
                    let doc_len = *self.doc_lengths.get(doc_id.as_str()).unwrap_or(&1) as f64;
                    let tf_f = *tf as f64;
                    let numerator = tf_f * (BM25_K1 + 1.0);
                    let denominator =
                        tf_f + BM25_K1 * (1.0 - BM25_B + BM25_B * doc_len / self.avg_doc_len);
                    let bm25 = idf * numerator / denominator;

                    *scores.entry(doc_id.as_str()).or_insert(0.0) += bm25;
                    *matched_terms.entry(doc_id.as_str()).or_insert(0) += 1;
                    if compound {
                        if *token == whole {
                            matched_whole.insert(doc_id.as_str());
                        }
                        if parts.contains(token) {
                            *matched_parts.entry(doc_id.as_str()).or_insert(0) += 1;
                        }
                    }
                }
            }
        }

        // Apply relevance weighting (path + label) BEFORE sorting, then sort.
        // We look up every candidate node once to read its label + file_path —
        // O(n) cost, n = distinct docs that matched any query term.
        let mut weighted: Vec<_> = scores
            .into_iter()
            .filter_map(|(node_id, score)| {
                let node = graph.get_node(node_id)?;
                if compound
                    && !matched_whole.contains(node_id)
                    && matched_parts.get(node_id).copied().unwrap_or(0) < parts.len()
                {
                    return None;
                }
                // Apply table filter early so we don't weight nodes we'll drop.
                if let Some(filter) = table_filter {
                    if node.label.as_str() != filter {
                        return None;
                    }
                }
                if let Some(extension) = file_type {
                    let extension = extension.trim_start_matches('.');
                    if extension.is_empty()
                        || !node
                            .properties
                            .file_path
                            .to_ascii_lowercase()
                            .ends_with(&format!(".{}", extension.to_ascii_lowercase()))
                    {
                        return None;
                    }
                }
                let weighted_score = score
                    * (matched_terms.get(node_id).copied().unwrap_or(0) as f64
                        / query_tokens.len() as f64)
                        .powi(2)
                    * {
                        let weight = path_weight(&node.properties.file_path);
                        if include_third_party && weight == 0.1 {
                            1.0
                        } else {
                            weight
                        }
                    }
                    * test_intent_weight(&node.properties.file_path, &query_tokens)
                    * label_weight(node.label)
                    * entry_intent_weight(node, &query_tokens);
                let exact = is_exact_name(&node.properties.name, symbol);
                Some((node_id, weighted_score, node, exact))
            })
            .collect();

        // The exact name always ranks first. A compound identifier that names
        // an existing symbol also drops the symbols sharing only its parts; a
        // plain word such as `config` keeps `loadConfig` behind `config`.
        // Respect the filters applied above.
        if compound && weighted.iter().any(|(.., exact)| *exact) {
            weighted.retain(|(.., exact)| *exact);
        }

        weighted.sort_by(|a, b| {
            b.3.cmp(&a.3).then_with(|| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.2.properties.file_path.cmp(&b.2.properties.file_path))
                    .then_with(|| a.0.cmp(b.0))
            })
        });

        weighted
            .into_iter()
            .take(limit)
            .map(|(node_id, score, node, _)| FtsResult {
                node_id: node_id.to_string(),
                score,
                name: node.properties.name.clone(),
                file_path: node.properties.file_path.clone(),
                label: node.label.as_str().to_string(),
                start_line: node.properties.start_line,
                end_line: node.properties.end_line,
            })
            .collect()
    }

    /// Base form of an inflected query word, when only that form is indexed.
    fn indexed_form(&self, token: &str) -> String {
        if !self.inverted.contains_key(token) {
            let base = token.strip_suffix("ed").or_else(|| token.strip_suffix('s'));
            if let Some(base) = base.filter(|base| base.len() >= 3) {
                if self.inverted.contains_key(base) {
                    return base.to_string();
                }
                let restored_e = format!("{base}e");
                if self.inverted.contains_key(&restored_e) {
                    return restored_e;
                }
            }
        }
        token.to_string()
    }
}

/// Strip the punctuation and quotes pasted around a symbol:
/// `"HTTPServer"`, `HTTPServer()`, `server;`.
fn trim_symbol(text: &str) -> &str {
    text.trim_matches(|c: char| !c.is_alphanumeric() && c != '_')
}

/// True when `name` is the symbol typed in `query`, ignoring the punctuation
/// around it and Unicode case (`FORÊT` names `Forêt`).
pub fn is_exact_name(name: &str, query: &str) -> bool {
    let (name, query) = (trim_symbol(name), trim_symbol(query));
    !query.is_empty()
        && name
            .chars()
            .flat_map(char::to_lowercase)
            .eq(query.chars().flat_map(char::to_lowercase))
}

/// Whether all requested terms are words of the symbol name itself.
///
/// A term matches a name token, or its own pieces follow each other in the
/// same order in the name (`v2` and `sha256` in `computeV2Sha256`, read as
/// `compute`, `v`, `2`, `sha`, `256`; not in `computeV256Sha2`). A regular
/// plural `s` is ignored on either side (`engine` in `render_engines`).
pub fn name_contains_terms(name: &str, terms: &[&str]) -> bool {
    let tokens = tokenize(name);
    let pieces = ordered_pieces(name);
    terms.iter().all(|term| {
        let term = trim_symbol(term);
        let parts = ordered_pieces(term);
        let whole = normalize_token(term);
        !parts.is_empty()
            && (tokens.iter().any(|token| same_word(token, &whole))
                || parts.len() > 1
                    && pieces.windows(parts.len()).any(|window| {
                        window
                            .iter()
                            .zip(&parts)
                            .all(|(piece, part)| same_word(piece, part))
                    }))
    })
}

/// Equal words, or the same word with a regular plural `s` on one side.
fn same_word(a: &str, b: &str) -> bool {
    let singular = |longer: &str, shorter: &str| {
        shorter.chars().count() >= 3 && longer.strip_suffix('s') == Some(shorter)
    };
    a == b || singular(a, b) || singular(b, a)
}

/// Candidates read before a lexical ranking pass reorders them, for a query
/// that cannot list declarations by name (see [`may_list_symbols`]).
pub const LEXICAL_CANDIDATE_POOL: usize = 5000;

/// Whether `query` may enumerate declarations by their exact names.
///
/// Such a query is ranked on every match, not on a bounded head: a named
/// declaration, or one covering every term, can score below thousands of
/// rows from a file named after the terms, and the first page must not
/// depend on whether the caller asked for an offset.
pub fn may_list_symbols(query: &str) -> bool {
    query.split_whitespace().nth(1).is_some() && !asks_for_files(query)
}

/// Whether the question asks for files rather than declarations.
pub fn asks_for_files(query: &str) -> bool {
    query
        .to_ascii_lowercase()
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .any(|word| matches!(word, "fichier" | "fichiers" | "file" | "files"))
}

/// Terms of a lexical query that enumerates declarations by their exact names
/// (`Config Schema`), or `None`. `eligible` gives `(label, name)` of each row
/// allowed to contribute to the promotion.
pub fn listed_symbol_terms<'q>(query: &'q str, eligible: &[(&str, &str)]) -> Option<Vec<&'q str>> {
    let terms: Vec<&str> = query.split_whitespace().collect();
    (terms.len() > 1
        && !asks_for_files(query)
        && terms
            .iter()
            .all(|term| eligible.iter().any(|row| is_listed_symbol(*row, &[*term]))))
    .then_some(terms)
}

/// A declaration, not a file, named exactly like one of `terms`.
pub fn is_listed_symbol((label, name): (&str, &str), terms: &[&str]) -> bool {
    label != "File" && terms.iter().any(|term| is_exact_name(name, term))
}

/// Whether the declarations named by `terms` must rank before the other rows.
///
/// `eligible` is in result order. A file near the top can take a slot from a
/// named declaration, and identifier-shaped terms name declarations. An
/// eligible declaration whose own name covers every term keeps the usual ranking.
pub fn promote_listed_symbols(terms: &[&str], eligible: &[(&str, &str)]) -> bool {
    (eligible
        .iter()
        .take(terms.len())
        .any(|(label, _)| *label == "File")
        || terms.iter().all(|term| {
            let term = trim_symbol(term);
            term.contains('_') || term.chars().skip(1).any(char::is_uppercase)
        }))
        && !eligible
            .iter()
            .any(|(label, name)| *label != "File" && name_contains_terms(name, terms))
}

/// The query rule of the CLI applied to an index-only result list (MCP).
///
/// When the query enumerates declarations, they rank first under the same
/// conditions as `code-explorer query`. Third-party rows keep their lexical
/// priority and only project rows participate in named-declaration promotion.
pub fn rank_listed_symbols(
    results: &mut [FtsResult],
    query: &str,
    mut third_party: impl FnMut(&str) -> bool,
) {
    let eligible: Vec<_> = results
        .iter()
        .filter(|r| !third_party(&r.file_path))
        .map(|r| (r.label.as_str(), r.name.as_str()))
        .collect();
    let Some(terms) = listed_symbol_terms(query, &eligible) else {
        return;
    };
    if !promote_listed_symbols(&terms, &eligible) {
        return;
    }
    results.sort_by_cached_key(|r| {
        !(is_exact_name(&r.name, query)
            || is_listed_symbol((r.label.as_str(), r.name.as_str()), &terms)
                && !third_party(&r.file_path))
    });
}

/// Favor a declared CLI branch when the question names that command and asks
/// about CLI dispatch. Generic function names can otherwise bury the entry.
fn entry_intent_weight(
    node: &code_explorer_core::graph::types::GraphNode,
    tokens: &[String],
) -> f64 {
    if node.label != NodeLabel::CodeElement
        || !matches!(
            node.properties.framework.as_deref(),
            Some("clap" | "commander")
        )
        || !tokens.iter().any(|token| {
            matches!(
                token.as_str(),
                "cli" | "commande" | "command" | "dispatch" | "dispatché"
            )
        })
    {
        return 1.0;
    }
    let command = node
        .properties
        .name
        .strip_prefix("Commands::")
        .unwrap_or(&node.properties.name);
    let parts = tokenize(command);
    if !parts.is_empty() && parts.iter().all(|part| tokens.contains(part)) {
        20.0
    } else {
        1.0
    }
}

/// Deprioritize minified assets and third-party library bundles so business
/// code wins over `jquery-ui.min.js` on generic queries. Returns a multiplier
/// in `[0.1, 1.0]`.
///
/// Exposed so callers that score nodes outside `FtsIndex::search` (e.g.
/// `chat::search_relevant_context`'s name-match pass) can apply the same
/// penalty consistently.
pub fn path_weight(file_path: &str) -> f64 {
    let lc = file_path.to_ascii_lowercase();

    // Substring patterns — anywhere in the path. Good for file-extension
    // markers and fragment matches.
    const SUBSTRING_PENALIZE: &[&str] = &[
        // Minified assets
        ".min.js",
        ".min.css",
        ".min.map",
        "-min.js",
        "-min.css",
        // Visual Studio doc-comment stubs
        "-vsdoc.js",
        ".vsdoc.js",
        // Generated sources (EF6, designer, XAML-gen)
        ".designer.cs",
        ".g.cs",
        ".g.i.cs",
        // Common third-party script bundles (match both fragments and prefix dirs)
        "scripts/jquery",
        "scripts/knockout",
        "scripts/kendo",
        "scripts/telerik",
        "scripts/angular",
        "scripts/bootstrap",
        "scripts/modernizr",
        "scripts/moment",
        "scripts/history",
    ];
    if SUBSTRING_PENALIZE.iter().any(|p| lc.contains(p)) {
        return 0.1;
    }

    // Directory-name patterns — must match a full path component (split on
    // `/` or `\`), so `mypackages/` doesn't trigger the `packages` rule.
    const DIR_PENALIZE: &[&str] = &[
        "packages",
        "node_modules",
        "bower_components",
        "vendor",
        "obj",
        "bin",
    ];
    let is_sep = |c: char| c == '/' || c == '\\';
    if lc.split(is_sep).any(|comp| DIR_PENALIZE.contains(&comp)) {
        return 0.1;
    }

    // Special case: `wwwroot/lib/` third-party drop (ASP.NET static assets).
    if lc.contains("wwwroot/lib/") || lc.contains("wwwroot\\lib\\") {
        return 0.1;
    }

    if is_test_file(&lc) {
        return 0.3;
    }

    1.0
}

fn is_test_file(path: &str) -> bool {
    path.split(['/', '\\'])
        .any(|part| matches!(part, "test" | "tests" | "__tests__"))
        || path.ends_with("tests.cs")
        || path.ends_with("test.cs")
        || path.ends_with("_test.rs")
        || path.ends_with("_test.go")
        || path.contains(".test.")
        || path.contains(".spec.")
}

fn test_intent_weight(path: &str, tokens: &[String]) -> f64 {
    if is_test_file(&path.to_ascii_lowercase())
        && tokens.iter().any(|token| {
            matches!(
                token.as_str(),
                "test" | "tests" | "testing" | "tested" | "spec" | "specs"
            )
        })
    {
        4.0
    } else {
        1.0
    }
}

/// Boost business-logic labels (Controller, Service, Method, Class…) over
/// meta-nodes that often win BM25 purely through name-token frequency
/// (ScriptFile, Import, ExternalService).
fn label_weight(label: NodeLabel) -> f64 {
    match label {
        // Core domain code
        NodeLabel::Class
        | NodeLabel::Method
        | NodeLabel::Function
        | NodeLabel::Constructor
        | NodeLabel::Interface
        | NodeLabel::Controller
        | NodeLabel::ControllerAction
        | NodeLabel::Service
        | NodeLabel::Repository
        | NodeLabel::Route => 1.5,
        // Constants and properties: searchable, but rank below callable/type definitions
        NodeLabel::Const | NodeLabel::Property => 0.8,
        // Noisy / lightweight
        NodeLabel::ScriptFile
        | NodeLabel::Import
        | NodeLabel::ExternalService
        | NodeLabel::UiComponent => 0.4,
        _ => 1.0,
    }
}

impl Default for FtsIndex {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_token(value: &str) -> String {
    if value.is_ascii() {
        return value.to_ascii_lowercase();
    }
    value
        .nfd()
        .filter_map(|(ch, _)| (!is_combining_mark(ch)).then_some(ch))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Index complete identifiers as well as their constituent words.
fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for identifier in text
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|s| !s.is_empty())
    {
        tokens.push(normalize_token(identifier));
        for word in identifier.split(['_', '-']).filter(|s| !s.is_empty()) {
            if word != identifier {
                tokens.push(normalize_token(word));
            }
            let pieces = word_pieces(word);
            if pieces.len() > 1 {
                tokens.extend(pieces.into_iter().map(normalize_token));
            }
        }
    }
    tokens
}

/// Pieces of one word, split at case changes and letter/digit boundaries:
/// `computeV2Sha256` gives `compute`, `V`, `2`, `Sha`, `256`.
fn word_pieces(word: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = word.char_indices().collect();
    let mut pieces = Vec::new();
    let mut start = 0;
    for i in 1..chars.len() {
        let prev = chars[i - 1].1;
        let current = chars[i].1;
        let next = chars.get(i + 1).map(|c| c.1);
        let boundary = (prev.is_lowercase() && current.is_uppercase())
            || (prev.is_uppercase()
                && current.is_uppercase()
                && next.is_some_and(char::is_lowercase))
            || (prev.is_numeric() != current.is_numeric());
        if boundary {
            pieces.push(&word[start..chars[i].0]);
            start = chars[i].0;
        }
    }
    if !word.is_empty() {
        pieces.push(&word[start..]);
    }
    pieces
}

/// The finest pieces of `text`, in order: words split at punctuation, `_`,
/// `-`, case changes and letter/digit boundaries.
fn ordered_pieces(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .flat_map(word_pieces)
        .map(normalize_token)
        .collect()
}

/// Filter question scaffolding only for multi-word queries.
fn tokenize_query(text: &str) -> Vec<String> {
    let words = text
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|s| !s.is_empty())
        .count();
    let mut tokens = tokenize(text);
    if words > 1 {
        tokens.retain(|token| !is_query_stopword(token));
    }
    tokens.sort();
    tokens.dedup();
    tokens
}

fn is_query_stopword(token: &str) -> bool {
    matches!(
        token,
        "a" | "an"
            | "the"
            | "and"
            | "or"
            | "of"
            | "in"
            | "on"
            | "at"
            | "to"
            | "for"
            | "from"
            | "with"
            | "by"
            | "as"
            | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "being"
            | "do"
            | "does"
            | "did"
            | "how"
            | "what"
            | "which"
            | "where"
            | "when"
            | "why"
            | "who"
            | "can"
            | "could"
            | "would"
            | "should"
            | "will"
            | "we"
            | "i"
            | "you"
            | "it"
            | "its"
            | "this"
            | "that"
            | "these"
            | "those"
            | "le"
            | "la"
            | "les"
            | "l"
            | "un"
            | "une"
            | "des"
            | "du"
            | "de"
            | "d"
            | "à"
            | "au"
            | "aux"
            | "et"
            | "ou"
            | "où"
            | "est"
            | "sont"
            | "été"
            | "être"
            | "dans"
            | "sur"
            | "sous"
            | "pour"
            | "par"
            | "avec"
            | "sans"
            | "ce"
            | "cet"
            | "cette"
            | "ces"
            | "c"
            | "quel"
            | "quelle"
            | "quels"
            | "quelles"
            | "que"
            | "qu"
            | "qui"
            | "quoi"
            | "comment"
            | "quand"
            | "pourquoi"
            | "je"
            | "tu"
            | "il"
            | "elle"
            | "nous"
            | "vous"
            | "ils"
            | "elles"
            | "fait"
            | "faire"
            | "peut"
            | "peux"
    )
}

/// Extract an indexed label from FTS table names like `"fts_Function"`.
/// Unknown labels and labels without an FTS index are rejected.
pub fn parse_fts_table_filter(table_name: &str) -> Option<String> {
    table_name
        .strip_prefix("fts_")
        .and_then(NodeLabel::from_str_label)
        .filter(|label| FTS_LABELS.contains(label))
        .map(|label| label.as_str().to_string())
}

/// Convert an `FtsResult` to a `serde_json::Value` row.
///
/// Field names are camelCase to match the Cypher RETURN aliases used by
/// `code-explorer-search::bm25::build_fts_query` (`nodeId`, `filePath`, etc.).
/// Previously this used `node_id` (snake_case) which silently broke the
/// `parse_fts_row` consumer in bm25.rs — every BM25SearchResult from the
/// in-memory backend had an empty `node_id` string, breaking downstream
/// node lookups and the RRF hybrid merge keying.
pub fn fts_result_to_json(r: &FtsResult) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    map.insert(
        "nodeId".to_string(),
        serde_json::Value::String(r.node_id.clone()),
    );
    map.insert("score".to_string(), serde_json::json!(r.score));
    map.insert(
        "name".to_string(),
        serde_json::Value::String(r.name.clone()),
    );
    map.insert(
        "filePath".to_string(),
        serde_json::Value::String(r.file_path.clone()),
    );
    map.insert(
        "label".to_string(),
        serde_json::Value::String(r.label.clone()),
    );
    if let Some(sl) = r.start_line {
        map.insert("startLine".to_string(), serde_json::json!(sl));
    }
    if let Some(el) = r.end_line {
        map.insert("endLine".to_string(), serde_json::json!(el));
    }
    serde_json::Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use code_explorer_core::graph::types::*;

    fn make_test_graph() -> KnowledgeGraph {
        let mut g = KnowledgeGraph::new();
        g.add_node(GraphNode {
            id: "Function:src/auth.ts:handleLogin".to_string(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "handleLogin".to_string(),
                file_path: "src/auth.ts".to_string(),
                start_line: Some(10),
                end_line: Some(30),
                ..Default::default()
            },
        });
        g.add_node(GraphNode {
            id: "Function:src/auth.ts:validateToken".to_string(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "validateToken".to_string(),
                file_path: "src/auth.ts".to_string(),
                start_line: Some(35),
                end_line: Some(50),
                ..Default::default()
            },
        });
        g.add_node(GraphNode {
            id: "Class:src/user.ts:UserService".to_string(),
            label: NodeLabel::Class,
            properties: NodeProperties {
                name: "UserService".to_string(),
                file_path: "src/user.ts".to_string(),
                start_line: Some(1),
                end_line: Some(100),
                ..Default::default()
            },
        });
        g
    }

    #[test]
    fn natural_questions_ignore_english_and_french_stopwords() {
        let mut graph = make_test_graph();
        for (id, name, path) in [
            ("noise", "isObject", "src/is.ts"),
            ("where", "Where", "src/where.rs"),
        ] {
            graph.add_node(GraphNode {
                id: id.into(),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: name.into(),
                    file_path: path.into(),
                    ..Default::default()
                },
            });
        }
        let index = FtsIndex::build(&graph);
        for question in [
            "where do we verify auth",
            "où est le code pour auth",
            "dans quel fichier est auth",
            "what is the auth",
            "qu'est-ce qui fait auth",
        ] {
            let results = index.search(&graph, question, None, 10);
            assert!(!results.is_empty(), "{question}");
            assert!(
                results.iter().all(|r| r.file_path == "src/auth.ts"),
                "{question}: {results:?}"
            );
        }
        // Indexing and explicit symbol lookups retain meaningful short names.
        for symbol in ["Where", "is"] {
            assert!(!index.search(&graph, symbol, None, 10).is_empty());
        }
        assert!(index.search(&graph, "où est le", None, 10).is_empty());
        assert!(index.search(&graph, "", None, 10).is_empty());
    }

    #[test]
    fn natural_conversion_question_prefers_documented_converter_to_html_escape() {
        let mut graph = KnowledgeGraph::new();
        for (id, name, description) in [
            (
                "convert",
                "Convert",
                "Package documentation: converts Markdown to HTML",
            ),
            ("escape", "EscapeHTML", "HTML HTML HTML HTML HTML"),
            ("parse", "Parse", "Parses request headers"),
        ] {
            graph.add_node(GraphNode {
                id: id.into(),
                label: NodeLabel::Method,
                properties: NodeProperties {
                    name: name.into(),
                    file_path: format!("src/{id}.go"),
                    description: Some(description.into()),
                    ..Default::default()
                },
            });
        }
        let index = FtsIndex::build(&graph);
        for question in [
            "where is markdown converted to HTML",
            "Where is Markdown converted to HTML?",
            "convert Markdown to HTML",
            "where are documents converted",
        ] {
            let results = index.search(&graph, question, None, 10);
            assert!(!results.is_empty(), "{question}");
            assert_eq!(results[0].node_id, "convert", "{question}: {results:?}");
        }
        assert_eq!(
            index.search(&graph, "where are headers parsed", None, 1)[0].node_id,
            "parse"
        );
    }

    #[test]
    fn query_filter_keeps_exact_stopword_symbols() {
        let mut graph = KnowledgeGraph::new();
        for name in ["Where", "Is", "To", "Ou", "Est"] {
            graph.add_node(GraphNode {
                id: name.into(),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: name.into(),
                    file_path: "src/operators.rs".into(),
                    ..Default::default()
                },
            });
        }
        let index = FtsIndex::build(&graph);
        for name in ["Where", "Is", "To", "Ou", "Est"] {
            let results = index.search(&graph, name, None, 10);
            assert_eq!(results[0].name, name);
        }
    }

    #[test]
    fn accents_are_ignored_in_index_and_query_tokens() {
        assert_eq!(tokenize("atmosphère"), tokenize("atmosphere"));
        assert_eq!(tokenize_query("Éclairage"), tokenize_query("eclairage"));
    }

    #[test]
    fn test_tokenize() {
        let tokens = tokenize("handleLogin src/auth.ts");
        assert_eq!(
            tokens,
            vec!["handlelogin", "handle", "login", "src", "auth", "ts"]
        );
    }

    #[test]
    fn test_build_and_search() {
        let graph = make_test_graph();
        let index = FtsIndex::build(&graph);

        assert!(index.doc_count > 0);

        let results = index.search(&graph, "handleLogin", None, 10);
        assert!(!results.is_empty());
        assert_eq!(results[0].name, "handleLogin");
    }

    #[test]
    fn entry_points_are_searchable_by_route_and_command() {
        let mut graph = KnowledgeGraph::new();
        for (id, label, name, path) in [
            (
                "endpoint",
                NodeLabel::ApiEndpoint,
                "POST /api/chat/stream",
                "src/Program.cs",
            ),
            (
                "command",
                NodeLabel::CodeElement,
                "Commands::Compress",
                "src/main.rs",
            ),
        ] {
            graph.add_node(GraphNode {
                id: id.into(),
                label,
                properties: NodeProperties {
                    name: name.into(),
                    file_path: path.into(),
                    framework: if id == "command" {
                        Some("clap".into())
                    } else {
                        Some("aspnet-minimal".into())
                    },
                    ..Default::default()
                },
            });
        }
        graph.add_node(GraphNode {
            id: "noise".into(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "cli_compress_dispatch_test".into(),
                file_path: "tests/cli.rs".into(),
                ..Default::default()
            },
        });
        let index = FtsIndex::build(&graph);
        assert!(index
            .search(&graph, "/api/chat/stream", None, 10)
            .iter()
            .any(|result| result.node_id == "endpoint"));
        assert!(index
            .search(&graph, "Commands::Compress", None, 10)
            .iter()
            .any(|result| result.node_id == "command"));
        assert_eq!(
            index.search(
                &graph,
                "Où le sous-programme CLI Compress est-il dispatché ?",
                None,
                10
            )[0]
            .node_id,
            "command"
        );
    }

    #[test]
    fn test_search_with_table_filter() {
        let graph = make_test_graph();
        let index = FtsIndex::build(&graph);

        let results = index.search(&graph, "auth", Some("Function"), 10);
        for r in &results {
            assert_eq!(r.label, "Function");
        }
    }

    #[test]
    fn test_parse_fts_table_filter() {
        assert_eq!(
            parse_fts_table_filter("fts_Function"),
            Some("Function".to_string())
        );
        assert_eq!(
            parse_fts_table_filter("fts_Class"),
            Some("Class".to_string())
        );
        assert_eq!(parse_fts_table_filter("other"), None);
    }

    #[test]
    fn test_empty_query() {
        let graph = make_test_graph();
        let index = FtsIndex::build(&graph);
        let results = index.search(&graph, "", None, 10);
        assert!(results.is_empty());
    }

    #[test]
    fn test_bm25_scoring() {
        let graph = make_test_graph();
        let index = FtsIndex::build(&graph);

        // A more specific query should rank the exact match higher
        let results = index.search(&graph, "handleLogin", None, 10);
        assert!(!results.is_empty());
        assert!(results[0].score > 0.0);
    }

    #[test]
    fn test_path_weight_penalizes_minified() {
        assert_eq!(
            path_weight("Acme.Sample.ihm/Scripts/jquery-1.7.1.min.js"),
            0.1
        );
        assert_eq!(
            path_weight("packages/jQuery.1.7.1.1/Content/Scripts/jquery-1.7.1.js"),
            0.1
        );
        assert_eq!(path_weight("node_modules/react/index.js"), 0.1);
        assert_eq!(
            path_weight("Acme.Sample.BAL/Facture/InvoiceService.cs"),
            1.0
        );
        assert_eq!(path_weight("src/main.rs"), 1.0);
    }

    #[test]
    fn source_file_wins_over_test_for_a_generic_question() {
        assert!(
            path_weight("src/SqlitePragmaInterceptor.cs")
                > path_weight("tests/SqlitePragmaInterceptorTests.cs")
        );
        assert!(path_weight("src/agent-executor.ts") > path_weight("src/agent-executor.test.ts"));
        assert!(path_weight("src/main.rs") > path_weight("src/main_test.rs"));
    }

    #[test]
    fn test_label_weight_boosts_business_code() {
        assert!(label_weight(NodeLabel::Method) > label_weight(NodeLabel::ScriptFile));
        assert!(label_weight(NodeLabel::Controller) > 1.0);
        assert!(label_weight(NodeLabel::Service) > 1.0);
        assert!(label_weight(NodeLabel::ScriptFile) < 1.0);
    }

    #[test]
    fn test_business_code_wins_over_minified_on_same_score() {
        // Two nodes with the same raw BM25 (name = "paiement" in both);
        // one is a .cs Method, the other a minified .js file. After weighting
        // the Method must rank first.
        let mut g = KnowledgeGraph::new();
        g.add_node(GraphNode {
            id: "Method:BAL/Facture/InvoiceService.cs:Paiement".into(),
            label: NodeLabel::Method,
            properties: NodeProperties {
                name: "Paiement".into(),
                file_path: "Acme.Sample.BAL/Facture/InvoiceService.cs".into(),
                ..Default::default()
            },
        });
        g.add_node(GraphNode {
            id: "ScriptFile:Scripts/telerik-Paiement.min.js:x".into(),
            label: NodeLabel::ScriptFile,
            properties: NodeProperties {
                name: "Paiement".into(),
                file_path: "Acme.Sample.ihm/Scripts/telerik-Paiement.min.js".into(),
                ..Default::default()
            },
        });
        let idx = FtsIndex::build(&g);
        let results = idx.search(&g, "Paiement", None, 10);
        assert!(!results.is_empty());
        assert_eq!(
            results[0].label, "Method",
            "business code must outrank minified"
        );
    }
}

#[cfg(test)]
mod camel_regression {
    #[test]
    fn single_identifier_query_stays_exact() {
        assert_eq!(
            super::tokenize_query("OldSymbol"),
            vec!["old", "oldsymbol", "symbol"]
        );
    }

    #[test]
    fn identifier_parts_are_searchable_without_losing_exact_name() {
        let tokens = super::tokenize("toggleAutopilot bindTouchButton showFinishScreen");
        for expected in ["toggleautopilot", "autopilot", "touch", "finish"] {
            assert!(
                tokens.iter().any(|token| token == expected),
                "missing {expected}: {tokens:?}"
            );
        }
    }
}

#[cfg(test)]
mod identifier_search_regression {
    use super::FtsIndex;
    use code_explorer_core::graph::{
        types::{GraphNode, NodeLabel, NodeProperties},
        KnowledgeGraph,
    };

    #[test]
    fn identifier_parts_and_exact_ranking() {
        let mut graph = KnowledgeGraph::new();
        for (name, path) in [
            ("buildFernRosetteGeo", "src/forest.js"),
            ("createFernFrondTexture", "src/forest.js"),
            ("bulleBubble", "src/kart.js"),
            ("texteWidget", "src/kart.js"),
            ("HTTPServer", "src/http.rs"),
            ("vec3Add", "src/vector.rs"),
            ("snake_case", "src/snake.rs"),
        ] {
            graph.add_node(GraphNode {
                id: name.into(),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: name.into(),
                    file_path: path.into(),
                    ..Default::default()
                },
            });
        }
        let index = FtsIndex::build(&graph);
        for (query, expected) in [
            ("Fern", "buildFernRosetteGeo"),
            ("fern rosette", "buildFernRosetteGeo"),
            ("Bubble", "bulleBubble"),
            ("HTTP", "HTTPServer"),
            ("server", "HTTPServer"),
            ("3", "vec3Add"),
            ("vec3 add", "vec3Add"),
            ("case", "snake_case"),
            ("snake-case", "snake_case"),
            ("buildFernRosetteGeo", "buildFernRosetteGeo"),
        ] {
            let results = index.search(&graph, query, None, 30);
            assert!(
                results.iter().any(|r| r.name == expected),
                "{query}: {results:?}"
            );
            if query == "fern rosette" || query == "buildFernRosetteGeo" {
                assert_eq!(results[0].name, expected);
            }
        }
    }
    #[test]
    fn exact_identifier_does_not_expand_to_partial_matches() {
        let mut graph = KnowledgeGraph::new();
        for name in ["OldSymbol", "old_method", "HTTPServer", "HTTPServerHelper"] {
            graph.add_node(GraphNode {
                id: name.into(),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: name.into(),
                    file_path: "src/example.rs".into(),
                    ..Default::default()
                },
            });
        }
        let index = FtsIndex::build(&graph);
        for exact in ["OldSymbol", "HTTPServer"] {
            let results = index.search(&graph, exact, None, 10);
            assert_eq!(
                results.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
                vec![exact]
            );
        }
        assert!(index.search(&graph, "MissingSymbol", None, 10).is_empty());
        assert!(index
            .search(&graph, "server", None, 10)
            .iter()
            .any(|r| r.name == "HTTPServer"));
    }
    #[test]
    fn project_subword_precedes_third_party_subword() {
        let mut graph = KnowledgeGraph::new();
        for (id, path) in [
            ("project", "src/forest.js"),
            ("vendor", "node_modules/lib/forest.js"),
        ] {
            graph.add_node(GraphNode {
                id: id.into(),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: "buildFernRosetteGeo".into(),
                    file_path: path.into(),
                    ..Default::default()
                },
            });
        }
        let index = FtsIndex::build(&graph);
        let results = index.search(&graph, "Fern", None, 10);
        assert_eq!(
            results
                .iter()
                .map(|r| r.node_id.as_str())
                .collect::<Vec<_>>(),
            vec!["project", "vendor"]
        );
    }

    fn functions(nodes: &[(&str, &str)]) -> KnowledgeGraph {
        let mut graph = KnowledgeGraph::new();
        for (name, path) in nodes {
            graph.add_node(GraphNode {
                id: format!("Function:{path}:{name}"),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: (*name).into(),
                    file_path: (*path).into(),
                    ..Default::default()
                },
            });
        }
        graph
    }

    fn names(index: &FtsIndex, graph: &KnowledgeGraph, query: &str) -> Vec<String> {
        index
            .search(graph, query, None, 10)
            .into_iter()
            .map(|r| r.name)
            .collect()
    }

    #[test]
    fn plural_compound_query_keeps_both_spellings() {
        let graph = functions(&[
            ("parseFile", "src/main.js"),
            ("parse_files", "src/util.py"),
            ("HTTPServer", "src/http.js"),
        ]);
        let index = FtsIndex::build(&graph);
        let mut found = names(&index, &graph, "parseFiles");
        found.sort();
        assert_eq!(found, ["parseFile", "parse_files"]);
        assert_eq!(names(&index, &graph, "HTTPServers"), ["HTTPServer"]);
    }

    #[test]
    fn pasted_exact_name_ignores_surrounding_punctuation() {
        let graph = functions(&[
            ("HTTPServer", "src/server.js"),
            ("HTTPServerHelper", "src/server.js"),
            ("server", "src/main.js"),
        ]);
        let index = FtsIndex::build(&graph);
        for query in [
            "HTTPServer()",
            "\"HTTPServer\"",
            "'HTTPServer'",
            "HTTPServer;",
            "`HTTPServer`",
        ] {
            assert_eq!(names(&index, &graph, query), ["HTTPServer"], "{query}");
        }
        for query in ["server;", "\"server\"", "server()"] {
            assert_eq!(names(&index, &graph, query)[0], "server", "{query}");
        }
    }

    #[test]
    fn exact_name_ignores_unicode_case() {
        let graph = functions(&[
            ("Forêt", "src/foret.js"),
            ("ForêtHelper", "src/foret.js"),
            ("ForêtFactory", "src/foret.js"),
            ("ForêtFactoryHelper", "src/foret.js"),
        ]);
        let index = FtsIndex::build(&graph);
        for query in ["ForêtFactory", "FORÊTFactory"] {
            assert_eq!(names(&index, &graph, query), ["ForêtFactory"], "{query}");
        }
        assert_eq!(names(&index, &graph, "FORÊT")[0], "Forêt");
    }

    #[test]
    fn generic_exact_name_ranks_first_without_hiding_partials() {
        let mut graph = functions(&[
            ("config", "src/main.js"),
            ("loadConfig", "src/main.js"),
            ("server", "src/main.js"),
            ("HTTPServer", "src/http.js"),
        ]);
        graph.add_node(GraphNode {
            id: "File:src/server.js".into(),
            label: NodeLabel::File,
            properties: NodeProperties {
                name: "server.js".into(),
                file_path: "src/server.js".into(),
                ..Default::default()
            },
        });
        let index = FtsIndex::build(&graph);
        assert_eq!(names(&index, &graph, "config"), ["config", "loadConfig"]);
        let server = names(&index, &graph, "server");
        assert_eq!(server[0], "server", "{server:?}");
        for partial in ["HTTPServer", "server.js"] {
            assert!(server.iter().any(|name| name == partial), "{server:?}");
        }
    }
}

#[cfg(test)]
mod listed_symbols_regression {
    use super::*;

    #[test]
    fn name_terms_cover_digit_parts_and_regular_plurals() {
        assert!(name_contains_terms("computeV2Sha256", &["v2", "sha256"]));
        assert!(name_contains_terms("render_engines", &["render", "engine"]));
        assert!(name_contains_terms("render_engine", &["RENDER", "Engines"]));
        assert!(name_contains_terms(
            "validate_config_schema",
            &["Config", "Schema"]
        ));
        assert!(!name_contains_terms("computeV3Sha256", &["v2", "sha256"]));
        // The pieces of one term must follow each other, in order.
        assert!(!name_contains_terms("computeV256Sha2", &["v2", "sha256"]));
        assert!(!name_contains_terms("computeV256Sha2", &["v2"]));
        assert!(!name_contains_terms("v_x_2", &["v2"]));
        assert!(!name_contains_terms("sha_256", &["256sha"]));
        assert!(name_contains_terms(
            "parse_v2_sha256_digest",
            &["v2", "sha256"]
        ));
        assert!(name_contains_terms("sha256V2", &["v2", "sha256"]));
        assert!(!name_contains_terms(
            "render_engines",
            &["render", "engineer"]
        ));
        assert!(!name_contains_terms(
            "load_config",
            &["load", "config", "schema"]
        ));
    }

    fn row(label: &str, name: &str, file_path: &str) -> FtsResult {
        FtsResult {
            node_id: format!("{label}:{file_path}:{name}"),
            score: 1.0,
            name: name.into(),
            file_path: file_path.into(),
            label: label.into(),
            start_line: None,
            end_line: None,
        }
    }

    #[test]
    fn listed_symbols_rank_first_unless_a_first_party_name_covers_them() {
        let names = |results: &[FtsResult]| -> Vec<String> {
            results.iter().map(|r| r.name.clone()).collect()
        };
        let base = || {
            vec![
                row("File", "Config_Schema.py", "Config_Schema.py"),
                row("File", "Config_Schema_1.py", "Config_Schema_1.py"),
                row("Function", "Config", "Config.py"),
                row("Function", "Schema", "Schema.py"),
                row(
                    "Function",
                    "validate_config_schema",
                    "vendor/ajv/config_schema.js",
                ),
            ]
        };
        let vendor = |path: &str| path.starts_with("vendor/");

        let mut results = base();
        rank_listed_symbols(&mut results, "Config Schema", vendor);
        assert_eq!(names(&results)[..2], ["Config", "Schema"]);

        // Counted as first-party, the vendored name covers both words.
        let mut results = base();
        rank_listed_symbols(&mut results, "Config Schema", |_| false);
        assert_eq!(names(&results), names(&base()));

        // Asking for files keeps the file order.
        let mut results = base();
        rank_listed_symbols(&mut results, "Config Schema files", vendor);
        assert_eq!(names(&results), names(&base()));
    }

    #[test]
    fn fts_indexes_annotation_nodes() {
        use code_explorer_core::graph::types::{GraphNode, NodeProperties};
        let mut graph = KnowledgeGraph::new();
        graph.add_node(GraphNode {
            id: "Annotation:src/lib.rt:caller.requires.fits@5".into(),
            label: NodeLabel::Annotation,
            properties: NodeProperties {
                name: "caller.requires.fits".into(),
                file_path: "src/lib.rt".into(),
                start_line: Some(5),
                end_line: Some(5),
                description: Some("requires fits { a + b < 100 }".into()),
                ..Default::default()
            },
        });
        let fts = FtsIndex::build(&graph);
        let exact = fts.search(&graph, "caller.requires.fits", None, 10);
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].label, "Annotation");
        assert_eq!(exact[0].name, "caller.requires.fits");

        let partial = fts.search(&graph, "requires.fits", None, 10);
        assert_eq!(partial.len(), 1);
        assert_eq!(partial[0].name, "caller.requires.fits");
    }
}
