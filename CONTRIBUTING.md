# Contributing to Code Explorer

Thank you for your interest in Code Explorer! This document provides guidelines for contributing.

## License

Code Explorer is licensed under the [Business Source License 1.1](LICENSE). By contributing, you agree that your contributions will be licensed under the same terms.

## Development Setup

### Prerequisites

- **Rust** 1.88+ (`rustup` recommended)
- **Node.js** 22.12+ (for the desktop app frontend)
- **git** (for git analytics features)

### Build

```bash
# Clone the repo
git clone https://github.com/phuetz/code-explorer.git
cd code-explorer

# Build the CLI
cargo build -p code-explorer-cli

# Check all engine and CLI crates
cargo build --workspace --exclude code-explorer-desktop

# Build the desktop app frontend
cd crates/code-explorer-desktop/ui && npm ci && npm run build
```

### Test

```bash
# Run all tests
cargo test --workspace --exclude code-explorer-desktop

# Run tests for a specific crate
cargo test -p code-explorer-ingest

# Run CLI integration tests
cargo test -p code-explorer-cli --test cli_integration

# Clippy (lint)
cargo clippy --workspace --exclude code-explorer-desktop

# TypeScript check
cd crates/code-explorer-desktop/ui && npx tsc --noEmit
```

## Project Structure

12 active crates in `crates/`, organized in layers:

| Layer | Crate | Role |
|-------|-------|------|
| **Binary** | `code-explorer-cli` | CLI tool |
| **Desktop** | `code-explorer-desktop` | Tauri v2 + React 19 app |
| **Protocol** | `code-explorer-mcp` | MCP server (7 tools by default; 30 with `--all-tools --sfd-tools`) |
| **Analytics** | `code-explorer-git` | Git history analysis |
| **Search** | `code-explorer-search` | BM25 + semantic search |
| **Storage** | `code-explorer-db` | Database adapter |
| **Pipeline** | `code-explorer-ingest` | 7 static phases plus optional enrichment (phase 8) |
| **Output** | `code-explorer-output` | HTML, Markdown, DOCX, PDF and vault exports |
| **Query** | `code-explorer-query` | Graph query execution |
| **Documents** | `code-explorer-rag` | Document ingestion and graph anchoring |
| **Language** | `code-explorer-lang` | 14 tree-sitter providers |
| **Core** | `code-explorer-core` | Types, graph, config |

The numbered pipeline in `pipeline.rs` runs structure (including optional prose),
parsing, imports, calls, heritage and framework/schema/config passes, community
and process detection, then dead-code classification. Optional provider-backed
enrichment is phase 8. Git analytics and index publication run around this pipeline.

The crates are distributed together through source and binary releases;
`publish = false` prevents accidental individual crates.io publication.
See [CLAUDE.md](CLAUDE.md) for detailed architecture documentation and
[BUILDING-COLD.md](docs/BUILDING-COLD.md) for the Tauri sidecar prerequisites.

## Code Style

- **Rust**: Follow `cargo clippy` recommendations. Prefer error propagation in production code; document invariants that justify `unwrap()` or `expect()`.
- **TypeScript**: Follow `tsc --strict`. Use functional components with hooks.
- **Commits**: Use conventional commits (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`).
- **No dead code**: Remove unused functions, variables, and imports.

## Adding a New Language Provider

1. Create `crates/code-explorer-lang/src/languages/your_lang.rs`
2. Implement the `LanguageProvider` trait
3. Add tree-sitter queries in `queries/`
4. Add import resolver in `import_resolvers/`
5. Register in `registry.rs`
6. Add tests

## Pull Requests

1. Fork and create a feature branch
2. Write tests for new functionality
3. Ensure `cargo test --workspace --exclude code-explorer-desktop` passes
4. Run `cargo clippy --workspace --exclude code-explorer-desktop`; CI reports existing warnings without `-D warnings`
5. Submit PR with a clear description
