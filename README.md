# Code Explorer

[Français](README.fr.md) · [Two-page overview (PDF)](docs/plaquette/code-explorer.en.pdf)

"What breaks if I change this function?" Code Explorer builds a map of your code (files, functions, imports, calls) and answers with the names, files and lines to check. You can ask it yourself, or let your coding agent ask.

Analysis, search and impact run on your computer, with no account and no API key.

![Code Explorer parses your files, builds a graph of symbols and calls, and answers through the command line or MCP](docs/plaquette/code-explorer.en.webp)

## Try it on two files

```bash
mkdir ce-demo && cd ce-demo
printf 'def normalize_name(name):\n    return name.strip().lower()\n' > names.py
printf 'from names import normalize_name\n\ndef find_product(name):\n    return normalize_name(name)\n' > shop.py
code-explorer analyze . --skip-git
code-explorer impact normalize_name --direction upstream
```

The answer names the function that depends on `normalize_name`, in another file:

```text
Upstream (called by / potentially impacted if modified):
  Depth 1 (1 nodes):
    Function find_product (shop.py:3)
  Total potentially impacted: 1 symbols
```

On a real project, this replaces a lot of sorting. In the Rust code of Code Explorer itself (`crates/`), a text search for `find_cycles` returns 42 lines in 12 files. `code-explorer impact find_cycles --direction upstream` lists its 8 direct callers, then the functions that call those.

## Install

You need [Rust](https://rustup.rs) 1.88 or newer and a C/C++ compiler.

```bash
cargo install --locked --git https://github.com/phuetz/code-explorer code-explorer-cli
```

Some versions also come with ready-made archives on the [releases page](https://github.com/phuetz/code-explorer/releases). See the [installation guide (French)](INSTALLATION.md) for Windows and Ubuntu.

## Use

| Command | What it does |
|---|---|
| `code-explorer analyze .` | Builds the map of the current project |
| `code-explorer query normalize_name` | Finds a function, a class or a file by name |
| `code-explorer context normalize_name` | Shows who calls it and what it calls |
| `code-explorer impact normalize_name` | Shows what a change could affect |
| `code-explorer status` | Tells you whether the map is up to date |

After changing your code, run `code-explorer analyze . --incremental`. In a Git repository, run `code-explorer hook install` once to do it after every commit. An agent connected with `code-explorer mcp --allow-update` can ask for it itself, with the `update_index` tool.

The map is stored in `.codeexplorer/` inside your project. Add this folder to your `.gitignore`.

## Connect your agent

```bash
code-explorer mcp-install --detect
```

This finds the agents installed on your computer and adds Code Explorer to their MCP settings: Claude Code, Claude Desktop, Codex, Cursor, VS Code, Windsurf, Gemini CLI, OpenCode, Antigravity and Code Buddy. Each file it changes is saved first with a `.bak` suffix. Add `--dry-run --json` to see the changes without making them.

Restart your agent, then ask it: "What breaks if I change `normalize_name`?"

## Languages

- **Calls followed from one file to another:** Python, JavaScript, TypeScript, Java, Kotlin, Go, Rust, C, C++, C#, PHP, Ruby and Swift.
- **Calls followed inside one file:** Bash, Scala and SQL.
- **Partial or experimental:** Razor, Terraform, Rattle, COBOL, VB6/VBA and Fortran.

The [full guide](docs/GUIDE.md) gives the measured coverage of each language.

## Limits

- **The map is an approximation.** Some calls are only decided when the program runs, and the map can miss them. An empty answer does not prove that a function is unused.
- **The map ages.** `code-explorer status` says `STALE` when your files have changed since the last analysis.
- **AI features are optional.** Commands such as `ask` can send code to the provider you configure.

## Learn more

[Full guide](docs/GUIDE.md) · [Connect an agent, step by step](docs/agent-install.md) · [Testing (French)](docs/testing.md) · [Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md)

## License

Business Source License 1.1. You can use Code Explorer for personal or non-commercial purposes, and inside your own company, including in production. You need a commercial license to offer it to third parties as a service, or to sell a product whose value comes mainly from it. The [LICENSE](LICENSE) file has the exact terms and the date when it becomes Apache-2.0.
