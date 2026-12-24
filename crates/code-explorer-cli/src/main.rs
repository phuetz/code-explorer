mod auth;
mod closed_pipe;
mod commands;

/// Dossier temporaire des tests, sans lien symbolique : sous macOS, `/var` pointe vers
/// `/private/var`, et l'ouverture confinée de la documentation refuse les liens.
#[cfg(test)]
pub(crate) fn canonical_temp_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir();
    dir.canonicalize().unwrap_or(dir)
}

use clap::{Parser, Subcommand};
use commands::utils::StorageArgs;

#[derive(Parser)]
#[command(
    name = "code-explorer",
    about = "Graph-powered code intelligence",
    version,
    author = "Code Explorer contributors",
    long_about = "Code Explorer builds a knowledge graph from your codebase and exposes it via MCP (Model Context Protocol) for code analysis."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Index a repository into a knowledge graph
    #[command(
        after_help = "Examples:\n  code-explorer analyze\n  code-explorer analyze C:\\repos\\MyProject\n  code-explorer analyze --force --verbose\n  code-explorer analyze --llm-enrich"
    )]
    Analyze {
        #[command(flatten)]
        storage: StorageArgs,
        /// Path to the repository (defaults to current directory)
        #[arg(default_value = ".")]
        path: String,
        /// Force re-index even if up-to-date
        #[arg(long)]
        force: bool,
        /// Generate embeddings for semantic search
        #[arg(long)]
        embeddings: bool,
        /// Enable verbose output
        #[arg(long)]
        verbose: bool,
        /// Skip git operations (index without git context)
        #[arg(long)]
        skip_git: bool,
        /// Include generated, minified and vendored sources in the index
        #[arg(long)]
        include_generated: bool,
        /// Use incremental indexing (only re-parse changed files)
        #[arg(long)]
        incremental: bool,
        /// Keep the exclusions, documents and third-party options of the existing index
        #[arg(
            long,
            conflicts_with_all = [
                "include_generated", "include_docs", "no_docs", "exclude", "include",
                "no_default_excludes", "include_third_party", "include_file", "exclude_file",
            ]
        )]
        saved_options: bool,
        /// Run LLM enrichment (Phase 8) — annotate symbols with code smells, patterns, risk scores
        #[arg(long)]
        llm_enrich: bool,
        /// Maximum total token budget for LLM enrichment (default: 100000)
        #[arg(long)]
        llm_token_budget: Option<u64>,
        /// Maximum number of symbols to enrich (0 = unlimited, bounded by budget)
        #[arg(long)]
        llm_max_symbols: Option<usize>,
        /// Index prose files (Markdown, .txt, .rst) as documents with their
        /// headings as symbols. Default: automatic — on when the repository is
        /// mostly prose (less than 30% code files).
        #[arg(long, conflicts_with = "no_docs")]
        include_docs: bool,
        /// Never index prose files, whatever the repository looks like
        #[arg(long)]
        no_docs: bool,
        /// Extra directory name or `*` glob to keep out of the index.
        /// Repeatable: --exclude vendor --exclude "*.generated"
        #[arg(long = "exclude", value_name = "PATTERN")]
        exclude: Vec<String>,
        /// Re-include a directory an exclusion would have dropped.
        /// Repeatable, and wins over every exclusion.
        #[arg(long = "include", value_name = "PATTERN")]
        include: Vec<String>,
        /// See `NO_DEFAULT_EXCLUDES_HELP`. The attribute below is what `--help` prints.
        #[arg(
            long,
            help = code_explorer_core::config::exclusions::NO_DEFAULT_EXCLUDES_HELP
        )]
        no_default_excludes: bool,
        /// Refuse to index more candidate files than this, instead of running
        /// for an unbounded time. 0 removes the guard.
        /// [default: 50000, or the limit of the index with --saved-options]
        #[arg(long, value_name = "N")]
        max_files: Option<usize>,
        /// Copy the content of `analyze.json` to this file
        #[arg(long, hide = true, value_name = "FILE")]
        report_file: Option<std::path::PathBuf>,
        #[command(flatten)]
        third_party: commands::third_party::ThirdPartyArgs,
    },
    /// Start MCP server (stdio transport)
    Mcp {
        #[command(flatten)]
        storage: StorageArgs,
        /// Default repository name or path (otherwise use the launch directory)
        #[arg(long)]
        repo: Option<String>,
        /// Include the three SFD document authoring tools
        #[arg(long)]
        sfd_tools: bool,
        /// Expose the full MCP catalog instead of the eight essential tools
        #[arg(long)]
        all_tools: bool,
        /// Add `update_index`, which updates the index of a registered repository on request
        #[arg(long)]
        allow_update: bool,
    },
    /// Authenticate with ChatGPT (Codex OAuth) so the chat can use your
    /// ChatGPT Pro / Plus subscription instead of a separate API key.
    Login,
    /// Forget the cached ChatGPT auth tokens (`code-explorer login` reverses).
    Logout,
    /// Start HTTP server for web UI
    Serve {
        #[command(flatten)]
        storage: StorageArgs,
        /// Port to listen on
        #[arg(short, long, default_value = "3010")]
        port: u16,
        /// Host address to bind (default: 127.0.0.1)
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Disable authentication on loopback only. Otherwise a session token
        /// is generated when CODE_EXPLORER_HTTP_TOKEN is not set.
        #[arg(long = "no-auth", alias = "insecure-no-auth")]
        insecure_no_auth: bool,
        /// Include the three SFD document authoring tools in the HTTP MCP API
        #[arg(long)]
        sfd_tools: bool,
        /// Expose the full MCP catalog instead of the eight essential tools
        #[arg(long)]
        all_tools: bool,
    },
    /// Serve the authenticated, single-repository web chat (V1)
    ServeChat {
        #[arg(long, default_value = ".")]
        repo: std::path::PathBuf,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(short, long, default_value = "3010")]
        port: u16,
        /// Built chat-ui directory (no source directory)
        #[arg(long)]
        ui: Option<std::path::PathBuf>,
        /// Server-side provider configuration; keys are environment variable names
        #[arg(long)]
        config: Option<std::path::PathBuf>,
    },
    /// List indexed repositories
    List {
        #[command(flatten)]
        storage: StorageArgs,
        #[arg(long)]
        json: bool,
        /// Also list repositories whose folder no longer exists
        #[arg(long)]
        all: bool,
    },
    /// Show index status for the current directory
    #[command(
        after_help = "Exit code 0 when a status is reported, including NOT INDEXED. Exit code 1 when an error prevents reading the status."
    )]
    Status {
        #[command(flatten)]
        storage: StorageArgs,
        /// Repository path (defaults to the current directory)
        path: Option<String>,
        #[arg(short, long, conflicts_with = "path", help = "Repository name or path")]
        repo: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Diagnose an index in one pass: presence, schema, registry coherence,
    /// file coverage by extension, freshness against HEAD — and the command
    /// that repairs each problem. Exits with code 1 if the index is unusable.
    #[command(
        after_help = "Examples:\n  code-explorer doctor\n  code-explorer doctor ../other-checkout\n  code-explorer doctor --json"
    )]
    Doctor {
        #[command(flatten)]
        storage: StorageArgs,
        /// Test protected secret storage in memory, without credentials or files
        #[arg(long)]
        secrets: bool,
        /// Path to the repository (defaults to current directory)
        #[arg(default_value = ".")]
        path: String,
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
    /// Delete Code Explorer index
    Clean {
        #[command(flatten)]
        storage: StorageArgs,
        /// Skip confirmation prompt
        #[arg(long)]
        force: bool,
        /// Clean all indexed repositories
        #[arg(long)]
        all: bool,
    },
    /// Search indexed symbol names and descriptions (not full-text literals)
    #[command(
        after_help = "Exact symbol names rank first; identifier parts match camelCase/snake_case names. Call relationships: use context SYMBOL, not query. For literal source text, use the MCP tool search_code (literal fallback over indexed files).\n\nExamples:\n  code-explorer query \"authentication middleware\"\n  code-explorer query \"user service\" --limit 5\n  code-explorer query \"where is RRF fusion\" --rerank"
    )]
    Query {
        #[command(flatten)]
        storage: StorageArgs,
        /// Natural language query; start with TODO/FIXME/HACK/XXX for indexed comments
        query: String,
        /// Repository name or path
        #[arg(short, long)]
        repo: Option<String>,
        /// Maximum number of results
        #[arg(short, long, default_value = "10")]
        limit: usize,
        /// Source file extension, for example rs, ts, or cs.
        #[arg(long)]
        file_type: Option<String>,
        /// One-based result page. Pages after the first require --list-id.
        /// With --hybrid, pages walk the first max(limit+1, 20) fused results;
        /// --rerank shows page 1 only.
        #[arg(long, default_value = "1")]
        page: usize,
        /// Zero-based result offset (conflicts with --page and --rerank).
        #[arg(long, conflicts_with_all = ["page", "rerank"])]
        offset: Option<usize>,
        /// Fingerprint from the previous page; required for --page > 1 or
        /// --offset > 0. With --page, keep --limit unchanged. If results or
        /// page size changed, restart from the first page.
        #[arg(long)]
        list_id: Option<String>,
        /// One result per line, with a short source excerpt.
        #[arg(long)]
        compact: bool,
        /// Give third-party code equal ranking.
        #[arg(long)]
        include_third_party: bool,
        /// Post-process BM25 top-20 with an LLM reranker. Requires
        /// ~/.codeexplorer/chat-config.json. Returns only `limit` results, on
        /// one page: the model reorders anew on each call, so --page 2 is
        /// refused.
        #[arg(long, default_value = "false")]
        rerank: bool,
        /// Fuse BM25 with semantic (embedding) search via Reciprocal Rank
        /// Fusion. Requires 'code-explorer embed' to have run first so
        /// .codeexplorer/embeddings.bin + embeddings.meta.json exist.
        #[arg(long, default_value = "false")]
        hybrid: bool,
    },
    /// Generate embeddings from the current snapshot and save to
    /// .codeexplorer/embeddings.bin for semantic search fusion.
    #[command(
        after_help = "Examples:\n  code-explorer embed --fetch-model\n  code-explorer embed\n  code-explorer embed --model /path/to/model.onnx\n\n\
                      CODE_EXPLORER_MODEL_BASE_URL overrides the download base URL for --fetch-model.\n\
                      The base must serve onnx/model_quantized.onnx and tokenizer.json with the pinned SHA-256 checksums."
    )]
    Embed {
        /// Install the default MiniLM-L6-v2 model and tokenizer, then exit.
        #[arg(long, conflicts_with = "model")]
        fetch_model: bool,
        /// Path to the ONNX model (default: ~/.codeexplorer/models/all-MiniLM-L6-v2/model.onnx).
        #[arg(short, long)]
        model: Option<String>,
        /// Path to tokenizer.json (default: next to the .onnx).
        #[arg(short = 't', long)]
        tokenizer: Option<String>,
        /// Repository name or path.
        #[arg(short, long)]
        repo: Option<String>,
        /// Embedding dimension, from 1 to 65536 (default 384 for MiniLM-L6-v2).
        #[arg(long, default_value = "384")]
        dim: usize,
        /// Batch size for inference.
        #[arg(long, default_value = "32")]
        batch: usize,
        /// Max token length per input.
        #[arg(long, default_value = "512")]
        max_tokens: usize,
        /// Set for models that do NOT expect token_type_ids (some newer
        /// embedding exports). Default is true (BERT-family).
        #[arg(long, default_value = "false")]
        no_token_type_ids: bool,
    },
    /// 360-degree symbol view
    #[command(
        after_help = "Examples:\n  code-explorer context UserService\n  code-explorer context handleRequest --repo my-project --with-source"
    )]
    Context {
        #[command(flatten)]
        storage: StorageArgs,
        /// Symbol name to look up
        name: String,
        /// Repository name or path
        #[arg(short, long)]
        repo: Option<String>,
        /// Exclude recognised test files and inline test symbols
        #[arg(long)]
        exclude_tests: bool,
        /// Include up to 120 lines and 4096 bytes of source
        #[arg(long)]
        with_source: bool,
    },
    /// Estimate graph output vs whole-file context (not a measured agent session)
    #[command(
        after_help = "Examples:\n  code-explorer demo\n  code-explorer demo /path/to/repo --symbol PaymentService"
    )]
    Demo {
        /// Repository path to demo on (defaults to the current directory)
        path: Option<String>,
        /// Symbol to demonstrate on (defaults to a non-test application function)
        #[arg(short, long)]
        symbol: Option<String>,
    },
    /// Blast radius analysis
    #[command(
        after_help = "Examples:\n  code-explorer impact handleRequest --direction both\n  code-explorer impact UserService --direction upstream"
    )]
    Impact {
        #[command(flatten)]
        storage: StorageArgs,
        /// Symbol name or node ID
        target: String,
        /// Repository name or path
        #[arg(short, long)]
        repo: Option<String>,
        /// upstream: called by / potentially impacted; downstream: calls / dependencies
        #[arg(short, long, default_value = "both", value_parser = ["upstream", "downstream", "both"])]
        direction: String,
        /// Maximum traversal depth (1-10)
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=10))]
        depth: u32,
        /// Expand upstream through owning classes/structs; can add unrelated consumers
        #[arg(long, conflicts_with = "no_owner_expansion")]
        expand_owners: bool,
        /// Retained for compatibility: owner expansion is disabled by default
        #[arg(long, conflicts_with = "expand_owners")]
        no_owner_expansion: bool,
        /// Exclude recognised test files and inline test symbols
        #[arg(long)]
        exclude_tests: bool,
    },
    /// Find a directed path between two symbols along one relationship type
    Path {
        #[command(flatten)]
        storage: StorageArgs,
        /// Source symbol name or node ID
        from: String,
        /// Target symbol name or node ID
        to: String,
        /// Relationship to follow
        #[arg(long, default_value = "CALLS")]
        rel: String,
        /// Maximum number of edges
        #[arg(long, default_value_t = code_explorer_core::path::DEFAULT_MAX_DEPTH)]
        max_depth: usize,
        /// Repository name or path
        #[arg(short, long)]
        repo: Option<String>,
        /// Emit machine-readable results
        #[arg(long)]
        json: bool,
    },
    /// Execute a raw Cypher query
    #[command(
        after_help = "Examples:\n  code-explorer cypher \"MATCH (a)-[r:CALLS]->(b) RETURN r.confidence, r.reason LIMIT 5\"\n  code-explorer cypher \"MATCH (c)-[:EXTENDS*1..3]->(b) RETURN c.name, b.name\"\n\nVariable paths require explicit bounds (0..32 hops); traversal fails above 100000 expansions."
    )]
    Cypher {
        #[command(flatten)]
        storage: StorageArgs,
        /// Cypher query string
        query: String,
        /// Repository name or path
        #[arg(short, long)]
        repo: Option<String>,
    },
    /// Deprecated: prints how to use mcp-install instead
    Setup,
    /// Install Code Explorer as an MCP server for supported clients
    #[command(
        name = "mcp-install",
        after_help = "Exemples\n  code-explorer mcp-install --detect --dry-run --json\n  code-explorer mcp-install --detect\n  code-explorer mcp-install --client gemini --scope project\n\nChaque fichier modifié est sauvegardé avec le suffixe .bak. Une seconde exécution identique conserve les fichiers."
    )]
    McpInstall {
        /// Target project or global scope (detection defaults to global, individual clients to project when supported)
        #[arg(long, value_enum)]
        scope: Option<commands::mcp_install::Scope>,
        /// Client: claude, claude-desktop, codex, cursor, vscode, windsurf, gemini, opencode, antigravity, code-buddy, both, all
        #[arg(long)]
        client: Option<String>,
        /// Discover profiles and executables, and configure only detected clients
        #[arg(long)]
        detect: bool,
        /// Preview the files and contents without writing
        #[arg(long)]
        dry_run: bool,
        /// Emit detected clients, target paths and exact file contents as JSON
        #[arg(long)]
        json: bool,
        /// OpenCode config generation (1 or 2). Existing mcp.servers implies 2, otherwise 1
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=2))]
        opencode_major: Option<u8>,
    },
    /// Gérer l’analyse incrémentale en arrière-plan après un commit Git
    #[command(
        after_help = "Le hook existant est chaîné. Les erreurs d’analyse sont consignées dans post-commit.code-explorer/analysis.log sous le répertoire des hooks Git."
    )]
    Hook {
        #[command(subcommand)]
        action: commands::hook::Action,
    },
    /// Suggest a Code Explorer lookup for an agent search event read from stdin
    HookGuide,
    /// Launch interactive REPL shell for exploring the knowledge graph
    Shell {
        /// Path to the repository (defaults to current directory)
        path: Option<String>,
    },
    /// Generate documentation from the knowledge graph
    #[command(
        after_help = "Examples:\n  code-explorer generate html --path C:\\repos\\MyProject\n  code-explorer generate agent-skill --path C:\\repos\\MyProject\n  code-explorer generate codex-skill --path C:\\repos\\MyProject\n  code-explorer generate pdf --input C:\\repos\\docs\\V2\n  code-explorer generate html --enrich --enrich-profile strict\n  code-explorer generate all --path C:\\repos\\MyProject\n  code-explorer generate inject --path C:\\repos\\MyProject --input inject.json"
    )]
    Generate {
        /// JSON result envelope; generated files and exit status are identical
        #[arg(long)]
        json: bool,
        /// Explicitly allow sending documentation and source evidence to the configured external AI
        #[arg(long)]
        allow_external_ai: bool,
        /// Conservative total token ceiling (input bytes + maximum output), including retries
        #[arg(long, default_value_t = 100_000)]
        enrich_token_budget: u64,
        /// Target: context | agents | agent-skill | codex-skill | claude-skill | wiki | skills | docs | docx | pdf | html | obsidian | process-doc | inject | all
        #[arg(
            help = "Target: context | agents | agent-skill | codex-skill | claude-skill | wiki | skills | docs | docx | pdf | html | obsidian | process-doc | inject | all"
        )]
        what: String,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Output directory for generated documentation (defaults to .codeexplorer/docs)
        #[arg(short, long)]
        output_dir: Option<String>,
        /// Explicitly send DOCX Mermaid sources to this Kroki PNG endpoint
        #[arg(long)]
        kroki_url: Option<String>,
        /// Input Markdown file or directory (standalone mode for pdf, skips knowledge graph)
        #[arg(long)]
        input: Option<String>,
        /// Enrich documentation with LLM-generated prose (requires configured LLM)
        #[arg(long, default_value_t = false)]
        enrich: bool,
        /// Include Git author names in generated client documentation (off by default)
        #[arg(long, default_value_t = false)]
        include_authors: bool,
        /// Enrichment profile: fast, quality, or strict
        #[arg(long, default_value = "quality")]
        enrich_profile: String,
        /// Language of the generated documents, one per document: fr or en
        #[arg(long, default_value = "fr")]
        lang: String,
        /// Language of the LLM prose (auto, fr or en); defaults to --lang
        #[arg(long)]
        enrich_lang: Option<String>,
        /// Include source citations in enriched pages
        #[arg(long, default_value_t = true)]
        enrich_citations: bool,
        /// Skip doc regeneration and only run the enrichment + HTML pass (resume after interruption)
        #[arg(long, default_value_t = false)]
        enrich_only: bool,
        /// Retry only the pages listed in _meta/queue.json (previously failed enrichments)
        #[arg(long, default_value_t = false)]
        retry_queue: bool,
        /// Schedule the retry for a specific local time (HH:MM). The process sleeps until
        /// then and runs automatically — useful for off-peak hours (e.g. --retry-at 02:00)
        #[arg(long, value_name = "HH:MM")]
        retry_at: Option<String>,
        /// Directory containing execution trace files for process documentation
        #[arg(long)]
        traces_dir: Option<String>,
    },
    /// Watch a repository for changes and incrementally update the knowledge graph
    Watch {
        #[command(flatten)]
        storage: StorageArgs,
        /// Path to the repository (defaults to current directory)
        path: Option<String>,
    },
    /// Launch interactive TUI dashboard for exploring the knowledge graph
    Dashboard {
        /// Path to the repository (defaults to current directory)
        path: Option<String>,
    },
    /// Show file-level hotspots (most changed files)
    Hotspots {
        /// Only consider commits from the last N days
        #[arg(long, default_value = "90")]
        since: u32,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        third_party: commands::third_party::ThirdPartyArgs,
    },
    /// Show temporally coupled file pairs
    Coupling {
        /// Minimum number of shared commits
        #[arg(long, default_value = "3")]
        min: u32,
        /// Only consider commits from the last N days
        #[arg(long, default_value = "180")]
        since: u32,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        third_party: commands::third_party::ThirdPartyArgs,
    },
    /// Show file ownership by author
    Ownership {
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        third_party: commands::third_party::ThirdPartyArgs,
    },
    /// Ask a question about the codebase using the knowledge graph + LLM
    #[command(
        after_help = "Examples:\n  code-explorer ask \"how does authentication work?\"\n  code-explorer ask \"quels controllers appellent le WebAPI?\" --path C:\\repos\\MyProject"
    )]
    Ask {
        /// The question to ask
        question: String,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Allow model-requested rename and memory writes without further confirmation
        #[arg(long)]
        allow_writes: bool,
    },
    /// Generate a combined code health report (hotspots + coupling + ownership + graph stats),
    /// or, with --audit / --format html, the consultant's audit report
    #[command(
        after_help = "Examples:\n  code-explorer report\n  code-explorer report --json\n  code-explorer report --format html --output rapport-audit.html\n  code-explorer report --audit --format json --since 730\n  code-explorer report --format html --annotations audit-annotations.json"
    )]
    Report {
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Output as JSON (same as --format json)
        #[arg(long)]
        json: bool,
        /// Output format: text (default), json, md, html or pdf.
        /// html, md and pdf produce the audit report.
        #[arg(long, value_name = "FORMAT")]
        format: Option<String>,
        /// Build the audit report (scope, findings with file:line and the
        /// command that reproduces each, confirmed / to-confirm sections).
        /// Implied by --format html|md|pdf.
        #[arg(long)]
        audit: bool,
        /// File to write the audit to (default rapport-audit-<repo>.<ext>)
        #[arg(short, long, value_name = "FILE")]
        output: Option<String>,
        /// Git history window in days for the audit (default 365)
        #[arg(long, value_name = "DAYS")]
        since: Option<u32>,
        /// Annotations file read at generation (the consultant's verdicts).
        /// Default .codeexplorer/audit-annotations.json; a skeleton is written
        /// there on the first run.
        #[arg(long, value_name = "FILE")]
        annotations: Option<String>,
        /// Replace web and e-mail addresses written in annotation notes by
        /// "(adresse retirée)" so the report carries none.
        #[arg(long)]
        redact_notes: bool,
        #[command(flatten)]
        third_party: commands::third_party::ThirdPartyArgs,
    },
    /// Test LLM configuration (validate API key and connectivity)
    #[command(after_help = "Examples:\n  code-explorer config test")]
    Config {
        /// Subcommand: test
        action: String,
    },
    /// List all source files involved in a feature (BFS traversal from a symbol)
    #[command(
        after_help = "Examples:\n  code-explorer trace-files LetterController\n  code-explorer trace-files CustomerService --depth 3 --json"
    )]
    TraceFiles {
        /// Symbol name to trace from (controller, service, class, method)
        target: String,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Maximum traversal depth (default: 3)
        #[arg(long, default_value = "3")]
        depth: usize,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Generate Mermaid diagrams from the knowledge graph
    #[command(
        after_help = "Examples:\n  code-explorer diagram LetterController --type flowchart\n  code-explorer diagram CustomerService --format slides\n  code-explorer diagram LetterController --type class --output diagram.md"
    )]
    Diagram {
        #[command(flatten)]
        storage: StorageArgs,
        /// Symbol name to diagram
        target: String,
        /// Diagram type: flowchart, sequence, or class
        #[arg(long, default_value = "flowchart")]
        r#type: String,
        /// Output format: mermaid, slides
        #[arg(long, default_value = "mermaid")]
        format: String,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Output to file instead of stdout
        #[arg(short, long)]
        output: Option<String>,
    },
    /// Import execution traces (log files) to enrich the knowledge graph
    #[command(
        after_help = "Examples:\n  code-explorer trace-import D:\\logs\\production.log\n  code-explorer trace-import trace.csv --path C:\\repos\\MyProject"
    )]
    TraceImport {
        /// Path to the log/trace file
        file: String,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
    },

    /// Generate documentation from an execution trace using LLM
    #[command(
        after_help = "Examples:\n  code-explorer trace-doc trace.json\n  code-explorer trace-doc trace.json --output doc.md"
    )]
    TraceDoc {
        /// Path to the JSON trace file
        file: String,
        /// Output file for the documentation (markdown)
        #[arg(short, long)]
        output: Option<String>,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
    },

    /// Import external documentation (Markdown, DOCX) for GraphRAG
    #[command(
        after_help = "Examples:\n  code-explorer rag-import ./docs\n  code-explorer rag-import D:\\Specs --path C:\\repos\\MyProject\n\nSupported formats: .md (Markdown), .docx (Microsoft Word OOXML). Other files are silently skipped."
    )]
    RagImport {
        /// Path to the documentation directory
        docs_dir: String,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
    },

    /// Analyze tracing coverage and detect dead code
    #[command(
        after_help = "Examples:\n  code-explorer coverage LetterService\n  code-explorer coverage --json\n  code-explorer coverage LetterService --path C:\\repos\\sample-app"
    )]
    Coverage {
        #[command(flatten)]
        storage: StorageArgs,
        /// Class/Service name to analyze (omit for global report)
        target: Option<String>,
        /// Path to the repository (defaults to current directory)
        #[arg(short, long)]
        path: Option<String>,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        /// Trace the full call flow and show coverage along the chain
        #[arg(long)]
        trace: bool,
        #[command(flatten)]
        third_party: commands::third_party::ThirdPartyArgs,
    },
    /// Lint generated documentation before delivery (residual TODOs, broken
    /// links, unfilled GNX anchors, missing §4 Algorithmes per project template).
    /// Exits with code 2 if no Markdown page is found or any issue is RED.
    #[command(
        after_help = "Examples:\n  code-explorer validate-docs\n  code-explorer validate-docs --repo C:\\repos\\sample-app\n  code-explorer validate-docs --docs-dir C:\\repos\\sample-app\\livrables\\2026-04-26\n  code-explorer validate-docs --json"
    )]
    ValidateDocs {
        /// Path to the repository (defaults to current directory)
        #[arg(long)]
        repo: Option<String>,
        /// Override the docs directory (default: <repo>/.codeexplorer/docs).
        /// Use this to validate a custom output directory, e.g. one set via
        /// `code-explorer generate --output-dir`.
        #[arg(long)]
        docs_dir: Option<String>,
        /// Output the JSON report to stdout instead of the colored console summary
        #[arg(long)]
        json: bool,
    },
    /// Process a Word questionnaire from the CLI (see `code-explorer workdoc --help`)
    Workdoc {
        /// Arguments forwarded to the workdoc command parser.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

/// Windows gives the main thread a 1 MiB stack, and the CLI future (every
/// subcommand's state machine lives in it) outgrew that on 2026-09-09: each
/// invocation died with « thread 'main' has overflowed its stack » before
/// parsing its arguments. Run the real entry point on a thread with a wide
/// stack and keep its future on the heap.
const MAIN_STACK_BYTES: usize = 64 * 1024 * 1024;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == "hook-guide") && args.next().is_none() {
        commands::hook_guide::run();
        return Ok(());
    }
    // Keep Rust's ignored SIGPIPE: the shared handler turns EPIPE into exit 0.
    closed_pipe::install_panic_hook();

    let worker = std::thread::Builder::new()
        .name("code-explorer-main".to_string())
        .stack_size(MAIN_STACK_BYTES)
        .spawn(|| -> anyhow::Result<()> {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            runtime.block_on(Box::pin(async_main()))
        })?;
    match worker.join() {
        Ok(Err(err)) if closed_pipe::is_closed_pipe_anyhow(&err) => {
            std::process::exit(closed_pipe::EXIT_CODE)
        }
        Ok(result) => result,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

async fn async_main() -> anyhow::Result<()> {
    let raw_args: Vec<String> = std::env::args().collect();
    if raw_args.get(1).is_some_and(|arg| arg == "workdoc") {
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_writer(std::io::stderr)
            .finish();
        let _ = tracing::subscriber::set_global_default(subscriber);
        return commands::workdoc::run_from_args(raw_args.into_iter().skip(2).collect()).await;
    }

    let cli = Cli::parse();

    // Initialize logging
    let log_level = match &cli.command {
        Commands::Analyze { verbose, .. } if *verbose => tracing::Level::DEBUG,
        Commands::Analyze { .. } => tracing::Level::WARN,
        // Keep ONNX runtime's INFO diagnostics out of embedding progress;
        // warnings and errors remain visible, as they do for stdio MCP.
        Commands::Mcp { .. } | Commands::Embed { .. } => tracing::Level::WARN,
        _ => tracing::Level::INFO,
    };

    // For MCP mode, log to stderr to avoid polluting stdout JSON-RPC
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(log_level)
        .with_writer(std::io::stderr)
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("Failed to set tracing subscriber");

    match cli.command {
        Commands::Analyze {
            storage,
            path,
            force,
            embeddings,
            verbose,
            skip_git,
            include_generated,
            incremental,
            saved_options,
            llm_enrich,
            llm_token_budget,
            llm_max_symbols,
            include_docs,
            no_docs,
            exclude,
            include,
            no_default_excludes,
            max_files,
            report_file,
            third_party,
        } => {
            let docs = match (include_docs, no_docs) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            };
            commands::analyze::run(
                &path,
                &storage.resolve()?,
                commands::analyze::AnalyzeOptions {
                    force,
                    embeddings,
                    verbose,
                    skip_git,
                    incremental,
                    saved_options,
                    llm_enrich,
                    llm_token_budget,
                    llm_max_symbols,
                    include_docs: docs,
                    walk: commands::analyze::WalkOptions {
                        exclude,
                        include,
                        no_default_excludes,
                        max_files,
                        third_party,
                        include_generated,
                    },
                    quiet: false,
                    report_file,
                },
            )
            .await
        }
        Commands::Mcp {
            storage,
            repo,
            sfd_tools,
            all_tools,
            allow_update,
        } => {
            commands::mcp::run(
                repo.as_deref(),
                sfd_tools,
                all_tools,
                allow_update,
                storage.resolve()?,
            )
            .await
        }
        Commands::Login => match auth::login().await {
            Ok(()) => Ok(()),
            Err(e) => Err(anyhow::anyhow!("login failed: {e}")),
        },
        Commands::Logout => match auth::clear() {
            Ok(()) => {
                println!("Cleared cached ChatGPT credentials.");
                Ok(())
            }
            Err(e) => Err(anyhow::anyhow!("logout failed: {e}")),
        },
        Commands::Serve {
            storage,
            port,
            host,
            insecure_no_auth,
            sfd_tools,
            all_tools,
        } => {
            commands::serve::run(
                port,
                &host,
                insecure_no_auth,
                sfd_tools,
                all_tools,
                storage.resolve()?,
            )
            .await
        }
        Commands::ServeChat {
            repo,
            host,
            port,
            ui,
            config,
        } => code_explorer_mcp::transport::chat::serve(&repo, &host, port, ui, config).await,
        Commands::List { storage, json, all } => {
            commands::list::run(json, all, &storage.resolve()?)
        }
        Commands::Status {
            storage,
            path,
            repo,
            json,
        } => commands::status::run(
            path.as_deref().or(repo.as_deref()),
            json,
            &storage.resolve()?,
        ),
        Commands::Doctor {
            storage,
            path,
            json,
            secrets,
        } => {
            let code = if secrets {
                commands::doctor::check_secret_store(json)?
            } else {
                commands::doctor::run(&path, json, &storage.resolve()?)?
            };
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Commands::Clean {
            force,
            all,
            storage,
        } => commands::clean::run(force, all, storage),
        Commands::Query {
            storage,
            query,
            repo,
            limit,
            file_type,
            page,
            offset,
            list_id,
            compact,
            include_third_party,
            rerank,
            hybrid,
        } => {
            commands::query_cmd::run(
                &query,
                repo.as_deref(),
                &storage.resolve()?,
                commands::query_cmd::QueryOptions {
                    limit,
                    file_type: file_type.as_deref(),
                    page,
                    offset,
                    list_id: list_id.as_deref(),
                    compact,
                    include_third_party,
                    rerank,
                    hybrid_mode: hybrid,
                },
            )
            .await
        }
        Commands::Embed {
            fetch_model,
            model,
            tokenizer,
            repo,
            dim,
            batch,
            max_tokens,
            no_token_type_ids,
        } => {
            commands::embed::run(
                fetch_model,
                model.as_deref(),
                tokenizer.as_deref(),
                repo.as_deref(),
                dim,
                batch,
                max_tokens,
                no_token_type_ids,
            )
            .await
        }
        Commands::Context {
            storage,
            name,
            repo,
            exclude_tests,
            with_source,
        } => {
            commands::context_cmd::run(
                &name,
                repo.as_deref(),
                exclude_tests,
                with_source,
                &storage.resolve()?,
            )
            .await
        }
        Commands::Demo { path, symbol } => {
            commands::demo::run(path.as_deref(), symbol.as_deref()).await
        }
        Commands::Impact {
            storage,
            target,
            repo,
            direction,
            no_owner_expansion,
            exclude_tests,
            depth,
            expand_owners,
        } => {
            commands::impact_cmd::run(
                &target,
                repo.as_deref(),
                &direction,
                depth as usize,
                code_explorer_core::impact::ImpactOptions {
                    expand_owners,
                    exclude_tests,
                },
                no_owner_expansion,
                &storage.resolve()?,
            )
            .await
        }
        Commands::Path {
            storage,
            from,
            to,
            rel,
            max_depth,
            repo,
            json,
        } => {
            commands::path_cmd::run(
                &from,
                &to,
                &rel,
                max_depth,
                repo.as_deref(),
                json,
                &storage.resolve()?,
            )
            .await
        }
        Commands::Cypher {
            storage,
            query,
            repo,
        } => commands::cypher_cmd::run(&query, repo.as_deref(), &storage.resolve()?).await,
        Commands::Setup => commands::setup::run(),
        Commands::McpInstall {
            scope,
            client,
            detect,
            dry_run,
            json,
            opencode_major,
        } => commands::mcp_install::run(
            scope,
            client.as_deref(),
            detect,
            dry_run,
            json,
            opencode_major,
        ),
        Commands::Hook { action } => commands::hook::run(action),
        Commands::HookGuide => {
            commands::hook_guide::run();
            Ok(())
        }
        Commands::Shell { path } => commands::shell::run(path.as_deref()).await,
        Commands::Generate {
            json,
            allow_external_ai,
            enrich_token_budget,
            what,
            path,
            output_dir,
            input,
            enrich,
            include_authors,
            enrich_profile,
            lang,
            enrich_lang,
            enrich_citations,
            enrich_only,
            retry_queue,
            retry_at,
            traces_dir,
            kroki_url,
        } => {
            if let Some(url) = kroki_url {
                std::env::set_var("CODE_EXPLORER_KROKI_URL", url);
            }
            if json {
                return commands::generate::run_json(
                    path.as_deref(),
                    output_dir.as_deref(),
                    enrich || enrich_only || retry_queue,
                );
            }
            commands::generate::run(
                &what,
                path.as_deref(),
                output_dir.as_deref(),
                enrich,
                include_authors,
                &enrich_profile,
                &lang,
                enrich_lang.as_deref(),
                enrich_citations,
                enrich_only,
                retry_queue,
                retry_at.as_deref(),
                traces_dir.as_deref(),
                input.as_deref(),
                allow_external_ai,
                enrich_token_budget,
            )
        }
        Commands::Watch { storage, path } => {
            commands::watch::run(path.as_deref(), &storage.resolve()?).await
        }
        Commands::Dashboard { path } => commands::dashboard::run(path.as_deref()),
        Commands::Hotspots {
            since,
            path,
            json,
            third_party,
        } => commands::hotspots::run(since, path.as_deref(), json, &third_party),
        Commands::Coupling {
            min,
            since,
            path,
            json,
            third_party,
        } => commands::coupling_cmd::run(min, since, path.as_deref(), json, &third_party),
        Commands::Ownership {
            path,
            json,
            third_party,
        } => commands::ownership_cmd::run(path.as_deref(), json, &third_party),
        Commands::Ask {
            question,
            path,
            allow_writes,
        } => commands::ask::run(&question, path.as_deref(), allow_writes).await,
        Commands::Report {
            path,
            json,
            format,
            audit,
            output,
            since,
            annotations,
            redact_notes,
            third_party,
        } => commands::report::run(commands::report::ReportArgs {
            path,
            json,
            format,
            audit,
            output,
            since,
            annotations,
            redact_notes,
            third_party,
        }),
        Commands::Config { action } => match action.as_str() {
            "test" => tokio::task::spawn_blocking(commands::config_cmd::run_test)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e))?,
            _ => {
                println!(
                    "Unknown config action: {}. Use 'code-explorer config test'.",
                    action
                );
                Ok(())
            }
        },
        Commands::TraceFiles {
            target,
            path,
            depth,
            json,
        } => commands::trace_files::run(&target, path.as_deref(), depth, json),
        Commands::Diagram {
            storage,
            target,
            r#type,
            format,
            path,
            output,
        } => commands::diagram::run(
            &target,
            &r#type,
            &format,
            path.as_deref(),
            output.as_deref(),
            &storage.resolve()?,
        ),
        Commands::TraceImport { file, path } => commands::trace_import::run(&file, path.as_deref()),
        Commands::RagImport { docs_dir, path } => {
            commands::rag_import::run(&docs_dir, path.as_deref())
        }
        Commands::TraceDoc { file, output, path } => {
            commands::trace_doc::run(&file, output.as_deref(), path.as_deref()).await
        }
        Commands::Coverage {
            storage,
            target,
            path,
            json,
            trace,
            third_party,
        } => commands::coverage::run(
            target.as_deref(),
            path.as_deref(),
            json,
            trace,
            &third_party,
            &storage.resolve()?,
        ),
        Commands::ValidateDocs {
            repo,
            docs_dir,
            json,
        } => commands::validate_docs::run(repo.as_deref(), docs_dir.as_deref(), json),
        Commands::Workdoc { args } => commands::workdoc::run_from_args(args).await,
    }
}

pub use code_explorer_core::trf;

#[cfg(test)]
mod help_tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn analyze_help_lists_every_default_exclusion_without_an_ellipsis() {
        let cmd = Cli::command();
        let analyze = cmd.find_subcommand("analyze").expect("analyze");
        let arg = analyze
            .get_arguments()
            .find(|a| a.get_id().as_str() == "no_default_excludes")
            .expect("flag");
        let help = arg.get_help().expect("help").to_string();
        assert!(
            !help.contains("..."),
            "the full default list must be written out:\n{help}"
        );
        for name in code_explorer_core::config::exclusions::DEFAULT_EXCLUDE_DIRS {
            assert!(
                help.contains(name),
                "missing default exclusion `{name}` in:\n{help}"
            );
        }
        for glob in code_explorer_core::config::exclusions::DEFAULT_EXCLUDE_GLOBS {
            assert!(
                help.contains(glob),
                "missing default glob `{glob}` in:\n{help}"
            );
        }
        assert!(help.contains("packages"), "{help}");
        assert!(help.contains("packages.config"), "{help}");
        assert!(help.contains(".nupkg"), "{help}");
    }
}
