<div align="center">

<img src="https://img.shields.io/badge/🧭-Code_Explorer-4f46e5?style=for-the-badge&labelColor=0f172a" alt="Code Explorer"/>

# Code Explorer

### The code-intelligence layer for AI coding agents

<p align="center">
  <a href="https://github.com/phuetz/code-explorer/actions/workflows/ci.yml"><img src="https://github.com/phuetz/code-explorer/actions/workflows/ci.yml/badge.svg" alt="CI"/></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-BSL_1.1-3b82f6?style=flat-square" alt="License: Business Source License 1.1"/></a>
  <img src="https://img.shields.io/badge/Rust-1.88+-ce422b?style=flat-square&logo=rust" alt="Rust"/>
  <img src="https://img.shields.io/badge/languages-14-22c55e?style=flat-square" alt="14 languages"/>
  <a href="https://modelcontextprotocol.io/"><img src="https://img.shields.io/badge/MCP-7_essential_tools-a855f7?style=flat-square" alt="MCP server"/></a>
  <img src="https://img.shields.io/badge/tests-1007-16a34a?style=flat-square" alt="1007 tests"/>
  <img src="https://img.shields.io/badge/runs-100%25_local-0ea5e9?style=flat-square" alt="100% local"/>
</p>

<br/>

<a href="docs/infographic-code-explorer.webp"><img src="docs/infographic-code-explorer.webp" width="900" alt="Code Explorer: your repository is parsed with tree-sitter into a knowledge graph of files, symbols, calls, dependencies and changes, queried by developers and AI agents over MCP; impact analysis and 14 languages"/></a>

<br/>

**Give Claude Code, Codex, Cursor and any MCP agent a persistent, queryable map of your *entire* codebase — so they stop re-reading files and start *knowing* your code.**

