# Code Explorer: full guide

Version 0.2.4 · [Français](GUIDE.fr.md) · [Installation guide (French)](../INSTALLATION.md) · [Website](index.html)

Code Explorer builds a local map of a repository: files, symbols, imports,
calls and inheritance. Its CLI and its MCP server let you find a definition,
list its callers and estimate the consequences of a change, with the paths and
lines to check in the sources.

To try it in five minutes with an already built binary, follow the
[two-file demo](#a-reproducible-demo): `analyze` creates the index, `query`
finds a function and `impact` shows its caller. The
[automated walkthrough](../scripts/publication-smoke.py) checks these results and
the MCP responses; it needs neither an account nor an API key. Compiling and
downloading dependencies are not part of these five minutes.

![From the repository to verifiable answers](architecture.en.svg)

The engine is written in Rust and uses tree-sitter. Indexing, lexical search
and impact analysis work without an API key. LLM features, embeddings and some
renderings need extra dependencies or services. A static graph remains an
approximation: dynamic calls and unresolved relations must be checked in the
code.

## Supported languages

Bash (`.sh`, `.bash`), Scala (`.scala`, `.sc`) and SQL (`.sql`) are enabled by default through the independent `bash`, `scala` and `sql` Cargo features of `code-explorer-ingest`. Calls in these three languages are resolved only within one file. In Scala, calls with a receiver are left without a target, and a call inside a class with a parent that is not defined exactly once in the file (a library type, an anonymous class of an external type) gets no edge. In SQL, each statement is analyzed separately. A function without a `RETURNS` clause (`OUT` parameters) is not indexed; calls in a body that the grammar does not understand, in particular inside PL/pgSQL `IF` blocks, are lost; a call outside a function in a statement with an error is ignored. A qualified call requires a definition with the same schema; a call without a schema only targets a single definition that has no schema or is in `public`, without reading `search_path`. Procedures, tables with a qualified name, the MySQL `DELIMITER` and dialects such as T-SQL are outside the verified coverage. On the PostgreSQL 17 PL/pgSQL regression corpus, 223 of the 229 `CREATE FUNCTION` statements are indexed.

HCL/Terraform (`.tf`, `.tfvars`, `.hcl`) is enabled by default through the `hcl` Cargo feature. Static top-level blocks are indexed, including resources, data sources, modules, variables, outputs and `locals` values; nested blocks do not become resources. Standalone assignments in `.tfvars` files are not symbols yet. Terraform references and dependencies are neither evaluated nor linked.

Rattle (`.rt`) reuses the Rust analyzer and tree-sitter queries with no extra dependency, after a preprocessor that replaces Rattle-only syntax with spaces while keeping byte offsets and line numbers: contract clauses (`requires`, `ensures`, `ghost`, `total_if`, `panics_only_if`, `canceled`, `always`, `spec`, `for "..."`), closures with contracts with or without `-> RetType`, `async` blocks with clauses, `ghost { ... };` imports, `ghost` items and invariant fields, `impl ... as Name`, `pub impl`, `asm fn`, `final fn`, `safe fn`/`safe static`, `unsafe extern { ... }` blocks and foreign types `pub type Name;`, `pin` modifiers (named and tuple fields, `&pin mut`/`&pin const`/`pin self`/`pin mut self` receivers and parameters, `ref pin const`/`ref pin mut` patterns, `&pin` returns, `let pin`), `<level l>` and `logic l` on functions, traits, structs, enums, unions, type aliases and `impl` blocks, level bounds in `where` (including `l >= { m + 1 }`), `Fn<m>(...)`/`fn<m>(...)`, `do { ... } finally { ... }`, negative generic arguments `::<-N>`, empty `derive()` in `macro_rules!`, and `prove! { ... }` bodies. Extracted contracts and `ghost` declarations become `Annotation` nodes, searchable with `query` and a hash-checked excerpt. A `DECORATES` edge links an annotation to its resolved owner, including the `Trait` node for bodyless method signatures. Closures and `async` blocks with contracts have their own `CodeElement` node, identified by its position in the syntax tree. Calls inside `impl` methods originate from the method (`Type.method`), and `context --with-source` returns the original `.rt` source with its contracts. Desktop highlighting reuses the Shiki Rust grammar for `.rt`/`rattle`. Only the lowercase `.rt` extension is recognised, as by the Rattle compiler: a `.RT` or `.Rt` file is not indexed. Plain `.rs` files remain Rust.

Measured on 20 December 2026 on a copy of the public Rattle repository (commit `3237c149`). Of 7,643 regular `.rt` files, `tree-sitter-rust` 0.23.3 reads 3,613 without error before preprocessing and 7,632 afterwards (29 `ERROR` and 1 `MISSING`). Preprocessing extracts 80,137 contracts and `ghost` declarations, including 461 closure or `async` block clauses. The corpus walk counts 359 symbolic links separately.

| `analyze --skip-git` root | `.rt` files | `.rt` `Annotation` nodes | Cross-file `.rt` calls | `IMPORTS` from `.rt` files |
|---|---:|---:|---:|---:|
| `rattle/` subtree | 7,509 | 79,700 | 36,638 | 24,109 |
| Repository root `rattle-main/` (with `rattle/`, `antt/` and `x86-model/`) | 7,509 | 79,700 | 36,415 | 23,892 |

The other 134 `.rt` files are excluded by default under `build/` or `target/` and carry 437 contracts and `ghost` declarations, including 12 of the newly extracted expression clauses. `--include build --include target` includes those directories. Each index links 447 closure clauses and 2 `async` block clauses to their expressions with `DECORATES`.

### Limits observed on the Rattle corpus

- 11 files still have a parse error. 7 are deliberate error fixtures of the repository: `tests/errors/impl_trait/headers.rt`, `tests/errors/impl_trait/repeated.rt`, `tests/errors/modules/swallowed_macro.rt`, `tests/errors/syntax.rt`, `tests/errors/tests/swallowed.rt`, `tests/errors/tests/unread_text.rt` and `tests/language/errors/macro_contracts.rt`. 4 are valid Rust that `tree-sitter-rust` 0.23.3 cannot read: a variable named `raw` right after `&` (`compiler/antt/src/module.rt`, `compiler/antt/src/send.rt`), a numbered-field pattern `{ 1: 0, .. }` (`tests/language/patterns/numbered_fields/main.rt`) and a prefix range `..=expr` (`tests/language/plain_drops/shown.rt`). Around each error, symbols may be missing or attached to the wrong owner.
- Contracts inside `macro_rules!` templates and functions produced by macro expansion remain outside the index. The lexical scan of brace-delimited bodies, after masking comments and strings, finds 888 distinct occurrences (646 clause forms and 242 `ghost <ident>` patterns). The historical TSV comparison when template extraction was disabled records 814 removals (`80,490 → 79,676`).
- Under `rattle/`, 781 of the 79,700 `Annotation` nodes have no `DECORATES` edge and are linked to their file by `DEFINES`. This includes 284 bodyless function clauses and 3 `ghost` declarations in `extern` blocks, 121 bodyless function clauses inside `impl` blocks (even when the type is defined in the file), 367 `impl` `ghost` declarations whose owner remains unresolved among the file's types and traits, and 6 annotations in error fixtures. The 29 measured `ghost` declarations on local aliases decorate their `TypeAlias`. Alias resolution for an `impl` covers simple or `self::`-qualified names with an unambiguous declaration in the same block.
- Bodyless functions (trait signatures, `extern` declarations, bodyless functions in an `impl`) create no `Function` node, as in Rust.
- The `level`, `logic`, `pin`, `safe`, `final` and `asm` markers and the name in `impl ... as Name` are blanked before parsing: no node or property represents them.
- AnTT expressions inside clauses and `prove! { ... }` are outside call and reference analysis. A clause `Annotation` carries a compact excerpt of up to 512 characters in its description. Preprocessing blanks the contents of `prove! { ... }`.
- AnTT specification and proof files (`.antt`) are not indexed.

The historical measurement below covers fourteen languages parsed with tree-sitter: Python, JavaScript, TypeScript
(and TSX), Java, Kotlin, Go, Rust, C, C++, C#, PHP, Ruby, Swift and Razor
(`.cshtml`, `.razor`). Measured on 22 November 2026 on two-file repositories
(a function defined in one file and called from the other), with the Linux
binary of this version:

| What is checked | Languages |
|---|---|
| Definition indexed and call resolved to the right file | all 14 except Razor: 13 |
| `impact` finds the caller | the same 13 (C and C++: give the full identifier, since declaration and definition share the name) |
| File → file import link | Python, JavaScript, TypeScript, Java, Rust, C, C++, Ruby |
| File → file import link through a PSR-4 namespace | PHP |
| Package or namespace imports (no file → file link) | Kotlin, Go, C#, Swift: the call is still resolved |

For Java, `impact` can link a call to the current class, an enclosing class or an indexed supertype, including calls inside lambdas, anonymous classes, records and enums. It also recognises calls on a same-package or explicitly imported class, on a parameter, local variable or field with a declared type, and through an explicit static import. A subclass does not inherit private methods, static interface methods or package-access methods from another package. An explicit static import of the same name can then apply.

The resolver compares erased parameter types in the scope of each declaration. For arrays it reads the element type and number of dimensions from the syntax tree. `int... parts`, `int @Mark ... parts`, `int @Mark [] parts`, `int /* comment */ [] parts` and `int parts[]` all declare an `int[]` parameter. An annotation before the ellipsis preserves variable arity. When the class declaring `checkout` inherits both the concrete `Grand.cost` and the interface default `Discount.cost` with that signature, its unqualified call `cost(new int[]{3})` links `checkout` to `Grand.cost`. Different array ranks or two types named `Arg` from different packages describe distinct overloads. The resolver abstains when an abstract superclass method and an interface default have the same signature. It also accounts for the visibility of inherited member types when identifying parameter types. If a method’s parameter list still cannot be read, the resolver abstains from selecting a competing declaration of that name.

For an unqualified call or a call on `this`, a target can remain a candidate with confidence 0.5 when a supertype outside the repository could declare another method or change the meaning of a parameter type. Method targets established by this resolver have confidence 0.85.

Known Java limits:

- overloads in one file share one node, so `impact` on one counts the callers of all; if several types in the file declare that name, the resolver abstains;
- the resolver abstains when the name, arity and form of the call still match more than one file after it checks for overrides;
- an override after substitution of a generic superclass’s type argument is not recognised: with `class App extends Base<String>`, javac treats `total(String)` as overriding `total(T)`, but Code Explorer sees two overloads and the call `total("article")` has no edge;
- no edge is created for a `var` receiver, `new X().m()`, a chained call (`get().m()`), a receiver of generic type, a pattern, `catch` or resource variable, a lambda parameter, an implicit record accessor, or a method named like an `Object` or `Enum` method called with arguments;
- a qualified call (`Type.m()`, `field.m()`, `parameter.m()`) gets an edge only in a top-level class, possibly inside one of its lambdas, that implements no interface and whose superclass, if any, is a repository class without a parent; it stays without an edge in a nested or anonymous class, an enum, a record, an interface, or in a file with an on-demand (`*`) import.

An empty result therefore does not prove that a method has no callers.

Compared with 0.2.2, Java resolution is stricter and some calls that 0.2.2 linked now have no edge. On three repositories measured on 30 November 2026, call edges go from 97 to 163 (Spring Petclinic), from 5,231 to 3,924 (Gson) and from 5,079 to 6,914 (Apache Commons Lang 3.14.0); among the 0.2.2 edges that disappear, 13, 894 and 298 pointed to the method javac actually calls. On these three repositories, no Java-resolved edge points to a file other than that of the method javac calls.

The Linux benchmark on 1 December 2026 ran five full indexes per version, alternating their order and excluding Git history. Both binaries used the same four cores for the four-thread runs. The figures are medians on this shared machine.

| Workload | Threads | User CPU time 0.2.2 → 0.2.3 | Peak resident memory 0.2.2 → 0.2.3 |
|---|---:|---:|---:|
| Class with 4,000 methods | 4 | 0.23 → 0.25 s (+8.7%) | 69.7 → 77.0 MiB |
| Apache Commons Lang 3.14.0 | 4 | 3.19 → 1.38 s (−56.7%) | 182.6 → 179.7 MiB |
| Apache Commons Lang 3.14.0 | 24 | 7.51 → 2.87 s (−61.8%) | 229.6 → 218.9 MiB |

The Linux binary examined during acceptance testing requires GLIBC 2.39 or later; the binary produced by CI must be checked separately.

Razor: the page is indexed, but a call from a `.cshtml` view to a C# method is
not linked yet. For ASP.NET, Code Explorer also records controllers, views,
routes, `Web.config` and EDMX models.

[Experimental fixed-format COBOL support (French)](COBOL_PROTOTYPE.md) indexes
programs, their paragraphs, supported calls and links to copybooks.
[Experimental VB6, VBA and Fortran support (French)](VB6_FORTRAN.md) indexes
declarations and resolves links within known scopes.

## Install the CLI

From the repository, give the installer the URL of the directory that holds the
assets of the chosen release. It downloads the package and its SHA-256 checksum,
checks the checksum, then installs the executable in `~/.local/bin`. The exit
code is non-zero if the check fails. In that case an existing installation
remains usable.

```sh
sh scripts/install.sh --base-url "$RELEASE_URL"
```

```powershell
./scripts/install.ps1 -BaseUrl $ReleaseUrl
```

The sh script selects Linux x86_64 or macOS Apple Silicon. The PowerShell script
installs the Windows x86_64 package. Use `--install-dir` or `-InstallDir` to
choose a directory that is already in the PATH. Both scripts also accept
`CODE_EXPLORER_BASE_URL` and `CODE_EXPLORER_INSTALL_DIR`.

**Windows PowerShell**: follow the [Windows path](../INSTALLATION.md#windows-x64--archive-précompilée)
(in French) to verify and extract the ZIP, build the CLI alone and run the demo.
The Bash examples below need a compatible shell; PowerShell uses
`Get-FileHash`, `Expand-Archive`, `Set-Content` and `$env:PATH`.

From a source checkout, install the CLI with one command (Rust ≥ 1.88, a C/C++
toolchain and the required native dependencies):

```bash
cargo install --locked --path crates/code-explorer-cli
```

To install from the public branch available on GitHub:

```bash
cargo install --locked --git https://github.com/phuetz/code-explorer code-explorer-cli
```

The installed version depends on the public revision; check `code-explorer --version`.
For prebuilt binaries, pick an archive that is actually available in the
Releases, with its matching checksum.

From an empty folder, download the archive and its checksum from the
[chosen release](https://github.com/phuetz/code-explorer/releases), then:

```bash
sha256sum -c code-explorer-linux-x86_64.tar.gz.sha256
tar -xzf code-explorer-linux-x86_64.tar.gz
mkdir -p "$HOME/.local/bin"
# Refuse to overwrite an existing installation.
test ! -e "$HOME/.local/bin/code-explorer" && install -m 755 code-explorer "$HOME/.local/bin/code-explorer"
export PATH="$HOME/.local/bin:$PATH"
code-explorer --version
```

A checksum detects an altered archive; also check its provenance with
`gh attestation verify code-explorer-linux-x86_64.tar.gz --repo phuetz/code-explorer`
when the attestation of this release is available. The workflow provides
archives specific to each platform; see the prerequisites of each one in
[INSTALLATION.md (French)](../INSTALLATION.md). Do not replace a binary while a server is using it.

To build from source, Rust ≥ 1.88 and a C/C++ toolchain are needed:

```bash
cargo build --locked --release -p code-explorer-cli
./target/release/code-explorer --version
```

A build is not promised in five minutes. For an initially empty target, the
Node dependencies and the desktop variants, follow [the cold build recipe (French)](BUILDING-COLD.md).

## A reproducible demo

Create an empty folder, then two synthetic files:

```bash
mkdir ce-demo && cd ce-demo
printf 'def normalize_name(name):\n    return name.strip().lower()\n' > names.py
printf 'from names import normalize_name\n\ndef find_product(name):\n    return normalize_name(name)\n' > shop.py
code-explorer analyze . --skip-git
code-explorer query normalize_name
code-explorer context normalize_name
code-explorer impact normalize_name --direction upstream
code-explorer status
```

The search must find `normalize_name` in `names.py`; the context and the
upstream impact must name `find_product` in `shop.py`. `--skip-git` suits this
fixture without history. In a Git repository, use `analyze .`.
After a change, run `analyze . --incremental` again and check `status`.

The automated walkthrough also checks input errors, persistence across
processes and real MCP responses:

```bash
python3 scripts/publication-smoke.py --binary /absolute/path/code-explorer --output smoke.json
python3 scripts/symbol-relevance-bench.py --help
```

The first script uses an isolated temporary folder and then deletes it. Its JSON
holds the commands, exit codes, durations and the fingerprint of the tested binary.
The results of a small example measure neither general recall nor the cost of
an agent session.

### Index a read-only repository

Choose a storage folder outside the repository and reuse it to read the index.

```bash
code-explorer analyze /sources/project --storage-dir /cache/code-explorer
code-explorer status /sources/project --storage-dir /cache/code-explorer
code-explorer query normalize_name --repo /sources/project --storage-dir /cache/code-explorer
```

`CODE_EXPLORER_STORAGE_DIR` provides the same setting to `analyze`, `status`, `query`,
`context`, `impact`, `doctor`, `list`, `cypher`, `path`, `coverage`, `diagram`, `clean`, `watch`, `mcp` and `serve` (MCP over HTTP). An explicit `--storage-dir`
option takes precedence. Each resolved repository path gets its own subfolder in
the chosen folder, even when several repositories have the same name. The storage
holds the graphs, the analysis caches and its `registry.json`. A relative path such as
`../cache` starts in the current directory. The chosen folder may have a symbolic
link among its parents but cannot itself be a link. For cleanup, registry paths
must be absolute and contain neither `..` nor symbolic links.

To find these repositories in `list_repos`, run `code-explorer mcp` with the same
setting. With `--sfd-tools`, drafts are written under `docs/_drafts` in the
external index. With `--all-tools`, `rename` is available as a preview.
The default storage remains `<repository>/.codeexplorer`, with the registry of the
user profile.

## Connect an agent

From the repository, preview the ten clients, then configure those whose profile
or executable was found. Detection uses local files and the PATH. It works
without starting the clients.

```sh
code-explorer mcp-install --detect --dry-run --json
code-explorer mcp-install --detect
code-explorer analyze .
```

For each client, the preview shows `detected`, `selected`, `scope`, `path`,
`changed` and the full text in `content`. With `--detect`, the default scope is
the user profile. A changed file is saved next to it with the `.bak` suffix.
Running the command again with identical content keeps the file and its backup.
Restart the client to load the stdio server.

| Client (`--client`) | User profile file |
|---|---|
| Claude Code (`claude`) | `~/.claude.json` |
| Claude Desktop (`claude-desktop`) | `Claude/claude_desktop_config.json` in the application configuration folder |
| Codex (`codex`) | `$CODEX_HOME/config.toml`, by default `~/.codex/config.toml` |
| Cursor (`cursor`) | `~/.cursor/mcp.json` |
| VS Code (`vscode`) | `Code/User/mcp.json` in the application configuration folder, for the default profile |
| Windsurf Cascade (`windsurf`) | `~/.codeium/windsurf/mcp_config.json` |
| Gemini CLI (`gemini`) | `~/.gemini/settings.json` |
| OpenCode (`opencode`) | `~/.config/opencode/opencode.json`, or an existing `opencode.jsonc` |
| Google Antigravity (`antigravity`) | `~/.gemini/config/mcp_config.json` |
| Code Buddy (`code-buddy`, command `buddy`) | `~/.codebuddy/mcp.json` |

OpenCode 1.x uses `mcp`. For a new OpenCode 2.x profile, add `--opencode-major 2`
to write under `mcp.servers`. A file that already has this structure is
recognized automatically. When Antigravity is present in `~/.gemini`, detecting
Gemini CLI takes one more clue, such as its executable or its `settings.json`
file. On Linux, the application and OpenCode configuration paths follow
`XDG_CONFIG_HOME`.

To configure Claude Code inside the repository, run
`code-explorer mcp-install --client claude --scope project`. This command also
updates the Code Explorer section of `CLAUDE.md` and `AGENTS.md`. The
configuration contains the path of the executable on this machine: review it
before committing it. The default MCP catalogue contains `list_repos`, `query`,
`context`, `impact`, `path`, `cypher`, `search_code` and `read_file`.
`mcp --all-tools` enables the additional analysis tools.
For the other scopes and examples, see the [integration guide](agent-install.md).

### Let the agent update the index

```sh
code-explorer mcp --allow-update
```

This adds one tool, `update_index`, to a stdio session. It runs
`analyze --incremental --saved-options` on a repository that is already
registered, then the other tools answer from the new graph without a restart. The
answer gives the files added, modified, removed and parsed, and
`fullParseReason` when unchanged files had to be parsed again. After
`wait_seconds` (45 by default) an unfinished update answers `status: running`: it
goes on, the other tools still answer from the previous index, and the next call
returns its result. `serve` and `serve-chat` never offer this tool.

### Update the index after a commit

```sh
code-explorer hook install
git commit -m "Update"
code-explorer status --json
code-explorer hook uninstall
```

The `post-commit` hook calls the executable hook that was already in place. It
runs `code-explorer analyze --incremental --saved-options` in the background,
which keeps the exclusions and other options of the existing index. The value of
`CODE_EXPLORER_STORAGE_DIR` at installation is remembered for commits made without
it. Analyses of commits made close together run one after the other. After the
commit, `status --json` shows `INDEXED` and `changed_source_files: 0` once the analysis is finished.
Errors are in `post-commit.code-explorer/analysis.log`, under the hooks directory
shown at installation. Uninstalling restores the previous hook and its mode. A
`core.hooksPath` inside the repository is taken into account. A shared hooks
directory outside it is reported to the user.

With `mcp --sfd-tools`, `write_sfd_draft` requires the lowercase `.md` extension
and returns `INVALID_ARGUMENTS` for a name such as `economic-study`. If the folder
contains no Markdown page, `validate_sfd` reports `RED` with zero pages scanned.
`validate-docs` also gives `RED` and exits with code `2` (`status: "red"` and
`total_pages: 0` with `--json`).

## What you can check

For the Rust tests from fresh sources, see [Testing the project (French)](testing.md).

- Definitions and relations: `query`, `context`, `impact`, `cypher`.
- Index health: `status` and `doctor . --json`.
- Git history: `hotspots`, `coupling`, `ownership`, with a real Git repository.
- Reports and documentation: `report`, `generate docs`, `generate html`.
- Symbol relevance: [reproducible bench (French)](symbol-relevance.md).

`status` compares the sources with the manifest of the last indexing, including
uncommitted changes, additions and deletions. It reports `STALE` and the number
of differing source files (`changed_source_files` in JSON). A missing or
unreadable manifest, or a failed read, gives a stale state with an unknown count
(`null`), never a proof of freshness. Untracked sources are included; ignored or
excluded files stay out of scope, as during indexing. A dirty Git tree can be
fresh after `analyze --incremental`. Files out of scope are not counted.

`status` exits with code `0` when it reports a state, including `NOT INDEXED`,
and with code `1` when an error prevents it from reading the status. Text output
shows how to create an index from the displayed directory.

`query` searches symbol names and descriptions: the exact name comes first, and
identifier parts allow `createDraft` → `handleCreateDraft`. It is not a
guaranteed search for arbitrary substrings or literal text. For relations
(`createDossier` → method `create`), use `context createDossier`. The MCP tool
`search_code` searches symbols and then, when nothing is found, literal text
(case-sensitive) in readable indexed files of at most 1 MiB. It returns file,
line and excerpt; non-indexed and sensitive files are not scanned.

In lexical search, if each term names an indexed project declaration
(`Config Schema`), the CLI and MCP `query` commands can rank those declarations
above files. A project declaration whose name covers every term preserves the
usual ranking. For example, `computeV2Sha256` covers `v2 sha256` because each
term's parts appear consecutively and in order, and `render_engines` covers the
singular `render engine`.

By default, only project declarations take part in this promotion. If `Schema`
exists only in `vendor/`, it remains available at its usual rank. The CLI option
`--include-third-party` lets third-party code take part. Each interface considers
all lexical matches for these queries, so its first page is the same with and
without `offset`. In MCP, `group_by_process: false` returns a flat list from the
loaded index. The CLI adds live source matches, groups file-search results by
file, and prioritizes project results with equal name priority.

The [Go callers bench (French)](bench/ollama-callers.md) provides a pinned corpus,
an oracle and the counting commands. The [versioned result](bench/ollama-callers-results.json)
compares a single question on Ollama:

| Counted text | 0.2.1 (historical) | 0.3.0 (historical) | Unit |
|---|---:|---:|---|
| MCP `context` response | 2,071 | 3,739 | `o200k_base` tokens |
| CLI `context` response | 403 | 1,890 | `o200k_base` tokens |
| Full read of the files found | 153,705 | 153,705 | `o200k_base` tokens |
| grep alone | 1,100 | 1,100 | `o200k_base` tokens |

No agent session was measured. These texts carry different information;
reading excerpts can cost less than the MCP response. This historical result is
not a measurement of the binary installed today and shows no universal gain.
The reproduction command, after preparing the corpus as described in the document:

```bash
python3 scripts/bench-ollama-callers.py _qa/ollama-callers/source \
  --binary _qa/ollama-callers/release/code-explorer --output _qa/ollama-callers/results
```

## Known limits

- For indexed comments, start the query with an upper-case marker:
  `code-explorer query "TODO FIXME authentication"`. Markers are combined with
  OR; the other words filter the text or the path. `--limit`, `--page` and
  `--file-type` apply. Ordinary comments without TODO/FIXME/HACK/XXX do not form
  a full-text index; run `analyze` again after a change.
- For later pages of `query`, pass the `--list-id` shown with `--page` and keep
  the same `--limit`. If the list or the page size changed, the command refuses
  to continue; start again from the first page. The `--offset` walk accepts a
  varying page size.
- With `--hybrid`, `--page` walks the first `max(limit + 1, 20)` fused results
  (two pages with `--limit 10`); the last page says so, and `--offset 0` walks
  the complete list. `--rerank` shows one page only, because the model reorders
  on every call: raise `--limit` (50 at most) or run without `--rerank` to page.
- Lexical features are local; `ask`, enrichment and reranking can send data to
  the configured provider. They are optional.
- Impact is that of the indexed relations. Owner expansion is explicit
  (`--expand-owners`); tests are excluded only on request.
- DOCX/PDF with diagrams requires Node, Playwright and Chromium. Without a
  working rendering engine the command fails; degraded options must be chosen
  explicitly. The Chromium sandbox stays enabled by default.
- The desktop app, native installers and features that need a real model or API
  are qualified separately from the Linux CLI.
- A search made only of invisible characters not classified as Unicode spaces
  can return no result. The graph is not a compiler.

## Documentation and development

[Contributing](../CONTRIBUTING.md) ·
[Cold build (French)](BUILDING-COLD.md) · [Changelog](../CHANGELOG.md) ·
[Installation (French)](../INSTALLATION.md).

## Licence

Business Source License 1.1: production use is allowed for your own internal
commercial needs and for personal or non-commercial use. The Additional Use
Grant excludes commercial code-intelligence services offered to third parties
and commercial products or services whose value comes mainly from Code
Explorer. Uses outside this scope require a commercial licence. Read
[LICENSE](../LICENSE) for the full terms and the date of the change to Apache-2.0.
