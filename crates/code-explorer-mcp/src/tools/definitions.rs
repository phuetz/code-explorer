//! JSON Schema definitions for the MCP tools.
//!
//! Each tool has a name, description, and inputSchema following the MCP spec.

use serde_json::{json, Value};

/// A single MCP tool definition.
pub struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

/// Return definitions for all MCP tools.
pub fn tool_definitions() -> Vec<ToolDefinition> {
    tool_definitions_with_sfd(false)
}

pub fn is_sfd_tool(name: &str) -> bool {
    matches!(name, "list_sfd_pages" | "write_sfd_draft" | "validate_sfd")
}

pub fn tool_definitions_with_sfd(sfd_tools: bool) -> Vec<ToolDefinition> {
    let mut definitions = vec![
        ToolDefinition {
            name: "list_repos",
            description: "List all indexed repositories with their stats and last-indexed timestamps.",
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "query",
            description: "Natural language search across the knowledge graph. By default, groups results by Process (execution flow) with step indexes; symbols not part of any process go into `definitions`. Pass group_by_process=false for the flat list. Set offset for pagination.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Natural language search query (e.g., 'authentication middleware', 'database connection pool')"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path. Optional if only one repo is indexed."
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum results to return (default: 10)",
                        "default": 10
                    },
                    "offset": {"type": "integer", "minimum": 0, "maximum": 1000000, "description": "Start at this result; returns pagination metadata."},
                    "list_id": {"type": "string", "description": "Required when offset > 0: _meta.list_id of the previous page. A changed result list is refused; restart at offset 0."},
                    "goal": {
                        "type": "string",
                        "description": "Additional context about what you're trying to accomplish"
                    },
                    "group_by_process": {
                        "type": "boolean",
                        "description": "Group results by Process with step_index. Default: true. Set to false for the legacy flat result list.",
                        "default": true
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "context",
            description: "Get a symbol's signature, callers, callees, imports, exports, class hierarchy, related community, and optional source.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Case-sensitive symbol name, Type.member, file:member or exact node ID. Ambiguity returns explicit candidates."
                    },
                    "exclude_tests": {
                        "type": "boolean",
                        "description": "Exclude recognised test files and inline test symbols before selection and traversal (default: false)",
                        "default": false
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "uid": {
                        "type": "string",
                        "description": "Exact node ID (e.g., 'Function:src/auth.ts:validateToken')"
                    },
                    "file": {
                        "type": "string",
                        "description": "Filter to symbols in this file path"
                    },
                    "include_source": {
                        "type": "boolean",
                        "description": "Include a source excerpt of up to 120 lines and 4096 UTF-8 bytes.",
                        "default": false
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "impact",
            description: "Blast radius analysis: find everything affected by changing a symbol. Shows upstream callers, downstream callees, and transitive impact.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Symbol name or node ID to analyze"
                    },
                    "exclude_tests": {
                        "type": "boolean",
                        "description": "Exclude recognised test files and inline test symbols before selection and traversal (default: false)",
                        "default": false
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "direction": {
                        "type": "string",
                        "enum": ["upstream", "downstream", "both"],
                        "description": "Analysis direction (default: both)",
                        "default": "both"
                    },
                    "expand_owners": {
                        "type": "boolean",
                        "description": "Expand upstream through owning classes/structs (default: false). True includes broader type consumers and constructor-mediated callers.",
                        "default": false
                    },
                    "max_depth": {
                        "type": "number",
                        "description": "Maximum traversal depth (default: 5)",
                        "default": 5
                    }
                },
                "required": ["target"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "path",
            description: "Find a shortest directed path along one relationship type. Returns ordered nodes and edge evidence.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "from": {"type": "string", "description": "Source symbol name or node ID"},
                    "to": {"type": "string", "description": "Target symbol name or node ID"},
                    "rel": {"type": "string", "default": "CALLS"},
                    "max_depth": {"type": "integer", "minimum": 0,
                        "maximum": code_explorer_core::path::MAX_DEPTH,
                        "default": code_explorer_core::path::DEFAULT_MAX_DEPTH},
                    "repo": {"type": "string", "description": "Repository name or path"}
                },
                "required": ["from", "to"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "detect_changes",
            description: "Analyze uncommitted changes: parse git diff hunks, map to affected symbols, BFS upstream to impacted processes, and classify risk (none/low/medium/high).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "max_upstream_depth": {
                        "type": "number",
                        "description": "BFS depth when walking upstream from changed symbols (default: 3, max: 10)",
                        "default": 3
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "rename",
            description: "Multi-file rename: returns graph-confirmed edits (high confidence) + text-search fallback edits (for review). Defaults to dry_run=true; pass dry_run=false to actually patch files on disk.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Current symbol name or node ID"
                    },
                    "new_name": {
                        "type": "string",
                        "description": "Proposed new name"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "If true (default), return edits without modifying files. If false, apply graph_edits to disk (text_search_edits are never auto-applied).",
                        "default": true
                    }
                },
                "required": ["target", "new_name"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "cypher",
            description: "Execute a raw Cypher query against the knowledge graph. Read-only queries only.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Cypher query to execute (must be read-only, no CREATE/DELETE/SET/MERGE)"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "hotspots",
            description: "Identify file-level hotspots: files with high churn (lines added/removed) and frequent commits. These are often sources of bugs and maintenance burden.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "since_days": {
                        "type": "number",
                        "description": "Analyze commits from the last N days (default: 90)",
                        "default": 90
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum results to return (default: 20)",
                        "default": 20
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "coupling",
            description: "Analyze temporal coupling between files: find file pairs that frequently change together in commits, suggesting hidden dependencies.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "min_shared": {
                        "type": "number",
                        "description": "Minimum shared commits to report a coupling (default: 3)",
                        "default": 3
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum results to return (default: 20)",
                        "default": 20
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "ownership",
            description: "Analyze code ownership by author: shows primary author, ownership percentage, and contributor distribution for each file.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum results to return (default: 20)",
                        "default": 20
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "coverage",
            description: "Analyze static instrumentation and liveness provenance. Zero incoming calls means unknown usage; runtime coverage is not measured.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Optional class/service name to analyze. If omitted, returns global coverage stats."
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "diagram",
            description: "Generate a Mermaid diagram for a code symbol: flowchart (call graph), sequence (interaction), or class (hierarchy).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Symbol name to generate diagram for (class, controller, service, etc.)"
                    },
                    "type": {
                        "type": "string",
                        "enum": ["flowchart", "sequence", "class"],
                        "description": "Diagram type (default: flowchart)",
                        "default": "flowchart"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    }
                },
                "required": ["target"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "report",
            description: "Generate a code health report combining graph stats, hotspots, coupling, and ownership into a grade (A-E).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "search_processes",
            description: "Search business process flows in the graph. Use when the question involves a workflow, business process, or multi-step operation.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Text to match against process names/descriptions. Empty lists top processes."
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum processes to return (default: 10)",
                        "default": 10
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "analyze_execution_trace",
            description: "Analyze an execution trace (e.g., a JSON or NDJSON log file) to map chronological steps against the knowledge graph, retrieving the source code and parameter values for each step. Ideal for documenting business processes.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "trace_file": {
                        "type": "string",
                        "description": "Absolute path to the execution trace JSON/NDJSON file"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    }
                },
                "required": ["trace_file"],
                "additionalProperties": false
            }),
        },
        // ── New tools (search_code, read_file, get_insights, save_memory) ──
        ToolDefinition {
            name: "search_code",
            description: "Search symbols with source snippets, callers, and callees (up to 5 per direction, with totals/truncation flags). If no symbols match, search case-sensitive literal text in indexed readable files up to 1 MiB; literal hits contain filePath, startLine, snippet and matchType=literal. This does not scan unindexed or sensitive files. Pass `rerank: true` for LLM reranking (requires ~/.codeexplorer/chat-config.json) and/or `hybrid: true` for BM25 + embeddings (requires code-explorer embed). Both fall back to BM25 on failure. Set offset for pagination; offset cannot be combined with rerank.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query (symbol names, keywords, file paths)"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum results (default: 8, max: 20)",
                        "default": 8
                    },
                    "offset": {"type": "integer", "minimum": 0, "maximum": 1000000, "description": "Start at this result; returns pagination metadata. Incompatible with rerank."},
                    "list_id": {"type": "string", "description": "Required when offset > 0: _meta.list_id of the previous page. A changed result list is refused; restart at offset 0."},
                    "rerank": {
                        "type": "boolean",
                        "description": "Post-process top-20 BM25 with an LLM reranker (default: false)",
                        "default": false
                    },
                    "hybrid": {
                        "type": "boolean",
                        "description": "Reorder lexical matches with semantic embeddings via Reciprocal Rank Fusion, then append up to 20 semantic neighbours marked matchType=semantic after every lexical or literal match. Requires `code-explorer embed` to have populated .codeexplorer/embeddings.bin (default: false).",
                        "default": false
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "read_file",
            description: "Read source file contents with optional line range. Returns the code along with graph context: symbols defined in this file and any enrichment metadata.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "File path relative to the repository root"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "start_line": {
                        "type": "number",
                        "description": "First line to read (1-based, default: 1)"
                    },
                    "end_line": {
                        "type": "number",
                        "description": "Last line to read (default: start_line + 100)"
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_insights",
            description: "Get enrichment insights for an exact case-sensitive symbol: liveness provenance, call evidence, complexity, instrumentation and community context. Ambiguous names return candidates.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol": {
                        "type": "string",
                        "description": "Symbol name or node ID"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    }
                },
                "required": ["symbol"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "save_memory",
            description: "Persist a fact or insight to memory for retrieval across sessions. Useful for recording architectural decisions, discovered patterns, or project conventions.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "fact": {
                        "type": "string",
                        "description": "The fact or insight to remember"
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["global", "project"],
                        "description": "Storage scope: global (across all repos) or project (repo-specific)",
                        "default": "project"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Repository name (required for project scope)"
                    }
                },
                "required": ["fact"],
                "additionalProperties": false
            }),
        },
        // ── Code Quality Suite (Theme A) ───────────────────────────
        ToolDefinition {
            name: "find_cycles",
            description: "Detect circular dependencies via strongly connected components (Tarjan). Scope: 'imports' (File→File) or 'calls' (Method→Method). Returns sorted component members and edge evidence, confidence and possible interface dispatch. Severity describes size, not runtime risk.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["imports", "calls"],
                        "description": "Cycle scope: 'imports' (File->File) or 'calls' (Method->Method). Default: 'imports'.",
                        "default": "imports"
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum cycles to return (default: 50, max: 100)",
                        "default": 50
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "find_similar_code",
            description: "Find duplicate / near-duplicate code using Rabin-Karp rolling hash on normalized tokens. Returns clusters of Method/Function nodes that share token windows, filtered by Jaccard similarity.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "min_tokens": {
                        "type": "number",
                        "description": "Minimum window size in tokens (default: 30)",
                        "default": 30
                    },
                    "threshold": {
                        "type": "number",
                        "description": "Jaccard similarity threshold [0.0, 1.0] (default: 0.9)",
                        "default": 0.9
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum clusters to return (default: 50, max: 100)",
                        "default": 50
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "list_todos",
            description: "List TODO/FIXME/HACK/XXX markers found in source comments. Each entry includes kind, text, file, and line. Results ordered by severity (FIXME > HACK > TODO > XXX).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "severity": {
                        "type": "string",
                        "enum": ["TODO", "FIXME", "HACK", "XXX"],
                        "description": "Filter by marker kind (default: all)"
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum markers to return (default: 200, max: 500)",
                        "default": 200
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_complexity",
            description: "Get cyclomatic complexity report for the repo: global averages, percentiles, severity buckets, per-module stats, and top-N most complex functions/methods.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "threshold": {
                        "type": "number",
                        "description": "Only list symbols with complexity >= this value (default: 0)",
                        "default": 0
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum symbols in top_symbols list (default: 50, max: 200)",
                        "default": 50
                    }
                },
                "additionalProperties": false
            }),
        },
        // ── Schema & API Inventory (Theme D) ───────────────────────
        ToolDefinition {
            name: "list_endpoints",
            description: "List REST/GraphQL endpoints extracted from the codebase (Express, Next.js, FastAPI, Flask, Spring, ASP.NET MVC). Each entry includes HTTP method, route pattern, framework, source file, and the resolved handler method ID when available.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "method": {
                        "type": "string",
                        "description": "Filter by HTTP method (GET, POST, PUT, DELETE, PATCH). Case-insensitive."
                    },
                    "pattern": {
                        "type": "string",
                        "description": "Substring filter applied to the route (case-insensitive)."
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum endpoints to return (default: 200, max: 500)",
                        "default": 200
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "list_db_tables",
            description: "List database tables discovered from SQL migrations, Prisma schemas, SQLAlchemy/TypeORM classes, or EF6 DbContexts. Each entry includes column count and foreign-key reference count.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum tables to return (default: 200, max: 500)",
                        "default": 200
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "list_env_vars",
            description: "List environment variables declared in config files (.env, appsettings.json, application.yml) and referenced in code (process.env.X, os.getenv, Environment.GetEnvironmentVariable). Flags unused declarations and undeclared references for audit.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "unused_only": {
                        "type": "boolean",
                        "description": "When true, returns only variables declared but never referenced (audit mode).",
                        "default": false
                    },
                    "limit": {
                        "type": "number",
                        "description": "Maximum vars to return (default: 200, max: 1000)",
                        "default": 200
                    }
                },
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_endpoint_handler",
            description: "Resolve the handler method for a given endpoint (route + method) and return its first-degree call neighborhood (callers + callees).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "route": {
                        "type": "string",
                        "description": "Route path as discovered by list_endpoints (e.g. '/api/users/:id')."
                    },
                    "method": {
                        "type": "string",
                        "description": "HTTP method (GET, POST, PUT, DELETE, PATCH)."
                    }
                },
                "required": ["route", "method"],
                "additionalProperties": false
            }),
        },
        // ── SFD doc-authoring workflow (P1.1) ────────────────────────────
        // List existing module pages + drafts so an agent (or UI) can pick a
        // target before writing. Mirrors the desktop chat tool of the same
        // name; the lib lives in `code-explorer-rag::sfd`.
        ToolDefinition {
            name: "list_sfd_pages",
            description: "List existing SFD module pages under .codeexplorer/docs/modules/ and any in-progress drafts under .codeexplorer/docs/_drafts/. Use before write_sfd_draft to know what already exists.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    }
                },
                "additionalProperties": false
            }),
        },
        // Writes Markdown into `_drafts/`, never `modules/`. Atomic
        // (.tmp → rename) + path-traversal sandboxed.
        ToolDefinition {
            name: "write_sfd_draft",
            description: "Write Markdown content into .codeexplorer/docs/_drafts/<page>. Drafts are isolated from the live modules/ tree; promotion stays a deliberate user action. Page name is sandboxed (no '..', '\\', or absolute paths).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "page": {
                        "type": "string",
                        "description": "File name ending in lowercase .md, e.g. 'dossiers.md'. No path traversal."
                    },
                    "content": {
                        "type": "string",
                        "description": "Full Markdown body for the draft. Will overwrite any existing draft of the same name."
                    }
                },
                "required": ["page", "content"],
                "additionalProperties": false
            }),
        },
        // Runs the same pre-delivery linter the CLI `validate-docs` command
        // uses; returns a structured RED/YELLOW report.
        ToolDefinition {
            name: "validate_sfd",
            description: "Run the pre-delivery linter (residual TODO/TBD, unfilled GNX:* anchors, broken links, short sections, missing §4 Algorithmes). Returns RED/YELLOW counts plus per-page issue details. Zero Markdown pages is RED. Pass path='_drafts' to lint only drafts.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Repository name or path"
                    },
                    "path": {
                        "type": "string",
                        "description": "Sub-directory under .codeexplorer/docs/ to validate (e.g. '_drafts'). Empty = full docs tree.",
                        "default": ""
                    }
                },
                "additionalProperties": false
            }),
        },
    ];
    definitions.retain(|tool| sfd_tools || !is_sfd_tool(tool.name));
    definitions
}