Code Explorer is a Rust engine that parses your repository into a **knowledge graph** of symbols and relationships (calls, imports, inheritance, ownership), then serves it to AI agents over the [Model Context Protocol](https://modelcontextprotocol.io/). One command answers "what calls this?" or "what breaks if I change this?" in milliseconds — using a fraction of the context an agent would burn reading source files.

<br/>

[Why it matters](#why-it-matters-for-ai-agents) ·
[Benchmarks](#benchmarks-with-vs-without) ·
[Quick Start](#quick-start) ·
[Use with your agent](#use-it-with-your-agent) ·
[Features](#features)

</div>

---

## 🚀 Why it pays off for your LLM

**Ask for calling functions by name and file, using a persistent local graph.**

One question measured on [ollama](https://github.com/ollama/ollama/tree/36a6e994d2f6c4ab94b3555185154d069e5dba87):
*“Who calls `ClientFromEnvironment`?”* Code Explorer's official 0.2.1 release returned
48 calling functions, matching a separate source oracle.

| Text counted with `o200k_base` | Tokens | What it gives |
|---|--:|---|
| MCP `context` answer | **2,071** | 48 calling functions and their files |
| Reading all 26 files found by grep | **153,705** | Source text to inspect for those functions |
| grep alone | **1,100** | 58 matching lines, without enclosing function names |

The launch candidate adds resolution evidence: the same 48 callers cost **3,739 MCP
tokens** (**1,890 CLI tokens**), measured separately with the same script and corpus.
The 2,071-token result above belongs to the official 0.2.1 release.

**No agent session was measured.** Reading whole files is one possible workflow;
grep alone or selected excerpts can cost less than the MCP answer. This is one
question on one Go repository, not a general savings factor.

[Exact commands, pinned corpus, tokenizer and limitations](docs/bench/ollama-callers.md).
The replay script saves and counts the actual CLI, MCP, grep and file texts.

```bash
code-explorer analyze /path/to/repo
code-explorer context ClientFromEnvironment --repo /path/to/repo
```

---

## What is Code Explorer?

AI coding assistants read files **one at a time, on demand**. On a real-world project (800+ files) they must read dozens of files to follow a single call chain, they start from scratch every conversation, and they fill their context window with raw source code that leaves no room to think.

Code Explorer fixes that. It **pre-indexes your whole codebase** into a graph of relationships — 50+ node types, typed edges, persisted to disk — and exposes it through **7 essential MCP tools by default** (27 with `--all-tools`). Your agent asks a question; Code Explorer returns just the relevant relationships. The agent gets a "brain" that already knows the structure, instead of rebuilding it from raw text every time.

> It's the difference between asking someone to **read a book** versus handing them the **index and table of contents**.

- **Written in Rust** — a ~77 MB release binary, no runtime; indexes thousands of files in seconds (the very largest repos in minutes).
- **14 languages** via tree-sitter — JavaScript, TypeScript, Python, Java, C, C++, C#, Go, Rust, Ruby, PHP, Kotlin, Swift, Razor.
- **MCP-native** — drops straight into Claude Code, Codex, Cursor, VS Code, or any MCP client.
- **100% local & offline** — your code never leaves your machine. No API key required to index or query.

---

## Why it matters for AI agents

|  | AI agent alone | AI agent **+ Code Explorer** |
|---|---|---|
| **Relationships** | Must read each file to discover who calls what | Pre-computed graph: instant callers, callees, hierarchy |
| **Scale** | ~50 files fit in context | Thousands of files indexed, queryable in one command |
| **Persistence** | Starts from scratch every conversation | Graph persists on disk, always available |
| **Context budget** | Reading 50 files = context full, no room to reason | Returns only the relevant edges — context stays free |
| **Impact analysis** | Near-impossible without reading the whole project | `impact PaymentService` → full blast radius in 0.3 s |
| **Refactors** | "Find every caller" = grep + hope | Typed call graph resolves real calls, not text matches |
| **Offline** | Needs an API | Works 100% local |

**In short:** an AI assistant *reads* code. Code Explorer *understands* it. Together, the agent answers structural questions instantly instead of spending its context window reconstructing them.

---

## Benchmarks: with vs without

The [callers benchmark](docs/bench/ollama-callers.md) records **2,071** tokens for the
MCP answer, **153,705** for reading the 26 source files and **1,100** for grep alone.
It uses a pinned public corpus, the official 0.2.1 release and `tiktoken` 0.12.0
(`o200k_base`). The calling-function sets match: 48 functions, 56 call sites.

No agent session was measured. These are sizes of alternative texts, with different
information content. The graph can avoid opening whole files for a structural question;
reading a few excerpts may be cheaper. Dynamic calls and general recall are outside this example.

`code-explorer demo` remains an exploratory comparison: its tokens are **estimates
(bytes/4)** and its baseline assumes reading complete files. Its automatically chosen
example favors strong production call evidence and skips tests and common logging/assertion helpers; use `--symbol` to choose your own.
It is not a tokenizer benchmark or an agent cost measurement.

### Indexing speed across languages

| Repo | Language | Files | Lines | Index time | Nodes | Edges |
|---|---|---:|---:|---:|---:|---:|
| [kubernetes](https://github.com/kubernetes/kubernetes) | Go | 17,280 | 3.6M | ~38 min | 296,358 | 1,097,538 |
| [mastodon](https://github.com/mastodon/mastodon) | Ruby | 4,055 | 264K | 17 s | 23,598 | 75,151 |
| [django](https://github.com/django/django) | Python | 2,863 | — | 22.48 s | 42,955 | 125,689 |
| [laravel](https://github.com/laravel/framework) | PHP | 2,960 | 528K | 29 s | 50,801 | 211,444 |
| [langchain4j](https://github.com/langchain4j/langchain4j) | Java | 2,869 | 376K | 16 s | 42,953 | 140,648 |
| [jellyfin](https://github.com/jellyfin/jellyfin) | C# | 2,095 | 318K | 8 s | 22,128 | 46,153 |
| [whisper.cpp](https://github.com/ggml-org/whisper.cpp) | C++ | 887 | 541K | 12 s | 26,938 | 77,501 |
| [ollama](https://github.com/ollama/ollama) | Go | 863 | 384K | 3 s | 22,982 | 70,538 |
| [tokio](https://github.com/tokio-rs/tokio) | Rust | 781 | 175K | 1.5 s | 12,413 | 27,938 |
| [TypeScript](https://github.com/microsoft/TypeScript) | TypeScript | 707 | 453K | 19 s | 30,664 | 89,976 |
| [okhttp](https://github.com/square/okhttp) | Kotlin | 640 | 133K | 4 s | 15,060 | 57,542 |

Django: measured on 2026-10-30 on a shared AMD Ryzen AI 9 HX 470 machine with a release build and a 2,863-file corpus, using `code-explorer analyze <django-copy> --force --skip-git`. Total 22.48 s, including 8.899 s in `calls`. A historical run on the same-sized corpus measured 1,268.6 s total and 1,251.9 s in `calls` under contention; the runs used different code revisions and workloads and are not a controlled comparison.

Index times vary substantially with language, repository and workload; Django and Kubernetes illustrate different costly phases. These historical measurements are not performance guarantees.

For a reproducible token comparison, follow [the pinned callers benchmark](docs/bench/ollama-callers.md).
For a local exploratory estimate:

```bash
code-explorer analyze /path/to/repo
code-explorer demo /path/to/repo --symbol GenerateHandler
code-explorer impact GenerateHandler --repo /path/to/repo --direction upstream
```

`impact` shows all symbols reached within five graph hops, with names and locations.
Upstream means called by / potentially impacted if modified; downstream means calls /
dependencies. Static reachability is evidence to inspect, not proof of a runtime failure.


---

## In action

Code Explorer ships a **React UI** — a desktop app (Tauri) and a web chat — that turns the graph into an **LLM-powered workspace**: interrogate your code in natural language and generate documentation, with the graph keeping the model's context lean.

_The React UI presents an LLM-powered chat over the code graph, with source-grounded answers and inline documentation generation._

The chat is **bring-your-own-LLM** (Ollama for free/local, or OpenAI, Anthropic, OpenRouter, Gemini, Mistral — any OpenAI-compatible endpoint via `~/.codeexplorer/chat-config.json`). For each question it pulls just the relevant graph context and sends only that to the model — so answers are precise and cheap, with modes for Q&A, deep research, feature-dev and review. The same LLM layer powers `code-explorer generate docs/wiki/html` to turn a repo into a full documentation site. Validated live (2026-06-23) with **Mistral, Ollama, DeepSeek, OpenRouter and xAI/Grok** — `code-explorer config test` connects to each, and `ask` returns graph-grounded answers (verified on Mistral and Ollama).

---

## Quick Start

```bash
# 1. Get the binary — either grab a prebuilt one (no Rust toolchain needed):
#      https://github.com/phuetz/code-explorer/releases   (Linux / macOS / Windows)
#    …or build from source (release: ~77 MB release binary):
git clone https://github.com/phuetz/code-explorer.git
cd code-explorer
cargo build --release -p code-explorer-cli
#   → binary at target/release/code-explorer  (code-explorer.exe on Windows)
#   put it on your PATH so `code-explorer` works anywhere.

# Optional: enable Magika/ONNX file-type detection for extensionless scripts
cargo build --release -p code-explorer-cli --features magika-detect

# 2. Index your project (writes a .codeexplorer/ graph inside it)
cd /path/to/your/project
code-explorer analyze .

# 3. Ask the graph — from the project directory
code-explorer context  handleLogin          # 360° view: callers, callees, imports, hierarchy
code-explorer impact   PaymentService       # blast radius, upstream + downstream
code-explorer query    "where do we verify auth"   # full-text + symbol search
code-explorer cypher   "MATCH (n:Function) RETURN n.name LIMIT 10"
```

The CLI builds with Rust alone; Node/npm are not required. The pinned Mermaid bundle is included in the source tree. Node and Playwright are only needed at runtime for local PDF/DOCX diagram rendering.


No internet, no API key needed for indexing or graph queries. (LLM features like `ask` and `--enrich` are optional and bring-your-own-key.) By default, Code Explorer selects parsers from file extensions. The optional `magika-detect` feature adds Magika-backed ONNX detection for extensionless files while keeping the normal extension path as the fast default.

---

## Install as a Claude Code plugin (one command)

The repository is its own plugin marketplace. With the `code-explorer` binary on
your `PATH` and an index built (`code-explorer analyze .`), this installs the
skill **and** the MCP server:

```bash
claude plugin marketplace add phuetz/code-explorer
claude plugin install code-explorer@code-explorer
```

Or, inside a session: `/plugin` → marketplace `phuetz/code-explorer` → install
`code-explorer`. The skill is then available as `/code-explorer:code-explorer`
and the `code-explorer` MCP tools (query, impact, context, hotspots, …) appear
in the MCP list. Remove with `claude plugin uninstall code-explorer@code-explorer`.

## Skills for Claude Code and Codex

Two drop-in skills teach an agent to *map first, then read*: query symbols,
measure the blast radius of a change, and cite `file:line` evidence instead of
grepping blindly — no plugin required:

```bash
# Run from this checkout; replace /path/to/your/repo with your project path.
# Claude Code (project-scoped; use ~/.claude/skills for every project)
mkdir -p /path/to/your/repo/.claude/skills
cp -r .claude/skills/code-explorer /path/to/your/repo/.claude/skills/
# Codex (all projects)
mkdir -p ~/.codex/skills
cp -r .codex/skills/code-explorer ~/.codex/skills/
# skills.sh
npx skills add phuetz/code-explorer
```

Pair it with the [lm-resizer](https://github.com/phuetz/lm-resizer) skill:
map first, then filter the noisy output.

## Use it with your agent

Code Explorer is an **MCP server** — connect it once and your agent gains seven essential tools by default: `list_repos`, `query`, `context`, `impact`, `cypher` (including file paths), `search_code` and `read_file`.

`code-explorer mcp --all-tools` and `code-explorer serve --all-tools` opt into the complete catalog. `--sfd-tools` adds three documentation tools to either profile. The read-only `serve-chat` scope publishes only tools it can accept.

To replay the stdio catalog contract and measure its fixed schema budget without an agent:

```bash
python3 scripts/check-mcp-catalogue.py --binary target/debug/code-explorer --output _qa/mcp-catalogue
```

Use an isolated `HOME` (the login account’s home is refused). For `scripts/prelaunch-bench.py`, place it under the output directory’s parent or set `--sandbox-root` / `CODE_EXPLORER_BENCH_ROOT` explicitly. The Claude binary defaults to `CODE_EXPLORER_CLAUDE` or the `PATH`. The script saves the actual `tools/list` results as compact UTF-8 JSON with sorted keys, calls every published tool, and estimates schema tokens with `utf8-4-v1` (one token per four bytes, rounded up). This deterministic approximation excludes provider framing and does not measure Claude's actual context usage.

**Claude Code**

```bash
cd /path/to/your/project
code-explorer analyze .
code-explorer mcp-install --client claude --scope project
# writes .mcp.json and a short managed section in CLAUDE.md / AGENTS.md; restart Claude Code
```

**What Claude gains:** a structural lookup can return calling functions and files without
opening each complete source file. In the [measured example](docs/bench/ollama-callers.md),
the official 0.2.1 MCP answer costs 2,071 tokens, compared with 153,705 for whole-file reading and
1,100 for grep alone. The graph persists across sessions. The same lookup is available
to Codex, Cursor and other MCP agents.

**Codex**

```bash
cd /path/to/your/project
code-explorer analyze .
code-explorer mcp-install --client codex --scope global
# writes the Codex user config, then restart Codex
```

Codex CLI reads MCP servers from the Codex user config (`~/.codex/config.toml` on macOS/Linux, `%USERPROFILE%\.codex\config.toml` on Windows, or `$CODEX_HOME/config.toml`). Use `--client both` when you want Claude Code project config and Codex user config from the same command.

```bash
code-explorer mcp-install --client both --scope project
```

**More clients**

```bash
code-explorer mcp-install --client cursor --scope project          # writes .cursor/mcp.json
code-explorer mcp-install --client vscode --scope project          # writes .vscode/mcp.json
code-explorer mcp-install --client claude-desktop --scope global   # writes Claude Desktop user config
code-explorer mcp-install --client both --scope project            # Claude Code project config + Codex user config
code-explorer mcp-install --client all --scope project             # Claude Code + Cursor + VS Code project configs, Codex user config
```

The stdio server uses the indexed repository in its launch directory (or the nearest indexed parent) when a tool call omits `repo`. An explicit per-call `repo` takes precedence. To pin a different default, use `code-explorer mcp --repo /path/to/project`. Outside an indexed directory, the single-repository fallback still works; multiple repositories require a selection.

Project-scope installation adds guidance to call Code Explorer first for code location, structure, callers and impact, then verify the cited source. Existing project instructions are preserved; rerunning installation updates only the delimited Code Explorer section. An empty result is a reason to inspect tests and examples, not proof that no caller exists.

The full catalog is opt-in: use `code-explorer mcp --all-tools` (MCP client `args`: `["mcp", "--all-tools"]`) or `code-explorer serve --all-tools` for HTTP. This restores the 27 analysis tools; hidden tools cannot be called through MCP. Smaller schemas reduce the fixed context overhead; end-to-end token savings depend on the task and agent and must be measured.

The three SFD authoring tools are opt-in: use `code-explorer mcp --sfd-tools` (or set MCP client `args` to `["mcp", "--sfd-tools"]`). For HTTP, use `code-explorer serve --sfd-tools`; for the desktop shared chat backend, launch with `CODE_EXPLORER_SFD_TOOLS=1 code-explorer-desktop`. They add three tools to either catalog and cannot be called until enabled.

Upstream impact uses call-only chains by default: owner expansion is disabled in both the CLI and MCP. To include callers reached through owning classes/structs, use `impact <symbol> --direction upstream --expand-owners` (MCP: `expand_owners: true`); this can add unrelated consumers. `--no-owner-expansion` is retained for compatibility and keeps the default behavior (MCP: omit `expand_owners` or set it to `false`). The default can omit constructor-mediated callers; see the [measured first-hour tradeoffs](docs/FIRST-HOUR.md). Use `--depth` to limit traversal and `--exclude-tests` to exclude test symbols.

**Any MCP client** — point it at `code-explorer mcp` (stdio), or `CODE_EXPLORER_HTTP_TOKEN=<secret> code-explorer serve --port 3010` for the HTTP transport (a fresh session token is generated when none is configured; `--no-auth` opts out on loopback only).

Full setup guide: [docs/agent-install.md](docs/agent-install.md).
Pairing Code Explorer with lm-resizer for supported context compression: [docs/lm-resizer-integration.md](docs/lm-resizer-integration.md).

Once connected, the agent can call:

| Group | Tools |
|---|---|
| **Graph & query** | `query`, `context`, `impact`, `cypher`, `search_code`, `read_file`, `find_cycles`, `find_similar_code`, `detect_changes`, `rename` |
| **Analytics** | `hotspots`, `coupling`, `ownership`, `coverage`, `diagram`, `report`, `get_complexity`, `analyze_execution_trace` |
| **Introspection** | `list_repos`, `list_todos`, `list_endpoints`, `list_db_tables`, `list_env_vars`, `get_endpoint_handler` |
| **Agent support** | `get_insights`, `save_memory` |
| **Doc authoring** | `list_sfd_pages`, `write_sfd_draft`, `validate_sfd` |

When something does not answer, `code-explorer doctor <path>` says why in one pass — index missing or unloadable, registry pointing elsewhere, prose left unindexed, index N commits behind HEAD — and prints the command that repairs it ([docs/doctor.md](docs/doctor.md)). Repositories of prose (books, documentation, knowledge bases) are indexed with their headings as symbols and their internal links as edges ([docs/prose-repositories.md](docs/prose-repositories.md)).

There are also bundled skills for **Claude Code** (`.claude/skills/code-explorer`) and **Codex** (`.codex/skills/code-explorer`) so the agent knows when to reach for the graph on natural-language code questions.

```bash
# Run from this checkout; replace /path/to/your/repo with your project path.
# Claude Code (project-scoped; use ~/.claude/skills for every project)
mkdir -p /path/to/your/repo/.claude/skills
cp -r .claude/skills/code-explorer /path/to/your/repo/.claude/skills/
# Codex (all projects)
mkdir -p ~/.codex/skills
cp -r .codex/skills/code-explorer ~/.codex/skills/
```

The skill checks `code-explorer status`, indexes if needed, then answers with `context`, `impact` and `query` before reading files. Pair it with the [lm-resizer](https://github.com/phuetz/lm-resizer) skill so the commands run afterwards stay quiet.

---

## Features

| Category | Highlights |
|---|---|
| **Knowledge Graph** | 50+ node types, 27 typed relationship kinds (calls, imports, inheritance, ownership), O(1) lookup, persisted snapshots |
| **14 Languages** | JS, TS, Python, Java, C, C++, C#, Go, Rust, Ruby, PHP, Kotlin, Swift, Razor — tree-sitter parsers with per-language structural nesting & call resolution |
| **MCP Server** | 7 essential tools by default (27 with `--all-tools`, +3 SFD tools with `--sfd-tools`), stdio + HTTP transports, JSON-RPC 2.0 — works with any MCP agent |
| **Hybrid Search** | BM25 lexical + optional ONNX semantic embeddings, fused via Reciprocal Rank Fusion; optional LLM reranker |
| **Impact / Blast Radius** | Upstream callers, downstream callees, transitive reach of any symbol |
| **Git Analytics** | Hotspots (churn), temporal coupling, ownership, single-score health report (A–E) |
| **HTML Docs Generator** | DeepWiki-style site: full-text search, Mermaid diagrams, cross-links, embedded chat, DOCX/PDF export |
| **Desktop App** | Tauri v2 + React 19 — interactive graph, treemap, analytics cockpit, command palette |
| **Enterprise / legacy .NET** | Deep ASP.NET MVC 5 / EF6 support: controllers, Razor views, EDMX entities, Telerik/Kendo grids, jQuery→action mapping, DI graphs |
| **Pluggable Storage** | In-memory backend (default) or KuzuDB graph database for very large repos |

---

## Architecture

```
code-explorer (CLI)
 ├── code-explorer-mcp        MCP server — 7 essential tools (27 with --all-tools), stdio/HTTP, JSON-RPC 2.0
 ├── code-explorer-search     Hybrid search: BM25 + ONNX semantic + RRF
 ├── code-explorer-db         Storage: in-memory (Cypher + FTS) or KuzuDB
 ├── code-explorer-ingest     Parallel ingestion pipeline (rayon) + 14 language post-passes
 │    └── code-explorer-lang  14 tree-sitter providers
 ├── code-explorer-query / -output / -git / -rag
 └── code-explorer-core       KnowledgeGraph, NodeLabel, relationships, config
```

See [CLAUDE.md](CLAUDE.md) for the full architecture and design notes.

---

## Why these technical choices

**Rust.** Indexing a large repo means parsing thousands of files and walking millions of graph edges — the work is CPU- and memory-bound, exactly where Rust pays off. It gives:
- a **single ~77 MB release binary** with no runtime or interpreter — drop it on `PATH` and it just runs (CI, a teammate's laptop, a server);
- **fearless parallelism** — file parsing fans out across cores with [rayon](https://github.com/rayon-rs/rayon) under a fixed memory budget (20 MB chunks + an LRU AST cache), so a 3,000-file repo indexes in seconds;
- **predictable speed & memory** (no GC pauses), `opt-level 3` + thin LTO in release;
- memory safety, so the parser never segfaults on weird input — it degrades gracefully.

**tree-sitter for parsing.** One battle-tested incremental-parsing engine with grammars for all 14 languages, instead of 14 bespoke parsers. Each language adds a thin post-pass (call resolution, member nesting) on top of the shared AST walk.

**In-memory knowledge graph, no database required.** The graph lives in a `HashMap`-backed store with O(1) node/edge lookup and deterministic IDs (`"Label:qualifiedName"`), persisted as a JSON snapshot (`graph.bin`). Zero setup, works offline. A real graph DB ([KuzuDB](https://kuzudb.com/)) is an **opt-in** feature flag for very large repos — you don't pay for it unless you need it.

**MCP as the integration surface.** Rather than a bespoke plugin per editor, Code Explorer speaks the [Model Context Protocol](https://modelcontextprotocol.io/) — so the same server works with Claude Code, Codex, Cursor, VS Code and anything else that speaks MCP, over stdio or HTTP.

**Local-first & private.** Indexing and querying are 100% local — your source never leaves the machine, and no API key is needed. LLM features (`ask`, `--enrich`) are optional and bring-your-own-key.

**Hybrid retrieval.** Lexical [BM25](https://en.wikipedia.org/wiki/Okapi_BM25) is fast and exact; ONNX semantic embeddings (via [`ort`](https://github.com/pykeio/ort)) catch paraphrases. They're fused with Reciprocal Rank Fusion (K=60), with graceful fallback to pure BM25 when embeddings aren't built.

---

## Contributing

```bash
git clone https://github.com/phuetz/code-explorer.git
cd code-explorer
cargo build --workspace
cargo test  --workspace      # 1,007 tests
cargo clippy --workspace
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for setup, project structure, and how to add a language provider. [Version française du README](README.fr.md).

---

## About

Code Explorer is designed and built by **Patrice Huetz** — developer, software architect, and author — at **[example.invalid](https://www.example.invalid)**.

It's the code-intelligence **companion to [Code Buddy](https://github.com/phuetz/code-buddy)**, the multi-provider AI coding agent: Code Buddy is the *hand* that writes code and runs commands, Code Explorer is the *brain* that already knows the codebase. Point an agent at both and it acts on a repository it actually understands.

Patrice also **writes books** — discover them at **[patricehuetz.fr](https://www.patricehuetz.fr)**.

🌐 **Website:** [phuetz.github.io/code-explorer](https://phuetz.github.io/code-explorer/)

---

## Part of a toolchain

<p align="center">
  <a href="docs/infographic-ai-engineering-stack.webp"><img src="docs/infographic-ai-engineering-stack.webp" width="900" alt="The AI engineering stack: Code Explorer understands the repository, lm-resizer protects the context budget, Code Buddy 2 acts with AI agents"/></a>
</p>

Code Explorer is the map. [lm-resizer](https://github.com/phuetz/lm-resizer) filters noisy command output before it reaches the model, and [Code Buddy](https://github.com/phuetz/code-buddy) is the agent that acts. Understand, compress, act.

## License

Code Explorer is released under the **[Business Source License 1.1](LICENSE)**.
Its Additional Use Grant states:

> You may make production use of the Licensed Work for your own internal business
> purposes and for personal or non-commercial purposes, PROVIDED THAT you do not
> use the Licensed Work to provide a Code Intelligence Service to third parties.
> A "Code Intelligence Service" is a commercial offering (hosted, managed,
> embedded, or white-labeled) that allows third parties, other than your own
> employees and contractors, to access the functionality of the Licensed Work,
> or any commercial product or service whose value derives primarily from the
> Licensed Work.

Interested in a commercial license, a partnership, or integrating Code Explorer into your tooling? Reach out: **contact@example.invalid** · [example.invalid](https://example.invalid).

---

<div align="center">

**[⭐ Star on GitHub](https://github.com/phuetz/code-explorer)** ·
**[Report a bug](https://github.com/phuetz/code-explorer/issues)** ·
**[Request a feature](https://github.com/phuetz/code-explorer/discussions)**

<sub>Built in Rust · MCP-native · Works with Claude Code, Codex, Cursor & any MCP agent</sub>

<sub>By [Patrice Huetz](https://www.patricehuetz.fr) · [example.invalid](https://www.example.invalid) · companion to [Code Buddy](https://github.com/phuetz/code-buddy)</sub>

</div>
