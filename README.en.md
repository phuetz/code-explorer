# Code Explorer

Version 0.2.3 · [Français](README.md) · [Installation guide (French)](INSTALLATION.md) · [Website](docs/index.html)

Code Explorer builds a local map of a repository: files, symbols, imports,
calls and inheritance. Its CLI and its MCP server let you find a definition,
list its callers and estimate the consequences of a change, with the paths and
lines to check in the sources.

To try it in five minutes with an already built binary, follow the
[two-file demo](#a-reproducible-demo): `analyze` creates the index, `query`
finds a function and `impact` shows its caller. The
[automated walkthrough](scripts/publication-smoke.py) checks these results and
the MCP responses; it needs neither an account nor an API key. Compiling and
downloading dependencies are not part of these five minutes.

![From the repository to verifiable answers](docs/architecture.svg)

The engine is written in Rust and uses tree-sitter. Indexing, lexical search
and impact analysis work without an API key. LLM features, embeddings and some
renderings need extra dependencies or services. A static graph remains an
approximation: dynamic calls and unresolved relations must be checked in the
code.

## Supported languages

Fourteen languages are parsed with tree-sitter: Python, JavaScript, TypeScript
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

For Java, `impact` follows the compiler’s method lookup in common cases: an unqualified call to the current class, an enclosing class or an indexed supertype (lambdas, anonymous classes, records, enums, interfaces and nested classes included); a call on a class of the same package or an explicitly imported one; a call on a parameter, local variable or field of declared type (under the conditions below); an explicit static import. As in javac, a private method, a static interface method, or a package-access method seen from another package is not inherited, so a static import of the same name applies. A method overrides or hides a supertype’s method when their erased parameter types, each read in its own file, are the same, an `int...` parameter counting as `int[]`; two `Arg` types from different packages remain two overloads. A concrete method inherited from the superclass hides an interface `default` method with the same signature; if that superclass method is abstract, both remain possible and the call has no edge. A private member type of a supertype, or a package-access one seen from another package, is not inherited either: in the subclass, the same name denotes the imported type or the one of the package. The edge is kept as a candidate, with confidence 0.5, when a supertype outside the repository (JDK, library) could also declare the method or give a parameter type another meaning; other Java edges have confidence 0.85.

Known Java limits:

- overloads in one file share one node, so `impact` on one counts the callers of all; same-named methods of several types in one file share that node too;
- no edge is created when the class and one of its supertypes each declare a method of that name accepting the same number of arguments without overriding it (an overload spread over several files);
- an override after substitution of a generic superclass’s type argument is not recognised: with `class App extends Base<String>`, javac treats `total(String)` as overriding `total(T)`, but Code Explorer sees two overloads and the call `total("article")` has no edge;
- no edge is created for a `var` receiver, `new X().m()`, a chained call (`get().m()`), a receiver of generic type, a pattern, `catch` or resource variable, a lambda parameter, an implicit record accessor, or a method named like an `Object` or `Enum` method called with arguments;
- a qualified call (`Type.m()`, `field.m()`, `parameter.m()`) gets an edge only in a top-level class, possibly inside one of its lambdas, that implements no interface and whose superclass, if any, is a repository class without a parent; it stays without an edge in a nested or anonymous class, an enum, a record, an interface, or in a file with an on-demand (`*`) import.

An empty result therefore does not prove that a method has no callers.

Compared with 0.2.2, Java resolution is stricter and some calls that 0.2.2 linked now have no edge. On three repositories measured on 30 November 2026, call edges go from 97 to 163 (Spring Petclinic), from 5,231 to 3,924 (Gson) and from 5,079 to 6,914 (Apache Commons Lang 3.14.0); among the 0.2.2 edges that disappear, 13, 894 and 298 pointed to the method javac actually calls. On these three repositories, no Java-resolved edge points to a file other than that of the method javac calls.

On Linux, indexing all of Apache Commons Lang 3.14.0, Git history excluded, peaks at 184 to 188 MiB resident memory with four threads and 256 to 260 MiB with twenty-four, against 180 and 228 to 229 MiB for 0.2.2 (medians of two series of five alternating runs). Processor time grows by 27% in one series and by 51 to 52% in the other, with four as with twenty-four threads. These figures come from a shared 24-core machine that was loaded during the series; only ratios between versions, measured in alternation, are comparable, and they vary from one series to the next.

The Linux binary examined during acceptance testing requires GLIBC 2.39 or later; the binary produced by CI must be checked separately.

Razor: the page is indexed, but a call from a `.cshtml` view to a C# method is
not linked yet. For ASP.NET, Code Explorer also records controllers, views,
routes, `Web.config` and EDMX models. VB6, Fortran and COBOL are not part of
this version.

## Install the CLI

**Windows PowerShell**: follow the [Windows path](INSTALLATION.md#windows-x64--archive-précompilée)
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
[INSTALLATION.md](INSTALLATION.md). Do not replace a binary while a server is using it.

To build from source, Rust ≥ 1.88 and a C/C++ toolchain are needed:

```bash
cargo build --locked --release -p code-explorer-cli
./target/release/code-explorer --version
```

A build is not promised in five minutes. For an initially empty target, the
Node dependencies and the desktop variants, follow [the cold build recipe](docs/BUILDING-COLD.md).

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

## Connect an agent

Index the repository, then run:

```bash
code-explorer mcp-install --scope project
```

Or configure your MCP client to launch `code-explorer mcp` over stdio. The default
catalogue contains `list_repos`, `query`, `context`, `impact`, `cypher`, `search_code`
and `read_file`. `mcp --all-tools` enables the additional analysis tools.
The installed integration belongs to the repository and must be reviewed before committing.
See [the integration guide](docs/agent-install.md).

## What you can check

For the Rust tests from fresh sources, see [Testing the project](docs/testing.md).

- Definitions and relations: `query`, `context`, `impact`, `cypher`.
- Index health: `status` and `doctor . --json`.
- Git history: `hotspots`, `coupling`, `ownership`, with a real Git repository.
- Reports and documentation: `report`, `generate docs`, `generate html`.
- Symbol relevance: [reproducible bench](docs/symbol-relevance.md).

`status` compares the sources with the manifest of the last indexing, including
uncommitted changes, additions and deletions. It reports `STALE` and the number
of differing source files (`changed_source_files` in JSON). A missing or
unreadable manifest, or a failed read, gives a stale state with an unknown count
(`null`), never a proof of freshness. Untracked sources are included; ignored or
excluded files stay out of scope, as during indexing. A dirty Git tree can be
fresh after `analyze --incremental`. Files out of scope are not counted.

`query` searches symbol names and descriptions: the exact name comes first, and
identifier parts allow `createDraft` → `handleCreateDraft`. It is not a
guaranteed search for arbitrary substrings or literal text. For relations
(`createDossier` → method `create`), use `context createDossier`. The MCP tool
`search_code` searches symbols and then, when nothing is found, literal text
(case-sensitive) in readable indexed files of at most 1 MiB. It returns file,
line and excerpt; non-indexed and sensitive files are not scanned.

The [Go callers bench](docs/bench/ollama-callers.md) provides a pinned corpus,
an oracle and the counting commands. The [versioned result](docs/bench/ollama-callers-results.json)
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

[Contributing](CONTRIBUTING.md) ·
[Cold build](docs/BUILDING-COLD.md) · [Changelog](CHANGELOG.md) ·
[Installation](INSTALLATION.md).

## Licence

Business Source License 1.1: production use is allowed for your own internal
commercial needs and for personal or non-commercial use. The Additional Use
Grant excludes commercial code-intelligence services offered to third parties
and commercial products or services whose value comes mainly from Code
Explorer. Uses outside this scope require a commercial licence. Read
[LICENSE](LICENSE) for the full terms and the date of the change to Apache-2.0.