/// Convert tool definitions to the JSON format expected by MCP tools/list.
pub fn tools_list_json() -> Value {
    tools_list_json_for_profile(false, false)
}

pub fn tools_list_json_with_sfd(sfd_tools: bool) -> Value {
    tools_list_json_for_profile(sfd_tools, false)
}

pub fn is_essential_tool(name: &str) -> bool {
    matches!(
        name,
        "list_repos"
            | "query"
            | "context"
            | "impact"
            | "path"
            | "cypher"
            | "search_code"
            | "read_file"
    )
}

/// The tool that writes an index. It is kept apart from [`tool_definitions`],
/// from which chats and network servers choose what they offer: only a backend
/// that was given the means to run an analysis publishes it.
pub fn update_index_definition() -> Value {
    use crate::backend::update::{DEFAULT_WAIT_SECONDS, MAX_WAIT_SECONDS};
    json!({
        "name": "update_index",
        "description": "Bring an indexed repository up to date after files were edited, added, moved or deleted. Only changed files are parsed again; the other tools then answer from the new graph. Returns the counts, or status=running when the update outlasts wait_seconds: call again to get the result.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "repo": {
                    "type": "string",
                    "description": "Registered repository name or path; defaults to launch directory."
                },
                "wait_seconds": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_WAIT_SECONDS,
                    "default": DEFAULT_WAIT_SECONDS,
                    "description": "Answer after this delay even if the update is still running."
                }
            },
            "additionalProperties": false
        }
    })
}

pub fn tool_enabled(name: &str, sfd_tools: bool, all_tools: bool) -> bool {
    if is_sfd_tool(name) {
        sfd_tools
    } else {
        all_tools || is_essential_tool(name)
    }
}

/// Keep the complete catalog opt-in. Compact essential descriptions retain all arguments.
pub fn tools_list_json_for_profile(sfd_tools: bool, all_tools: bool) -> Value {
    let tools: Vec<Value> = tool_definitions_with_sfd(sfd_tools)
        .into_iter()
        .filter(|t| tool_enabled(t.name, sfd_tools, all_tools))
        .map(|mut t| {
            if !all_tools {
                compact_essential(&mut t);
            }
            json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": t.input_schema
            })
        })
        .collect();

    json!({ "tools": tools })
}

fn compact_essential(tool: &mut ToolDefinition) {
    tool.description = match tool.name {
        "list_repos" => "List indexed repositories.",
        "query" => "Find code and flows. Set offset for pagination.",
        "context" => "Symbol signature and relationships. Ambiguous names return candidates.",
        "impact" => "Transitive callers/callees. Set expand_owners=false for call-only chains.",
        "path" => "Shortest directed path with edge evidence.",
        "cypher" => "Read-only Cypher over the graph; use File nodes for paths.",
        "search_code" => {
            "Search snippets; offset paginates without rerank. Hybrid/rerank need models."
        }
        "read_file" => "Read source lines with symbol context.",
        _ => return,
    };
    if let Some(props) = tool.input_schema["properties"].as_object_mut() {
        for (name, schema) in props {
            let description = match name.as_str() {
                "repo" => Some("Repository name/path; defaults to launch directory."),
                "name" | "target" => Some("Symbol, Type.member, file:member or node ID."),
                "expand_owners" => Some("Include owning classes/structs."),
                "group_by_process" => Some("Group by execution flow."),
                "uid" => Some("Exact node ID."),
                "file" => Some("File path filter."),
                "include_source" => Some("Include source (120 lines, 4096 bytes max)."),
                "hybrid" => Some("Fuse embeddings with BM25."),
                "rerank" => Some("LLM reranking."),
                "list_id" => {
                    Some("Required if offset > 0: previous _meta.list_id; mismatch: restart at 0.")
                }
                _ => None,
            };
            if let Some(description) = description {
                schema["description"] = json!(description);
            } else if let Some(object) = schema.as_object_mut() {
                object.remove("description");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tool_definitions_count() {
        assert_eq!(tool_definitions().len(), 28);
    }

    #[test]
    fn test_tool_names() {
        let tools = tool_definitions();
        let names: Vec<&str> = tools.iter().map(|t| t.name).collect();
        assert!(names.contains(&"list_repos"));
        assert!(names.contains(&"query"));
        assert!(names.contains(&"context"));
        assert!(names.contains(&"impact"));
        assert!(names.contains(&"path"));
        assert!(names.contains(&"detect_changes"));
        assert!(names.contains(&"rename"));
        assert!(names.contains(&"cypher"));
        assert!(names.contains(&"hotspots"));
        assert!(names.contains(&"coupling"));
        assert!(names.contains(&"ownership"));
        assert!(names.contains(&"coverage"));
        assert!(names.contains(&"diagram"));
        assert!(names.contains(&"report"));
        assert!(names.contains(&"search_processes"));
        assert!(names.contains(&"analyze_execution_trace"));
        assert!(names.contains(&"search_code"));
        assert!(names.contains(&"read_file"));
        assert!(names.contains(&"get_insights"));
        assert!(names.contains(&"save_memory"));
        assert!(names.contains(&"find_cycles"));
        assert!(names.contains(&"find_similar_code"));
        assert!(names.contains(&"list_todos"));
        assert!(names.contains(&"get_complexity"));
        // Schema & API Inventory (Theme D)
        assert!(names.contains(&"list_endpoints"));
        assert!(names.contains(&"list_db_tables"));
        assert!(names.contains(&"list_env_vars"));
        assert!(names.contains(&"get_endpoint_handler"));
        // SFD doc-authoring workflow (P1.1)
        assert!(!names.contains(&"list_sfd_pages"));
        assert!(!names.contains(&"write_sfd_draft"));
        assert!(!names.contains(&"validate_sfd"));
    }

    #[test]
    fn test_tools_list_json() {
        let json = tools_list_json();
        let tools = json["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);
        assert!(tools.iter().any(|tool| tool["name"] == "path"));
        let context = tools.iter().find(|tool| tool["name"] == "context").unwrap();
        let include_source = &context["inputSchema"]["properties"]["include_source"];
        assert_eq!(include_source["type"], "boolean");
        assert_eq!(include_source["default"], false);
        for tool in tools {
            assert!(tool.get("name").is_some());
            assert!(tool.get("description").is_some());
            assert!(tool.get("inputSchema").is_some());
        }
    }

    #[test]
    fn essential_catalog_budget_and_full_opt_in() {
        let catalog = tools_list_json();
        for name in ["query", "search_code"] {
            let tool = catalog["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == name)
                .unwrap();
            assert_eq!(
                tool["inputSchema"]["properties"]["offset"]["type"],
                "integer"
            );
        }
        let essential = tools_list_json();
        let names: Vec<_> = essential["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 8);
        assert!(names.iter().all(|name| is_essential_tool(name)));
        assert!(serde_json::to_vec(&essential).unwrap().len() < 4_600);
        assert_eq!(
            tools_list_json_for_profile(false, true)["tools"]
                .as_array()
                .unwrap()
                .len(),
            28
        );
        assert_eq!(
            tools_list_json_for_profile(true, true)["tools"]
                .as_array()
                .unwrap()
                .len(),
            31
        );
        assert_eq!(
            tools_list_json_with_sfd(true)["tools"]
                .as_array()
                .unwrap()
                .len(),
            11
        );
    }

    #[test]
    fn test_query_tool_has_required_field() {
        let tools = tool_definitions();
        let query_tool = tools.iter().find(|t| t.name == "query").unwrap();
        let required = query_tool.input_schema["required"].as_array().unwrap();
        assert!(required.contains(&json!("query")));
    }
}
