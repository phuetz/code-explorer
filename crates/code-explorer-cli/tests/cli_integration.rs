//! Integration tests for the `code-explorer` CLI binary.
//!
//! These tests run the compiled binary and check exit codes + output.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn code_explorer() -> Command {
    Command::new(env!("CARGO_BIN_EXE_code-explorer"))
}

struct TestRepo {
    root: PathBuf,
    explorer_home: PathBuf,
}

impl TestRepo {
    fn new(name: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "code-explorer-cli-{name}-{}-{nonce}",
            std::process::id()
        ));
        let explorer_home = root.join("explorer-home");
        fs::create_dir_all(root.join("src")).expect("failed to create test repository");
        fs::create_dir_all(&explorer_home).expect("failed to create isolated explorer home");

        let fixture = Self {
            root,
            explorer_home,
        };
        fixture.git(&["init", "--quiet"]);
        fixture.git(&[
            "config",
            "user.email",
            "code-explorer-tests@example.invalid",
        ]);
        fixture.git(&["config", "user.name", "Code Explorer Tests"]);
        // The index lives inside the working tree; without this, a `git add -A`
        // in a test would commit the index and a later `git checkout` would
        // refuse to overwrite it.
        fs::write(fixture.root.join(".git/info/exclude"), ".codeexplorer/\n")
            .expect("failed to write git exclude");
        fixture
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .output()
            .expect("failed to run git for test repository");
        assert_success(&output, &format!("git {}", args.join(" ")));
    }

    fn explorer(&self, args: &[&str]) -> Output {
        code_explorer()
            .args(args)
            .env("CODE_EXPLORER_HOME", &self.explorer_home)
            .output()
            .expect("failed to run code-explorer")
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for TestRepo {
    fn drop(&mut self) {
        if std::env::var_os("CODE_EXPLORER_KEEP_TEST_REPOS").is_none() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

fn assert_success(output: &Output, operation: &str) {
    assert!(
        output.status.success(),
        "{operation} failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_missing_render_prerequisite(output: &Output, diagnostic: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "missing renderer prerequisite must fail: {stderr}"
    );
    assert!(
        stderr.contains(&format!("Error: {diagnostic}")) && stderr.contains("install-export.cmd"),
        "missing renderer prerequisite must have an actionable diagnostic: {stderr}"
    );
    eprintln!("Verified missing renderer prerequisite: {diagnostic} (install-export.cmd)");
}

#[test]
fn cli_help_shows_usage() {
    let output = code_explorer()
        .arg("--help")
        .output()
        .expect("failed to run code-explorer");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("analyze"),
        "help should mention analyze command"
    );
    assert!(
        stdout.contains("generate"),
        "help should mention generate command"
    );
    assert!(
        stdout.contains("report"),
        "help should mention report command"
    );
}

#[test]
fn cli_analyze_help() {
    let output = code_explorer()
        .args(["analyze", "--help"])
        .output()
        .expect("failed to run code-explorer analyze --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("--force"),
        "analyze help should mention --force"
    );
}

#[test]
fn cli_incremental_analyze_updates_an_existing_index() {
    let repo = TestRepo::new("incremental-analyze");
    fs::write(
        repo.path().join("src/lib.rs"),
        "pub fn initial_symbol() -> usize { 1 }\n",
    )
    .expect("failed to write initial source");
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "initial fixture",
    ]);

    let repo_arg = repo.path().to_string_lossy().into_owned();
    let initial = repo.explorer(&["analyze", &repo_arg, "--skip-git"]);
    assert_success(&initial, "initial analyze");

    fs::write(
        repo.path().join("src/added.rs"),
        "pub fn incremental_probe_symbol() -> usize { 42 }\n",
    )
    .expect("failed to write added source");

    let incremental = repo.explorer(&["analyze", &repo_arg, "--incremental", "--skip-git"]);
    assert_success(&incremental, "incremental analyze");
    let incremental_stdout = String::from_utf8_lossy(&incremental.stdout);
    assert!(
        !incremental_stdout.contains("Repository already indexed"),
        "--incremental must update an existing index\nstdout:\n{incremental_stdout}"
    );

    let query = repo.explorer(&["query", "incremental_probe_symbol", "--repo", &repo_arg]);
    assert_success(&query, "query after incremental analyze");
    let query_stdout = String::from_utf8_lossy(&query.stdout);
    assert!(
        query_stdout.contains("incremental_probe_symbol"),
        "query should return the symbol added after the initial index\nstdout:\n{query_stdout}"
    );
}

#[test]
fn cli_incremental_analyze_preserves_callers_from_unchanged_files() {
    let repo = TestRepo::new("incremental-callers");
    fs::write(
        repo.path().join("src/a.ts"),
        concat!(
            "import { target } from \"./b\";\n\n",
            "export function caller(): number {\n",
            "  return target();\n",
            "}\n",
        ),
    )
    .expect("failed to write caller source");
    fs::write(
        repo.path().join("src/b.ts"),
        "export function target(): number {\n  return 1;\n}\n",
    )
    .expect("failed to write target source");
    repo.git(&["add", "src/a.ts", "src/b.ts"]);
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "initial TypeScript fixture",
    ]);

    let repo_arg = repo.path().to_string_lossy().into_owned();
    let initial = repo.explorer(&["analyze", &repo_arg, "--skip-git"]);
    assert_success(&initial, "initial analyze");

    fs::write(
        repo.path().join("src/b.ts"),
        concat!(
            "export function target(): number {\n",
            "  const current = 1;\n",
            "  return current;\n",
            "}\n",
        ),
    )
    .expect("failed to modify target source");

    let incremental = repo.explorer(&["analyze", &repo_arg, "--incremental", "--skip-git"]);
    assert_success(&incremental, "incremental analyze");

    let context = repo.explorer(&["context", "target", "--repo", &repo_arg]);
    assert_success(&context, "context after incremental analyze");
    let context_stdout = String::from_utf8_lossy(&context.stdout);
    assert!(
        context_stdout.contains("Lines:  1-4"),
        "incremental request should refresh the changed target location\nstdout:\n{context_stdout}"
    );
    assert!(
        context_stdout.contains("Callers (1):") && context_stdout.contains("Function caller"),
        "incremental request must preserve callers from unchanged files\nstdout:\n{context_stdout}"
    );

    let incremental_stdout = String::from_utf8_lossy(&incremental.stdout);
    assert!(
        incremental_stdout.contains("Parsed:      1"),
        "CLI should report only the modified callee as parsed\nstdout:\n{incremental_stdout}"
    );
}

#[test]
fn cli_report_help() {
    let output = code_explorer()
        .args(["report", "--help"])
        .output()
        .expect("failed to run code-explorer report --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("--json"),
        "report help should mention --json"
    );
}

#[test]
fn cli_config_test_without_config() {
    // An absent configuration fails the check with an actionable message.
    // Override every home candidate used by the loader, without changing the
    // process-wide environment (other tests run in parallel).
    let home = tempfile::tempdir().expect("failed to create isolated config home");
    let output = code_explorer()
        .args(["config", "test"])
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env_remove("HOMEDRIVE")
        .env_remove("HOMEPATH")
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("CODE_EXPLORER_HOME", home.path())
        .output()
        .expect("failed to run code-explorer config test");
    assert!(
        !output.status.success(),
        "missing configuration must fail the connection check"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("No LLM config found"),
        "must report an absent config, not a parse or network error: {output:?}"
    );
}

#[test]
fn cli_status_runs() {
    // Status should succeed (may say no index found, but shouldn't crash)
    let output = code_explorer()
        .arg("status")
        .output()
        .expect("failed to run code-explorer status");
    assert!(output.status.success());
}

#[test]
fn cli_list_runs() {
    let output = code_explorer()
        .arg("list")
        .output()
        .expect("failed to run code-explorer list");
    assert!(output.status.success());
}

#[test]
fn cli_git_analytics_on_fixture() {
    let repo = TestRepo::new("git-analytics");
    fs::write(repo.path().join("src/lib.rs"), "pub fn fixture() {}\n").unwrap();
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["commit", "--quiet", "-m", "fixture"]);
    for command in ["hotspots", "coupling", "ownership"] {
        let output = repo.explorer(&[command, "--path", repo.path().to_str().unwrap()]);
        assert_success(&output, command);
    }
}

#[test]
fn cli_cypher_no_index() {
    let empty_repo = tempfile::tempdir().expect("failed to create empty repository");
    let output = code_explorer()
        .current_dir(empty_repo.path())
        .args(["cypher", "MATCH (n) RETURN n LIMIT 1"])
        .output()
        .expect("failed to run code-explorer cypher");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("No index found"));
}

#[test]
fn cli_doctor_reports_a_healthy_index_and_exits_zero() {
    let repo = TestRepo::new("doctor-healthy");
    fs::write(
        repo.path().join("src/lib.rs"),
        "pub fn doctor_symbol() -> usize { 1 }\n",
    )
    .expect("failed to write source");
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "doctor fixture",
    ]);

    let repo_arg = repo.path().to_string_lossy().into_owned();
    assert_success(&repo.explorer(&["analyze", &repo_arg]), "analyze");

    let output = repo.explorer(&["doctor", &repo_arg]);
    assert_success(&output, "doctor");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for id in [
        "path",
        "index",
        "schema",
        "registry",
        "coverage",
        "freshness",
    ] {
        assert!(
            stdout.contains(id),
            "doctor should report '{id}':\n{stdout}"
        );
    }
    assert!(
        stdout.contains("[OK   ] index"),
        "a freshly indexed repository should have a healthy index:\n{stdout}"
    );
    assert!(
        stdout.contains("[OK   ] registry"),
        "analyze should have registered the repository:\n{stdout}"
    );
}

#[test]
fn cli_doctor_json_is_parsable_and_exits_one_when_unindexed() {
    let repo = TestRepo::new("doctor-unindexed");
    let repo_arg = repo.path().to_string_lossy().into_owned();

    let output = repo.explorer(&["doctor", &repo_arg, "--json"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "an unindexed repository must fail the doctor\nstdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );

    let parsed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("doctor --json must emit valid JSON");
    assert_eq!(parsed["status"], "error");
    let index = parsed["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .find(|c| c["id"] == "index")
        .expect("index check");
    assert_eq!(index["level"], "error");
    assert!(index["fix"]
        .as_str()
        .expect("index check must carry a fix")
        .contains("code-explorer analyze"));
}

/// Build a synthetic prose repository: `count` Markdown chapters, each with a
/// title, two sub-headings and a link to the next chapter.
fn write_prose_corpus(root: &Path, count: usize) {
    fs::create_dir_all(root.join("chapters")).expect("failed to create chapters directory");
    for i in 0..count {
        let next = (i + 1) % count;
        let body = format!(
            "# Chapter {i} title\n\n\
             Opening paragraph of chapter {i}.\n\n\
             ## Section {i} alpha\n\n\
             Some prose about topic alpha.\n\n\
             ## Section {i} beta\n\n\
             Continue with [chapter {next}](chapter-{next:03}.md).\n"
        );
        fs::write(root.join(format!("chapters/chapter-{i:03}.md")), body)
            .expect("failed to write chapter");
    }
    fs::write(
        root.join("README.md"),
        "# Book\n\nStart at [chapter zero](chapters/chapter-000.md).\n",
    )
    .expect("failed to write README");
}

#[test]
fn cli_prose_repository_indexes_every_markdown_file_with_its_headings() {
    let repo = TestRepo::new("prose-corpus");
    write_prose_corpus(repo.path(), 300);
    // One build script, so the repository is not 100% prose but still far
    // below the 30% code threshold that turns prose indexing on.
    fs::write(repo.path().join("src/build.rs"), "fn main() {}\n").expect("failed to write source");
    repo.git(&["add", "-A"]);
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "prose fixture",
    ]);

    let repo_arg = repo.path().to_string_lossy().into_owned();
    let analyze = repo.explorer(&["analyze", &repo_arg]);
    assert_success(&analyze, "analyze prose repository");
    let stdout = String::from_utf8_lossy(&analyze.stdout);
    assert!(
        stdout.contains("Documents:   301"),
        "every Markdown file should be indexed:\n{stdout}"
    );

    // Headings became searchable symbols.
    let context = repo.explorer(&["context", "Chapter 42 title", "--repo", &repo_arg]);
    assert_success(&context, "context on a heading");
    let context_out = String::from_utf8_lossy(&context.stdout);
    assert!(
        context_out.contains("chapter-042.md"),
        "context should locate the heading in its document:\n{context_out}"
    );

    // Full-text search reaches prose.
    let query = repo.explorer(&[
        "query",
        "Section 7 beta",
        "--repo",
        &repo_arg,
        "--limit",
        "5",
    ]);
    assert_success(&query, "query prose");
    let query_out = String::from_utf8_lossy(&query.stdout);
    assert!(
        query_out.contains("chapter-007.md"),
        "search should reach document headings:\n{query_out}"
    );

    // Internal links became edges: the README points at chapter zero.
    let impact = repo.explorer(&[
        "impact",
        "chapter-000.md",
        "--repo",
        &repo_arg,
        "--direction",
        "upstream",
    ]);
    assert_success(&impact, "impact on a linked document");
    let impact_out = String::from_utf8_lossy(&impact.stdout);
    assert!(
        impact_out.contains("README.md") || impact_out.contains("chapter-299.md"),
        "a resolved Markdown link should be traversable:\n{impact_out}"
    );
}

#[test]
fn cli_no_docs_keeps_a_prose_repository_code_only() {
    let repo = TestRepo::new("prose-optout");
    write_prose_corpus(repo.path(), 5);
    fs::write(repo.path().join("src/lib.rs"), "pub fn f() {}\n").expect("failed to write source");
    repo.git(&["add", "-A"]);
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "prose optout fixture",
    ]);

    let repo_arg = repo.path().to_string_lossy().into_owned();
    let analyze = repo.explorer(&["analyze", &repo_arg, "--no-docs"]);
    assert_success(&analyze, "analyze with --no-docs");
    let stdout = String::from_utf8_lossy(&analyze.stdout);
    assert!(
        !stdout.contains("Documents:"),
        "--no-docs must not index prose:\n{stdout}"
    );
}

#[test]
fn cli_include_docs_indexes_prose_in_a_code_repository() {
    let repo = TestRepo::new("prose-optin");
    fs::write(repo.path().join("NOTES.md"), "# Design notes\n\nbody\n")
        .expect("failed to write notes");
    for i in 0..10 {
        fs::write(
            repo.path().join(format!("src/mod{i}.rs")),
            format!("pub fn f{i}() {{}}\n"),
        )
        .expect("failed to write source");
    }
    repo.git(&["add", "-A"]);
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "code fixture",
    ]);

    let repo_arg = repo.path().to_string_lossy().into_owned();

    // Default: a code repository does not pay for a documentation pass.
    let plain = repo.explorer(&["analyze", &repo_arg]);
    assert_success(&plain, "analyze code repository");
    assert!(
        !String::from_utf8_lossy(&plain.stdout).contains("Documents:"),
        "a mostly-code repository should not index prose by default"
    );

    // Opt in explicitly.
    let opted = repo.explorer(&["analyze", &repo_arg, "--force", "--include-docs"]);
    assert_success(&opted, "analyze --include-docs");
    let stdout = String::from_utf8_lossy(&opted.stdout);
    assert!(
        stdout.contains("Documents:   1"),
        "--include-docs must index prose:\n{stdout}"
    );
}

// ─── Incremental indexing: renames, deletions, branch switches ───────────
//
// The oracle is equivalence: after an incremental run, the graph must be the
// one a full re-index would have produced. That catches orphan nodes, stale
// folders and dangling edges in a single assertion, without depending on
// timing (the timing oracle stays `#[ignore]`, as in the earlier slices).

fn load_graph(repo: &Path) -> code_explorer_core::graph::KnowledgeGraph {
    code_explorer_db::snapshot::load_snapshot(&repo.join(".codeexplorer/graph.bin"))
        .expect("snapshot should load")
}

fn node_ids(graph: &code_explorer_core::graph::KnowledgeGraph) -> Vec<String> {
    let mut ids: Vec<String> = graph.iter_nodes().map(|n| n.id.clone()).collect();
    ids.sort();
    ids
}

fn relationship_ids(graph: &code_explorer_core::graph::KnowledgeGraph) -> Vec<String> {
    let mut ids: Vec<String> = graph.iter_relationships().map(|r| r.id.clone()).collect();
    ids.sort();
    ids
}

fn assert_no_dangling_edges(graph: &code_explorer_core::graph::KnowledgeGraph) {
    let ids: std::collections::HashSet<String> = graph.iter_nodes().map(|n| n.id.clone()).collect();
    for rel in graph.iter_relationships() {
        assert!(
            ids.contains(&rel.source_id),
            "relationship {} points at a missing source {}",
            rel.id,
            rel.source_id
        );
        assert!(
            ids.contains(&rel.target_id),
            "relationship {} points at a missing target {}",
            rel.id,
            rel.target_id
        );
    }
}

fn parsed_files_in_last_run(repo: &Path) -> u64 {
    let raw = fs::read_to_string(repo.join(".codeexplorer/analyze.json"))
        .expect("analyze.json should exist");
    let value: serde_json::Value = serde_json::from_str(&raw).expect("analyze.json is JSON");
    value["parsed_files"].as_u64().expect("parsed_files")
}

fn commit_all(repo: &TestRepo, message: &str) {
    repo.git(&["add", "-A"]);
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        message,
    ]);
}

fn seed_modules(repo: &TestRepo, count: usize) {
    for i in 0..count {
        fs::write(
            repo.path().join(format!("src/mod{i}.rs")),
            format!("pub fn symbol_{i}() -> usize {{ {i} }}\n"),
        )
        .expect("failed to write module");
    }
}

#[test]
fn cli_incremental_after_a_rename_matches_a_full_reindex() {
    let repo = TestRepo::new("incr-rename");
    seed_modules(&repo, 6);
    fs::create_dir_all(repo.path().join("legacy")).expect("failed to create legacy dir");
    fs::write(
        repo.path().join("legacy/old_name.rs"),
        "pub fn moved_symbol() -> usize { 41 }\n",
    )
    .expect("failed to write file");
    commit_all(&repo, "seed");

    let repo_arg = repo.path().to_string_lossy().into_owned();
    assert_success(&repo.explorer(&["analyze", &repo_arg]), "initial analyze");

    fs::rename(
        repo.path().join("legacy/old_name.rs"),
        repo.path().join("src/new_name.rs"),
    )
    .expect("failed to rename");
    commit_all(&repo, "rename");

    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--incremental"]),
        "incremental analyze after rename",
    );
    let incremental = load_graph(repo.path());
    // Only the moved file is re-parsed; the six untouched modules are reused.
    assert!(
        parsed_files_in_last_run(repo.path()) <= 2,
        "an incremental run must not re-parse unchanged files"
    );

    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--force"]),
        "full re-index",
    );
    let full = load_graph(repo.path());

    assert_eq!(
        node_ids(&incremental),
        node_ids(&full),
        "incremental graph must equal a full re-index after a rename"
    );
    assert_eq!(relationship_ids(&incremental), relationship_ids(&full));
    assert_no_dangling_edges(&incremental);
    assert!(
        !incremental
            .iter_nodes()
            .any(|n| n.properties.file_path.starts_with("legacy")),
        "the old path must leave no node behind, folder included"
    );
}

#[test]
fn cli_incremental_after_a_deletion_matches_a_full_reindex() {
    let repo = TestRepo::new("incr-delete");
    seed_modules(&repo, 5);
    fs::create_dir_all(repo.path().join("doomed")).expect("failed to create dir");
    fs::write(
        repo.path().join("doomed/gone.rs"),
        "pub fn about_to_vanish() {}\n",
    )
    .expect("failed to write file");
    commit_all(&repo, "seed");

    let repo_arg = repo.path().to_string_lossy().into_owned();
    assert_success(&repo.explorer(&["analyze", &repo_arg]), "initial analyze");

    fs::remove_dir_all(repo.path().join("doomed")).expect("failed to delete");
    commit_all(&repo, "delete");

    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--incremental"]),
        "incremental analyze after deletion",
    );
    let incremental = load_graph(repo.path());

    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--force"]),
        "full re-index",
    );
    let full = load_graph(repo.path());

    assert_eq!(node_ids(&incremental), node_ids(&full));
    assert_eq!(relationship_ids(&incremental), relationship_ids(&full));
    assert_no_dangling_edges(&incremental);
    assert!(
        !incremental
            .iter_nodes()
            .any(|n| n.properties.file_path.starts_with("doomed")),
        "a deleted directory must leave no node behind"
    );
}

#[test]
fn cli_incremental_after_a_branch_switch_matches_a_full_reindex() {
    let repo = TestRepo::new("incr-branch");
    seed_modules(&repo, 8);
    commit_all(&repo, "base");

    let repo_arg = repo.path().to_string_lossy().into_owned();
    assert_success(
        &repo.explorer(&["analyze", &repo_arg]),
        "analyze on the base branch",
    );

    // The default branch name depends on the host git configuration.
    let base_branch = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .current_dir(repo.path())
            .output()
            .expect("failed to read the current branch")
            .stdout,
    )
    .expect("branch name is utf-8")
    .trim()
    .to_string();

    // A feature branch touches two files out of eight.
    repo.git(&["checkout", "--quiet", "-b", "feature"]);
    fs::write(
        repo.path().join("src/mod0.rs"),
        "pub fn symbol_0() -> usize { 100 }\npub fn only_on_feature() {}\n",
    )
    .expect("failed to write");
    fs::remove_file(repo.path().join("src/mod7.rs")).expect("failed to remove");
    commit_all(&repo, "feature work");

    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--incremental"]),
        "incremental analyze after branch switch",
    );
    let incremental = load_graph(repo.path());
    assert!(
        parsed_files_in_last_run(repo.path()) <= 2,
        "switching branch must only re-parse what actually differs"
    );

    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--force"]),
        "full re-index on the feature branch",
    );
    let full = load_graph(repo.path());

    assert_eq!(node_ids(&incremental), node_ids(&full));
    assert_eq!(relationship_ids(&incremental), relationship_ids(&full));
    assert!(incremental
        .iter_nodes()
        .any(|n| n.properties.name == "only_on_feature"));
    assert!(!incremental
        .iter_nodes()
        .any(|n| n.properties.file_path == "src/mod7.rs"));

    // Going back must be just as incremental, and just as exact.
    repo.git(&["checkout", "--quiet", &base_branch]);
    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--incremental"]),
        "incremental analyze back on the base branch",
    );
    let back = load_graph(repo.path());
    assert!(back
        .iter_nodes()
        .any(|n| n.properties.file_path == "src/mod7.rs"));
    assert!(!back
        .iter_nodes()
        .any(|n| n.properties.name == "only_on_feature"));
    assert_no_dangling_edges(&back);
}

#[test]
fn cli_doctor_reports_a_branch_switch_as_an_out_of_date_index() {
    let repo = TestRepo::new("incr-doctor");
    seed_modules(&repo, 3);
    commit_all(&repo, "base");

    let repo_arg = repo.path().to_string_lossy().into_owned();
    assert_success(
        &repo.explorer(&["analyze", &repo_arg]),
        "analyze on the base branch",
    );

    repo.git(&["checkout", "--quiet", "-b", "feature"]);
    fs::write(repo.path().join("src/mod0.rs"), "pub fn changed() {}\n").expect("failed to write");
    commit_all(&repo, "one");
    fs::write(repo.path().join("src/mod1.rs"), "pub fn changed_too() {}\n")
        .expect("failed to write");
    commit_all(&repo, "two");

    let output = repo.explorer(&["doctor", &repo_arg, "--json"]);
    let parsed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("doctor --json must emit valid JSON");
    let freshness = parsed["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["id"] == "freshness")
        .expect("freshness check");
    assert_eq!(freshness["level"], "warn");
    assert!(
        freshness["summary"]
            .as_str()
            .unwrap()
            .contains("2 commit(s) behind"),
        "doctor should count the commits: {}",
        freshness["summary"]
    );
}

/// Timing oracle: kept `#[ignore]` like the earlier incremental slices — wall
/// clock is not a deterministic assertion on a shared machine. Run with
/// `cargo test -p code-explorer-cli --test cli_integration -- --ignored`.
#[test]
#[ignore = "timing oracle: wall-clock, not deterministic on a shared machine"]
fn cli_incremental_is_faster_than_a_full_reindex() {
    use std::time::Instant;

    let repo = TestRepo::new("incr-timing");
    seed_modules(&repo, 120);
    commit_all(&repo, "seed");

    let repo_arg = repo.path().to_string_lossy().into_owned();
    assert_success(&repo.explorer(&["analyze", &repo_arg]), "initial analyze");

    fs::write(repo.path().join("src/mod0.rs"), "pub fn touched() {}\n").expect("failed to write");

    let start = Instant::now();
    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--incremental"]),
        "incremental analyze",
    );
    let incremental = start.elapsed();

    let start = Instant::now();
    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--force"]),
        "full analyze",
    );
    let full = start.elapsed();

    assert!(
        incremental < full,
        "incremental {incremental:?} should beat a full re-index {full:?}"
    );
}

// ─── Indexing budget: counting before parsing ────────────────────────────

/// Fill `repo` with `n` trivial TypeScript modules under `dir`.
fn seed_budget_modules(repo: &TestRepo, dir: &str, n: usize) {
    let target = repo.path().join(dir);
    fs::create_dir_all(&target).expect("failed to create module directory");
    for i in 0..n {
        fs::write(
            target.join(format!("mod{i}.ts")),
            format!("export const value{i} = {i};\n"),
        )
        .expect("failed to write module");
    }
}

#[test]
fn analyze_counts_candidates_before_parsing() {
    let repo = TestRepo::new("candidates");
    seed_budget_modules(&repo, "src", 12);

    let output = repo.explorer(&["analyze", repo.path().to_str().unwrap()]);
    assert_success(&output, "analyze");
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(
        stdout.contains("Candidates:"),
        "analyze must say how big the job is before running it:\n{stdout}"
    );
    assert!(
        stdout.contains("12 parseable"),
        "the candidate count must be the real one:\n{stdout}"
    );
    assert!(
        stdout.contains("Exclusions:") && stdout.contains("target"),
        "analyze must name the rules it applied:\n{stdout}"
    );
}

#[test]
fn analyze_refuses_a_repository_over_the_file_budget() {
    let repo = TestRepo::new("budget");
    seed_budget_modules(&repo, "src", 12);
    seed_budget_modules(&repo, "generated", 30);
    seed_budget_modules(&repo, "fixtures", 20);

    let output = repo.explorer(&[
        "analyze",
        repo.path().to_str().unwrap(),
        "--max-files",
        "20",
    ]);
    assert!(
        !output.status.success(),
        "analyze must refuse, not run: {output:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Refusing to index 62 candidate files"),
        "the refusal must state the count:\n{stderr}"
    );
    assert!(
        stderr.contains("Largest directories after exclusions") && stderr.contains("generated"),
        "the refusal must name the directories that carry the cost:\n{stderr}"
    );
    assert!(
        stderr.contains("--exclude generated"),
        "the refusal must hand over a runnable command:\n{stderr}"
    );
    // And it must refuse *before* writing an index.
    assert!(
        !repo.path().join(".codeexplorer/graph.bin").exists(),
        "a refused run must leave no index behind"
    );
}

#[test]
fn excluding_the_heavy_directory_brings_the_repository_under_budget() {
    let repo = TestRepo::new("budget-fixed");
    seed_budget_modules(&repo, "src", 12);
    seed_budget_modules(&repo, "generated", 30);
    seed_budget_modules(&repo, "fixtures", 20);

    let output = repo.explorer(&[
        "analyze",
        repo.path().to_str().unwrap(),
        "--max-files",
        "20",
        "--exclude",
        "generated",
        "--exclude",
        "fixtures",
    ]);
    assert_success(&output, "analyze --exclude generated --exclude fixtures");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("12 parseable"),
        "the exclusion must remove the generated modules:\n{stdout}"
    );
    assert!(repo.path().join(".codeexplorer/graph.bin").exists());
}

#[test]
fn max_files_zero_removes_the_guard() {
    let repo = TestRepo::new("budget-off");
    seed_budget_modules(&repo, "src", 12);

    let output = repo.explorer(&["analyze", repo.path().to_str().unwrap(), "--max-files", "0"]);
    assert_success(&output, "analyze --max-files 0");
}

#[test]
fn default_exclusions_keep_vendored_code_and_skip_archives() {
    let repo = TestRepo::new("vendored");
    seed_budget_modules(&repo, "src", 5);
    seed_budget_modules(&repo, "node_modules/left-pad", 40);
    seed_budget_modules(&repo, "_archive", 25);

    let output = repo.explorer(&["analyze", repo.path().to_str().unwrap()]);
    assert_success(&output, "analyze");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("45 parseable"),
        "vendored code must be indexed and archived code skipped:\n{stdout}"
    );

    let output = repo.explorer(&[
        "analyze",
        repo.path().to_str().unwrap(),
        "--force",
        "--no-default-excludes",
    ]);
    assert_success(&output, "analyze --no-default-excludes");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("70 parseable"),
        "--no-default-excludes must bring all 70 files back:\n{stdout}"
    );
}

/// A cloned repository can ship `.codeexplorer` as a link, absolute or
/// relative, to any directory of the user (another project's index, for
/// instance). Neither `analyze` nor `generate` may then write into, or clean,
/// the directory it points to.
#[cfg(unix)]
#[test]
fn linked_index_directory_is_refused_before_anything_is_written() {
    let donor = TestRepo::new("linked-index-donor");
    fs::write(donor.path().join("src/lib.rs"), "pub fn donor() {}\n").unwrap();
    let donor_arg = donor.path().display().to_string();
    assert_success(
        &donor.explorer(&["analyze", &donor_arg, "--skip-git", "--no-docs"]),
        "donor analyze",
    );

    for relative in [false, true] {
        let repo = TestRepo::new(if relative {
            "linked-index-rel"
        } else {
            "linked-index-abs"
        });
        fs::write(repo.path().join("src/lib.rs"), "pub fn f() {}\n").unwrap();
        // The victim: a directory that looks like an existing index.
        let outside = repo.path().join("outside-index");
        fs::create_dir_all(outside.join("docs")).unwrap();
        fs::write(outside.join("docs/secret.md"), "CANARY-DELETE-THIS\n").unwrap();
        fs::write(outside.join("meta.json"), "BEFORE-META").unwrap();
        fs::copy(
            donor.path().join(".codeexplorer/graph.bin"),
            outside.join("graph.bin"),
        )
        .unwrap();
        let graph_before = fs::read(outside.join("graph.bin")).unwrap();
        let target = if relative {
            PathBuf::from("outside-index")
        } else {
            outside.clone()
        };
        std::os::unix::fs::symlink(&target, repo.path().join(".codeexplorer")).unwrap();
        let repo_arg = repo.path().display().to_string();

        let analyze = repo.explorer(&["analyze", &repo_arg, "--skip-git", "--force", "--no-docs"]);
        let generate = repo.explorer(&["generate", "html", "--path", &repo_arg]);
        let docs = repo.explorer(&["generate", "docs", "--path", &repo_arg]);

        let label = if relative { "relative" } else { "absolute" };
        assert!(
            !analyze.status.success(),
            "{label}: analyze accepted the link"
        );
        assert!(
            !generate.status.success(),
            "{label}: generate html accepted the link"
        );
        assert!(
            !docs.status.success(),
            "{label}: generate docs accepted the link"
        );
        assert_eq!(
            fs::read_to_string(outside.join("meta.json")).unwrap(),
            "BEFORE-META",
            "{label}: analyze rewrote the linked index"
        );
        assert_eq!(fs::read(outside.join("graph.bin")).unwrap(), graph_before);
        assert_eq!(
            fs::read_to_string(outside.join("docs/secret.md")).unwrap_or_default(),
            "CANARY-DELETE-THIS\n",
            "{label}: generate cleaned the linked docs directory"
        );
        let mut written: Vec<_> = fs::read_dir(&outside)
            .unwrap()
            .chain(fs::read_dir(outside.join("docs")).unwrap())
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        written.sort();
        assert_eq!(
            written,
            ["docs", "graph.bin", "meta.json", "secret.md"],
            "{label}: files written through the link"
        );
        assert!(fs::symlink_metadata(repo.path().join(".codeexplorer"))
            .unwrap()
            .file_type()
            .is_symlink());
    }
}

/// `generate context`, `agent-skill`, `wiki` and `skills` write into the
/// working tree. A repository can plant those names as links (`.codex` to
/// the user's own `~/.codex`, `AGENTS.md` to a dotfile): the generated files
/// must replace a linked file or refuse a linked directory, never follow it.
#[cfg(unix)]
#[test]
fn generated_repository_files_never_follow_planted_links() {
    let repo = TestRepo::new("planted-output-links");
    fs::write(
        repo.path().join("src/lib.rs"),
        "pub fn alpha() { beta(); }\npub fn beta() {}\n",
    )
    .unwrap();
    let repo_arg = repo.path().display().to_string();
    assert_success(
        &repo.explorer(&["analyze", &repo_arg, "--skip-git", "--no-docs"]),
        "analyze",
    );
    let outside = repo.path().join("outside");
    for dir in ["codex-home", "agents-home", "wiki", "skills"] {
        fs::create_dir_all(outside.join(dir)).unwrap();
    }
    fs::write(outside.join("dotfile"), "VICTIM-DOTFILE\n").unwrap();
    let link = |target: &str, name: &str| {
        std::os::unix::fs::symlink(outside.join(target), repo.path().join(name)).unwrap()
    };
    link("dotfile", "AGENTS.md");
    link("codex-home", ".codex");
    link("agents-home", ".agents");
    link("wiki", "wiki");
    link("skills", "skills");

    for target in ["context", "agent-skill", "wiki", "skills", "all"] {
        let _ = repo.explorer(&["generate", target, "--path", &repo_arg]);
    }

    assert_eq!(
        fs::read_to_string(outside.join("dotfile")).unwrap(),
        "VICTIM-DOTFILE\n",
        "AGENTS.md was written through the link"
    );
    for dir in ["codex-home", "agents-home", "wiki", "skills"] {
        let written: Vec<_> = fs::read_dir(outside.join(dir)).unwrap().collect();
        assert!(
            written.is_empty(),
            "{dir}: generated files written through the link"
        );
    }
    let agents = fs::symlink_metadata(repo.path().join("AGENTS.md")).unwrap();
    assert!(
        agents.is_file(),
        "AGENTS.md should be a regular file of the repository"
    );
}

#[test]
fn cli_validate_docs_exits_with_error_code_with_and_without_json() {
    let repo = TestRepo::new("validate-docs-exit");
    std::fs::create_dir_all(repo.path().join(".codeexplorer/docs")).unwrap();
    std::fs::write(
        repo.path().join(".codeexplorer/docs/a.md"),
        "# T\nTODO fix [x](nope.md)\n",
    )
    .unwrap();

    let repo_arg = repo.path().to_string_lossy().into_owned();

    let output_json = repo.explorer(&["validate-docs", "--repo", &repo_arg, "--json"]);
    assert_eq!(
        output_json.status.code(),
        Some(2),
        "validate-docs --json should exit with code 2 on RED issues"
    );

    let stdout = String::from_utf8(output_json.stdout).unwrap();
    let json_val: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(
        json_val["red_count"].as_u64().unwrap() > 0,
        "json output should indicate red issues"
    );

    let output_normal = repo.explorer(&["validate-docs", "--repo", &repo_arg]);
    assert_eq!(
        output_normal.status.code(),
        Some(2),
        "validate-docs should exit with code 2 on RED issues"
    );
}

#[test]
fn cli_failed_analyze_does_not_leave_a_misleading_index() {
    let repo = TestRepo::new("failed_analyze");
    let src_dir = repo.path().join("src");
    fs::write(
        src_dir.join("lib.rs"),
        "pub fn helper(x: &str) -> &str { x }",
    )
    .unwrap();

    // Make registry saving fail by creating a directory instead of the registry JSON file
    let registry_dir = repo.explorer_home.join(".codeexplorer/registry.json");
    fs::create_dir_all(&registry_dir).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(&["analyze", repo.path().to_str().unwrap(), "--skip-git"])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .output()
        .expect("failed to run code-explorer");

    // The test initially expected register_repo to fail the command if it failed,
    // but register_repo returns an error which causes the `run` fn to return an error,
    // which in `main.rs` is printed and causes exit code 1.
    assert!(
        !output.status.success(),
        "analyze should fail when registry cannot be written: stdout={}, stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let status_output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(&["status"])
        .current_dir(repo.path())
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .output()
        .expect("failed to run code-explorer status");

    let stdout = String::from_utf8_lossy(&status_output.stdout);
    assert!(
        !stdout.contains("Status: INDEXED"),
        "status should not report as INDEXED after failed analyze"
    );

    // Remove the blocking directory to allow registry creation
    fs::remove_dir_all(&registry_dir).unwrap();

    let output2 = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(&["analyze", repo.path().to_str().unwrap(), "--skip-git"])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .output()
        .expect("failed to run code-explorer");

    let stdout2 = String::from_utf8_lossy(&output2.stdout);
    assert!(output2.status.success(), "second analyze should succeed");
    assert!(
        !stdout2.contains("Repository already indexed"),
        "second analyze should not say 'already indexed'"
    );

    let graph_bin = repo.path().join(".codeexplorer/graph.bin");
    assert!(
        graph_bin.exists(),
        "graph.bin should exist after successful analyze"
    );
}

#[test]
fn test_stale_index_warning() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let home = temp.path().join("home");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert_success(&output, "git fixture");
    };
    let explorer = |args: &[&str]| {
        code_explorer()
            .args(args)
            .current_dir(&repo)
            .env("CODE_EXPLORER_HOME", &home)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    // This fixture compares source bytes. A user-level autocrlf setting would
    // change LF to CRLF on checkout, correctly making the snapshot stale.
    git(&["config", "core.autocrlf", "false"]);
    git(&[
        "config",
        "user.email",
        "code-explorer-tests@example.invalid",
    ]);
    git(&["config", "user.name", "Code Explorer Tests"]);
    git(&["config", "commit.gpgsign", "false"]);
    fs::write(repo.join("o.rs"), "fn old_fn(){}\n").unwrap();
    git(&["add", "o.rs"]);
    git(&["commit", "-qm", "base"]);
    assert_success(&explorer(&["analyze", "."]), "analyze");
    let check = |stale: bool, dirty: bool| {
        for args in [
            vec!["query", "old_fn"],
            vec!["context", "old_fn"],
            vec!["impact", "old_fn"],
        ] {
            let output = explorer(&args);
            assert_success(&output, "read command");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                stderr.contains("WARNING: index perime"),
                stale,
                "{args:?}: {stderr}"
            );
            assert_eq!(
                stderr.contains("sources modifiees depuis indexation"),
                dirty,
                "the warning must explain changes relative to the indexed sources: {stderr}"
            );
        }
        let output = explorer(&["status", "--repo", "."]);
        assert_success(&output, "status");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stdout.contains("WARNING: Index is stale!"),
            stale,
            "{stdout}"
        );
        assert_eq!(stdout.contains("Index is up-to-date."), !stale, "{stdout}");
    };
    check(false, false);
    fs::write(repo.join(".mcp.json"), "{}\n").unwrap();
    check(false, false);
    fs::remove_file(repo.join(".mcp.json")).unwrap();
    check(false, false);
    // Follow the README installation after indexing. Agent instructions and
    // MCP settings must not invalidate the source index, including reruns.
    fs::write(repo.join("CLAUDE.md"), "Project guidance.\n").unwrap();
    for _ in 0..2 {
        assert_success(
            &explorer(&["mcp-install", "--client", "claude", "--scope", "project"]),
            "mcp-install",
        );
        check(false, false);
    }
    let instructions = fs::read_to_string(repo.join("CLAUDE.md")).unwrap();
    assert!(instructions.starts_with("Project guidance.\n"));
    assert_eq!(
        instructions.matches("<!-- code-explorer:start -->").count(),
        1
    );
    assert!(repo.join("AGENTS.md").exists());
    let snapshot = fs::read(repo.join(".codeexplorer/graph.bin")).unwrap();
    for path in ["CLAUDE.md", "AGENTS.md", ".mcp.json"] {
        git(&["add", "--", path]);
    }
    git(&["commit", "-qm", "Consignes et integration MCP"]);
    check(false, false);
    let output = explorer(&["status", "--json"]);
    assert_success(&output, "status after committing integration metadata");
    let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status["up_to_date"], true);
    assert_eq!(status["indexed_sources_changed"], false);
    assert_eq!(status["agent_integration_only_commit_change"], true);
    assert_ne!(status["current_commit"], status["meta"]["lastCommit"]);
    assert_eq!(
        snapshot,
        fs::read(repo.join(".codeexplorer/graph.bin")).unwrap()
    );
    let output = explorer(&["doctor", ".", "--json"]);
    let doctor: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let freshness = doctor["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "freshness")
        .unwrap();
    assert_eq!(freshness["level"], "ok", "{freshness}");
    // The metadata-only commit must not hide a subsequent source modification.
    fs::write(repo.join("o.rs"), "fn old_fn(){}\nfn changed(){}\n").unwrap();
    check(true, true);
    git(&["checkout", "--", "o.rs"]);
    check(false, false);
    fs::write(repo.join("t.rs"), "fn third(){}\n").unwrap();
    git(&["add", "t.rs"]);
    git(&["commit", "-qm", "change"]);
    check(true, true);
    assert_success(&explorer(&["analyze", "--force", "."]), "reindex");
    check(false, false);
    fs::write(repo.join("o.rs"), "fn zzz(){}\nfn old_fn(){}\n").unwrap();
    assert_eq!(
        code_explorer_core::storage::git::has_uncommitted_changes(&repo),
        Some(true)
    );
    check(true, true);
    assert_success(&explorer(&["analyze", "."]), "index dirty sources");
    check(false, false);
    git(&["checkout", "--", "o.rs"]);
    check(true, true); // Reverting sources differs from the dirty snapshot.
    assert_success(&explorer(&["analyze", "."]), "index reverted sources");
    check(false, false);
    // A source name containing the index directory name is still a real change.
    fs::write(repo.join("source.codeexplorer.rs"), "fn extra(){}\n").unwrap();
    check(true, true);
}

#[test]
fn cli_persistence_success_summary_follows_writes() {
    let repo = TestRepo::new("summary-persistence");
    fs::write(repo.path().join("src/lib.rs"), "pub fn helper() {}\n").unwrap();
    let blocker = repo.explorer_home.join(".codeexplorer/registry.json");
    fs::create_dir_all(&blocker).unwrap();
    let args = [
        "analyze",
        repo.path().to_str().unwrap(),
        "--skip-git",
        "--force",
    ];
    let failed = repo.explorer(&args);
    assert!(!failed.status.success());
    assert!(
        !String::from_utf8_lossy(&failed.stdout).contains("Indexing complete!"),
        "success must not be announced when registry writing fails"
    );
    assert!(
        !repo.path().join(".codeexplorer/meta.json").exists(),
        "failed first indexing must not publish metadata"
    );
    let status = repo.explorer(&["status", repo.path().to_str().unwrap(), "--json"]);
    assert_success(&status, "status after registry failure");
    let state: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(state["indexed"], false);
    fs::remove_dir_all(&blocker).unwrap();
    let graph = repo.path().join(".codeexplorer/graph.bin");
    if graph.is_file() {
        fs::remove_file(&graph).unwrap();
    }
    fs::create_dir_all(&graph).unwrap();
    let failed = repo.explorer(&args);
    assert!(!failed.status.success());
    assert!(
        !String::from_utf8_lossy(&failed.stdout).contains("Indexing complete!"),
        "success must not be announced when graph writing fails"
    );
    assert!(!code_explorer_core::storage::repo_manager::has_index(
        repo.path()
    ));
    fs::remove_dir_all(&graph).unwrap();
    let success = repo.explorer(&args);
    assert_success(&success, "analyze after repairing storage");
    let stdout = String::from_utf8_lossy(&success.stdout);
    let complete = stdout.find("Indexing complete!").unwrap();
    assert!(stdout.find("Graph snapshot saved").unwrap() < complete);
    assert!(stdout.find("CSVs saved").unwrap() < complete);
}

#[test]
fn cli_persistence_status_requires_files_instead_of_directories() {
    let repo = TestRepo::new("index-directories");
    let storage = repo.path().join(".codeexplorer");
    fs::create_dir_all(storage.join("meta.json")).unwrap();
    fs::create_dir_all(storage.join("graph.bin")).unwrap();
    assert!(!code_explorer_core::storage::repo_manager::has_index(
        repo.path()
    ));
    fs::remove_dir_all(storage.join("meta.json")).unwrap();
    fs::write(storage.join("meta.json"), "{}").unwrap();
    assert!(!code_explorer_core::storage::repo_manager::has_index(
        repo.path()
    ));
    let output = code_explorer()
        .arg("status")
        .current_dir(repo.path())
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .output()
        .unwrap();
    assert_success(&output, "status for directory instead of graph");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Status: NOT INDEXED"));
}

#[test]
fn cli_persistence_failed_reindex_preserves_the_previous_commit() {
    let repo = TestRepo::new("failed-reindex");
    let source = repo.path().join("src/lib.rs");
    fs::write(&source, "pub fn old_fn() {}\n").unwrap();
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["-c", "commit.gpgsign=false", "commit", "-qm", "base"]);
    let args = ["analyze", repo.path().to_str().unwrap(), "--force"];
    assert_success(&repo.explorer(&args), "initial analyze");
    let storage = repo.path().join(".codeexplorer");
    let previous = code_explorer_core::storage::repo_manager::load_meta(&storage)
        .unwrap()
        .unwrap();
    fs::write(&source, "pub fn new_fn() {}\n").unwrap();
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["-c", "commit.gpgsign=false", "commit", "-qm", "change"]);
    let registry = repo.explorer_home.join(".codeexplorer/registry.json");
    fs::remove_file(&registry).unwrap();
    fs::create_dir(&registry).unwrap();
    let failed = repo.explorer(&args);
    assert!(!failed.status.success());
    let after = code_explorer_core::storage::repo_manager::load_meta(&storage)
        .unwrap()
        .unwrap();
    assert_eq!(
        after.last_commit, previous.last_commit,
        "a failed reindex must not publish the new commit before graph persistence"
    );
}

#[test]
fn argon_analyze_refreshes_changed_sources_without_force() {
    let repo = TestRepo::new("argon-refresh");
    let source = repo.path().join("src/lib.rs");
    fs::write(&source, "pub fn first_version() {}\n").unwrap();
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["-c", "commit.gpgsign=false", "commit", "-qm", "base"]);
    let path = repo.path().to_str().unwrap();
    let analyze = || {
        assert_success(
            &repo.explorer(&["analyze", path, "--skip-git"]),
            "analyze without force",
        )
    };
    let indexed = |name: &str| {
        code_explorer_db::snapshot::load_snapshot(&repo.path().join(".codeexplorer/graph.bin"))
            .unwrap()
            .iter_nodes()
            .any(|n| n.properties.name == name)
    };
    analyze();
    fs::write(&source, "pub fn committed_version() {}\n").unwrap();
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["-c", "commit.gpgsign=false", "commit", "-qm", "new version"]);
    analyze();
    assert!(
        indexed("committed_version"),
        "a new HEAD must refresh the snapshot"
    );
    assert!(!indexed("first_version"));
    fs::write(&source, "pub fn dirty_version() {}\n").unwrap();
    analyze();
    assert!(
        indexed("dirty_version"),
        "a tracked local edit must refresh the snapshot"
    );
    assert!(!indexed("committed_version"));
    fs::remove_file(repo.path().join(".codeexplorer/graph.bin")).unwrap();
    analyze();
    assert!(
        indexed("dirty_version"),
        "a missing snapshot must be repaired"
    );
}

#[test]
fn argon_status_json_and_doctor_report_tracked_local_edits() {
    let repo = TestRepo::new("argon-status");
    let source = repo.path().join("src/lib.rs");
    fs::write(&source, "pub fn version() {}\n").unwrap();
    fs::write(
        repo.path().join(".git/info/exclude"),
        ".codeexplorer/\nexplorer-home/\n",
    )
    .unwrap();
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["-c", "commit.gpgsign=false", "commit", "-qm", "base"]);
    let path = repo.path().to_str().unwrap();
    assert_success(
        &repo.explorer(&["analyze", path, "--skip-git"]),
        "initial analyze",
    );
    let status = || {
        let out = repo.explorer(&["status", path, "--json"]);
        assert_success(&out, "status PATH --json");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    assert_eq!(status()["up_to_date"], true);
    assert_eq!(status()["dirty_working_tree"], false);
    fs::write(&source, "pub fn edited_version() {}\n").unwrap();
    let dirty = status();
    assert_eq!(dirty["up_to_date"], false);
    assert_eq!(dirty["dirty_working_tree"], true);
    let doctor = repo.explorer(&["doctor", path, "--json"]);
    let doctor: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
    let freshness = doctor["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "freshness")
        .unwrap();
    assert_eq!(freshness["level"], "warn");
    assert!(freshness["summary"]
        .as_str()
        .unwrap()
        .contains("working tree"));
    fs::remove_file(&source).unwrap();
    assert_eq!(
        status()["dirty_working_tree"],
        true,
        "tracked deletions must be dirty"
    );
}

#[test]
fn argon_list_json_is_machine_readable() {
    let repo = TestRepo::new("argon-list");
    let out = repo.explorer(&["list", "--json"]);
    assert_success(&out, "list --json");
    assert!(serde_json::from_slice::<serde_json::Value>(&out.stdout)
        .unwrap()
        .is_array());
}

#[test]
fn argon_generated_sources_are_excluded_counted_and_explicitly_restored() {
    let repo = TestRepo::new("argon-generated");
    fs::write(
        repo.path().join("src/app.js"),
        "function own_application() {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/bundle.min.js"),
        "function bundled_library() {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/client.js"),
        "// @generated\nfunction generated_client() {}\n",
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("vendor")).unwrap();
    fs::write(
        repo.path().join("vendor/lib.js"),
        "function vendored_library() {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/compact.js"),
        format!(
            "function compact_output() {{ return \"{}\"; }}\n",
            "x".repeat(1100)
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("src/protocol.pb.go"),
        "package protocol\nfunc GeneratedProto() {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/Adapter.g.cs"),
        "public class GeneratedAdapter { public void GeneratedCall() {} }\n",
    )
    .unwrap();
    fs::write(
        repo.path().join(".git/info/exclude"),
        ".codeexplorer/\nexplorer-home/\n",
    )
    .unwrap();
    for name in [
        "src/app.js",
        "src/bundle.min.js",
        "src/client.js",
        "vendor/lib.js",
        "src/compact.js",
        "src/protocol.pb.go",
        "src/Adapter.g.cs",
    ] {
        repo.git(&["add", name]);
    }
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "source fixtures",
    ]);
    let path = repo.path().to_str().unwrap();
    let graph = || {
        code_explorer_db::snapshot::load_snapshot(&repo.path().join(".codeexplorer/graph.bin"))
            .unwrap()
    };
    assert_success(
        &repo.explorer(&["analyze", path, "--skip-git"]),
        "default analyze",
    );
    for name in ["generated_client", "GeneratedProto", "GeneratedCall"] {
        assert!(
            !graph().iter_nodes().any(|n| n.properties.name == name),
            "excluded symbol {name} entered the graph"
        );
    }
    assert!(graph()
        .iter_nodes()
        .any(|n| n.properties.name == "own_application"));
    let meta: serde_json::Value =
        serde_json::from_slice(&fs::read(repo.path().join(".codeexplorer/meta.json")).unwrap())
            .unwrap();
    for name in ["bundled_library", "vendored_library", "compact_output"] {
        assert!(
            graph().iter_nodes().any(|n| n.properties.name == name),
            "missing {name}"
        );
    }
    assert_eq!(meta["stats"]["excluded_sources"]["generated"], 3);
    fs::write(
        repo.path().join("src/client.js"),
        "// @generated\nfunction changed_generated_client() {}\n",
    )
    .unwrap();
    let mut watched = graph();
    code_explorer_ingest::incremental::incremental_update(
        repo.path(),
        &repo.path().join(".codeexplorer"),
        &mut watched,
    )
    .unwrap();
    assert!(
        !watched
            .iter_nodes()
            .any(|n| n.properties.name == "changed_generated_client"),
        "watch must not resurrect excluded symbols"
    );
    fs::write(
        repo.path().join("src/client.js"),
        "// @generated\nfunction generated_client() {}\n",
    )
    .unwrap();
    assert_success(
        &repo.explorer(&["analyze", path, "--skip-git", "--include-generated"]),
        "explicit source inclusion",
    );
    for name in [
        "bundled_library",
        "generated_client",
        "vendored_library",
        "compact_output",
        "GeneratedProto",
        "GeneratedCall",
    ] {
        assert!(
            graph().iter_nodes().any(|n| n.properties.name == name),
            "explicit inclusion lost {name}"
        );
    }
}

#[test]
fn argon_serve_default_http_boundary() {
    use std::net::TcpListener;
    use std::process::{Child, Stdio};
    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let repo = TestRepo::new("argon-serve");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let _server = Server(
        code_explorer()
            .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
            .env("CODE_EXPLORER_HOME", &repo.explorer_home)
            .env_remove("CODE_EXPLORER_HTTP_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(1))
        .build()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    for attempt in 0..100 {
        if client.get(format!("{base}/health")).send().is_ok() {
            break;
        }
        assert!(attempt < 99, "the local server did not start");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let result = client
        .post(format!("{base}/mcp"))
        .json(&serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .send()
        .unwrap();
    assert_eq!(result.status(), reqwest::StatusCode::UNAUTHORIZED);
    for path in ["/api/llm-config/models", "/api/llm-config/test"] {
        assert_eq!(
            client
                .post(format!("{base}{path}"))
                .json(&serde_json::json!({}))
                .send()
                .unwrap()
                .status(),
            reqwest::StatusCode::NOT_FOUND
        );
    }
}

#[test]
fn argon_document_exports_preserve_unmanaged_output_files() {
    let repo = TestRepo::new("argon-output-dir");
    fs::write(repo.path().join("src/lib.rs"), "pub fn handle() { validate(); }\nfn validate() { persist(); }\nfn persist() { finish(); }\nfn finish() {}\n").unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--skip-git"]), "analyze");
    let out = repo.path().join("deliverables");
    fs::create_dir_all(out.join("personal")).unwrap();
    fs::write(out.join("temoin.txt"), "KEEP-TEXT").unwrap();
    fs::write(out.join("rapport.pdf"), "KEEP-PDF").unwrap();
    fs::write(out.join("personal/notes.md"), "KEEP-NOTES").unwrap();
    fs::write(out.join("documentation.docx"), "PREVIOUS-DOCX").unwrap();
    let directory = out.to_str().unwrap();
    let preserved = || {
        assert_eq!(fs::read(out.join("temoin.txt")).unwrap(), b"KEEP-TEXT");
        assert_eq!(fs::read(out.join("rapport.pdf")).unwrap(), b"KEEP-PDF");
        assert_eq!(
            fs::read(out.join("personal/notes.md")).unwrap(),
            b"KEEP-NOTES"
        );
    };
    assert_success(
        &repo.explorer(&[
            "generate",
            "docs",
            "--path",
            path,
            "--output-dir",
            directory,
        ]),
        "generate docs",
    );
    preserved();
    assert_eq!(
        fs::read(out.join("documentation.docx")).unwrap(),
        b"PREVIOUS-DOCX"
    );
    let docx = code_explorer()
        .args([
            "generate",
            "docx",
            "--path",
            path,
            "--output-dir",
            directory,
        ])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .env("CODE_EXPLORER_MERMAID_PLACEHOLDER", "1")
        .output()
        .unwrap();
    assert_success(
        &docx,
        "generate docx (explicit placeholder for this filesystem regression)",
    );
    preserved();
    let word = fs::read(out.join("documentation.docx")).unwrap();
    assert!(word.starts_with(b"PK"));
    #[cfg(unix)]
    {
        // Renderer failure after regeneration must also preserve every existing file.
        let pdf = code_explorer()
            .args(["generate", "pdf", "--path", path, "--output-dir", directory])
            .env("CODE_EXPLORER_HOME", &repo.explorer_home)
            .env("PATH", "")
            .output()
            .unwrap();
        assert!(!pdf.status.success(), "Node is deliberately unavailable");
        assert!(String::from_utf8_lossy(&pdf.stderr).contains("Node.js not found"));
        preserved();
        assert_eq!(fs::read(out.join("documentation.docx")).unwrap(), word);
    }
}

#[test]
fn argon_architecture_docs_exclude_test_modules_and_entry_points() {
    let repo = TestRepo::new("argon-architecture");
    fs::write(repo.path().join("src/lib.rs"), "pub fn business_entry() { validate(); }\nfn validate() { persist(); }\nfn persist() { finish(); }\nfn finish() {}\n#[test]\nfn test_inline_entry() { validate(); }\n").unwrap();
    fs::create_dir_all(repo.path().join("tests/App.Tests")).unwrap();
    fs::write(repo.path().join("tests/App.Tests/FeatureTests.cs"), "public class FeatureTests { public void TestFlow() { Prepare(); } private void Prepare() { Finish(); } private void Finish() {} }\n").unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(
        &repo.explorer(&["analyze", path, "--skip-git"]),
        "analyze mixed production/test repository",
    );
    let graph =
        code_explorer_db::snapshot::load_snapshot(&repo.path().join(".codeexplorer/graph.bin"))
            .unwrap();
    assert!(graph
        .iter_nodes()
        .filter(|n| n.label == code_explorer_core::graph::NodeLabel::Community)
        .all(|n| !n.properties.name.contains("Tests")));
    assert_success(
        &repo.explorer(&["generate", "docs", "--path", path]),
        "generate architecture",
    );
    let architecture =
        fs::read_to_string(repo.path().join(".codeexplorer/docs/architecture.md")).unwrap();
    assert!(!architecture.contains("App.Tests"));
    assert!(!architecture.contains("test_inline_entry"));
}

#[test]
fn argon_docx_never_contacts_kroki_by_default() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    };
    let repo = TestRepo::new("argon-docx-network");
    fs::write(repo.path().join("src/lib.rs"), "pub fn handle() { validate(); }\nfn validate() { persist(); }\nfn persist() { finish(); }\nfn finish() {}\n").unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--skip-git"]), "analyze");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let attempts = Arc::new(AtomicUsize::new(0));
    let stopped = stop.clone();
    let count = attempts.clone();
    let worker = std::thread::spawn(move || {
        while !stopped.load(Ordering::Relaxed) {
            if let Ok((mut stream, _)) = listener.accept() {
                count.fetch_add(1, Ordering::Relaxed);
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(1)))
                    .unwrap();
                let _ = stream.read(&mut [0u8; 4096]);
                let _ = stream.write_all(
                    b"HTTP/1.1 502 Fixture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            } else {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    });
    // Exercise the real routing decision, then force the local renderer to
    // fail before loading Playwright or launching Chromium. This is a network
    // policy test; image rendering has its own explicitly ignored smoke test.
    let missing_runtime = repo.path().join("missing-export-runtime");
    let result = code_explorer()
        .args(["generate", "docx", "--path", path])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .env("CODE_EXPLORER_EXPORT_RUNTIME", &missing_runtime)
        .env_remove("CODE_EXPLORER_KROKI_URL")
        .env_remove("CODE_EXPLORER_MERMAID_PLACEHOLDER")
        .env_remove("https_proxy")
        .env_remove("http_proxy")
        .env_remove("all_proxy")
        .env_remove("no_proxy")
        .env("HTTPS_PROXY", &proxy)
        .env("HTTP_PROXY", &proxy)
        .env("ALL_PROXY", &proxy)
        .env("NO_PROXY", "")
        .output();
    let default_attempts = attempts.load(Ordering::Relaxed);
    let explicit = code_explorer()
        .args([
            "generate",
            "docx",
            "--path",
            path,
            "--kroki-url",
            &format!("{proxy}/mermaid/png"),
        ])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .env("CODE_EXPLORER_EXPORT_RUNTIME", &missing_runtime)
        .env_remove("CODE_EXPLORER_MERMAID_PLACEHOLDER")
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .output();
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap();
    let explicit_attempts = attempts.load(Ordering::Relaxed) - default_attempts;
    eprintln!("Kroki recorder: default={default_attempts}, explicit={explicit_attempts}");
    assert_eq!(
        default_attempts, 0,
        "a default export attempted outbound HTTP through the local recording proxy"
    );
    assert!(explicit_attempts > 0, "explicit endpoint must be contacted");
    // Both paths reach local rendering (the opt-in endpoint returns 502).
    // Validate the deliberate prerequisite failure, not an arbitrary error.
    // On hosts without Node, find_node fails before runtime validation.
    for (output, operation) in [
        (result.unwrap(), "DOCX without network opt-in"),
        (
            explicit.unwrap(),
            "explicit Kroki opt-in falls back to local rendering",
        ),
    ] {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{operation} must fail locally");
        assert!(
            stderr.contains("Runtime d'export incomplet") || stderr.contains("Node.js not found"),
            "{operation}: expected the deliberate local prerequisite failure: {stderr}"
        );
    }
}

#[test]
fn docx_kroki_failure_warns_before_local_render_error() {
    use std::net::TcpListener;

    let repo = TestRepo::new("docx-kroki-warning");
    fs::write(repo.path().join("src/lib.rs"), "pub fn run() {}\n").unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--skip-git"]), "analyze");

    let docs = repo.path().join(".codeexplorer/docs");
    fs::create_dir_all(&docs).unwrap();
    fs::write(
        docs.join("overview.md"),
        "# Fixture\n\n```mermaid\nflowchart LR\n A --> B\n```\n",
    )
    .unwrap();

    // Reserve an ephemeral loopback port, then close it to force a Kroki error.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/mermaid/png", listener.local_addr().unwrap());
    drop(listener);
    let output = code_explorer()
        .args(["generate", "docx", "--path", path, "--kroki-url", &endpoint])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .env_remove("CODE_EXPLORER_MERMAID_PLACEHOLDER")
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        // The fallback must still propagate a local renderer failure. No browser
        // installation or sandbox opt-out is needed to exercise this path.
        .env(
            "CODE_EXPLORER_CHROMIUM_EXECUTABLE",
            repo.path().join("missing-chromium"),
        )
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "local renderer failure must propagate"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let warning = stderr
        .find("Warning: Kroki rendering failed; trying local Mermaid rendering.")
        .unwrap_or_else(|| panic!("missing fallback warning: {stderr}"));
    let local = stderr
        .find("Rendering ")
        .expect("local rendering must be attempted");
    assert!(
        warning < local,
        "warning must precede the local fallback: {stderr}"
    );
    if stderr.contains("Cannot find module 'playwright'") {
        assert_missing_render_prerequisite(&output, "Playwright absent.");
    } else {
        assert!(
            stderr.contains("missing-chromium"),
            "local error must be retained: {stderr}"
        );
    }
}

#[cfg(unix)]
#[test]
fn argon_pdf_private_files_and_failure_cleanup() {
    let repo = TestRepo::new("argon-pdf-private");
    let input = repo.path().join("input.md");
    fs::write(
        &input,
        "# Local report\n\nNo remote content.\n\n```mermaid\nflowchart LR\n A --> B\n```\n",
    )
    .unwrap();
    let temp = repo.path().join("renderer-temp");
    fs::create_dir(&temp).unwrap();
    let modules = repo.path().join("stub-modules");
    fs::create_dir_all(modules.join("playwright")).unwrap();
    let bin = repo.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let npm = bin.join("npm");
    fs::write(
        &npm,
        format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", modules.display()),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&npm, fs::Permissions::from_mode(0o700)).unwrap();
    let mut search = vec![bin];
    search.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let fixture_path = std::env::join_paths(search).unwrap();
    let probe = repo.path().join("probe.json");
    fs::write(
        modules.join("playwright/index.js"),
        r#"
const fs = require('fs');
exports.chromium = { launch: async options => {
  fs.writeFileSync(process.env.ARGON_PDF_PROBE, JSON.stringify({ options,
    htmlMode: fs.statSync(process.argv[2]).mode & 511,
    scriptMode: fs.statSync(process.argv[1]).mode & 511,
    html: fs.readFileSync(process.argv[2], 'utf8') }));
  throw new Error('fixture-renderer-stopped');
}};
"#,
    )
    .unwrap();
    let mermaid = repo.path().join("mermaid.min.js");
    fs::write(&mermaid, "window.mermaid = { fixture: true };\n").unwrap();
    let run = |missing_node| {
        let mut cmd = code_explorer();
        cmd.args(["generate", "pdf", "--input", input.to_str().unwrap()])
            .env("TMPDIR", &temp)
            .env("NODE_PATH", &modules)
            .env("PATH", &fixture_path)
            .env("ARGON_PDF_PROBE", &probe)
            .env("CODE_EXPLORER_MERMAID_JS", &mermaid)
            .env_remove("CODE_EXPLORER_PDF_NO_SANDBOX")
            .env_remove("CODE_EXPLORER_CHROMIUM_NO_SANDBOX");
        if missing_node {
            cmd.env("PATH", "");
        }
        cmd.output().unwrap()
    };
    let output = run(false);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("fixture-renderer-stopped"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let observed: serde_json::Value = serde_json::from_slice(&fs::read(&probe).unwrap()).unwrap();
    assert_eq!(observed["htmlMode"], 0o600);
    assert_eq!(observed["scriptMode"], 0o600);
    assert_eq!(observed["options"]["chromiumSandbox"], true);
    assert_eq!(
        observed["options"]["args"],
        serde_json::json!(["--host-resolver-rules=MAP * ~NOTFOUND"])
    );
    let html = observed["html"].as_str().unwrap();
    assert!(!html.contains("https://cdn.jsdelivr.net/"));
    assert!(html.contains("window.mermaid = { fixture: true }"));
    assert_eq!(
        fs::read_dir(&temp).unwrap().count(),
        0,
        "failure must remove all private temp files"
    );
    let missing = run(true);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("Node.js not found"));
    assert_eq!(
        fs::read_dir(&temp).unwrap().count(),
        0,
        "early Node discovery failure must also clean temporary directories"
    );
}

#[cfg(unix)]
#[test]
fn argon_generate_all_reaches_pdf_and_reports_renderer_failure() {
    let repo = TestRepo::new("argon-all-pdf");
    fs::write(repo.path().join("src/lib.rs"), "pub fn handle() { validate(); }\nfn validate() { persist(); }\nfn persist() { finish(); }\nfn finish() {}\n").unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--skip-git"]), "analyze");
    let out = repo.path().join("deliverables");
    let mermaid = repo.path().join("mermaid.min.js");
    fs::write(&mermaid, "window.mermaid = {};\n").unwrap();
    let output = code_explorer()
        .args([
            "generate",
            "all",
            "--path",
            path,
            "--output-dir",
            out.to_str().unwrap(),
        ])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .env("CODE_EXPLORER_MERMAID_JS", mermaid)
        .env_remove("CODE_EXPLORER_KROKI_URL")
        .env("CODE_EXPLORER_MERMAID_PLACEHOLDER", "1")
        .env("PATH", "")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "all must invoke PDF and propagate the deliberately missing renderer"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("Node.js not found"));
    for name in [
        "overview.md",
        "index.html",
        "documentation.docx",
        "_index.json",
    ] {
        assert!(out.join(name).is_file(), "previous stage missing: {name}");
    }
    assert!(
        out.join("obsidian_vault").is_dir(),
        "Obsidian must be emitted before the PDF stage"
    );
}

#[test]
#[ignore = "requires Node.js, Playwright and a usable Chromium sandbox; see docs/testing.md"]
fn reprise_docx_contains_rendered_mermaid_images() {
    let repo = TestRepo::new("reprise-render");
    fs::write(repo.path().join("src/lib.rs"), "pub fn handle() { validate(); }\nfn validate() { persist(); }\nfn persist() { finish(); }\nfn finish() {}\n").unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--skip-git"]), "analyze");
    let started = std::time::Instant::now();
    let output = code_explorer()
        .args(["generate", "docx", "--path", path])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .env_remove("CODE_EXPLORER_MERMAID_PLACEHOLDER")
        .env_remove("CODE_EXPLORER_KROKI_URL")
        .output()
        .unwrap();
    assert_success(&output, "render DOCX locally");
    let mut zip = zip::ZipArchive::new(
        fs::File::open(repo.path().join(".codeexplorer/docs/documentation.docx")).unwrap(),
    )
    .unwrap();
    let images: Vec<_> = (0..zip.len())
        .filter_map(|i| {
            let mut file = zip.by_index(i).unwrap();
            if !file
                .name()
                .expect("valid ZIP entry name")
                .starts_with("word/media/image")
            {
                return None;
            }
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut bytes).unwrap();
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            Some(bytes.len())
        })
        .collect();
    assert!(
        !images.is_empty(),
        "DOCX must contain rendered PNGs, not the Mermaid placeholder; {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        started.elapsed().as_secs_f64() < 15.0,
        "local export exceeded 15 seconds"
    );
}

#[test]
#[ignore = "requires Node.js, Playwright and a usable Chromium sandbox; see docs/testing.md"]
fn reprise_pdf_renders_embedded_mermaid() {
    let repo = TestRepo::new("reprise-pdf");
    let input = repo.path().join("local.md");
    fs::write(
        &input,
        "# Local graph\n\n```mermaid\nflowchart LR\n  Observe --> Act --> Verify\n```\n",
    )
    .unwrap();
    let start = std::time::Instant::now();
    let output = code_explorer()
        .args(["generate", "pdf", "--input", input.to_str().unwrap()])
        .env_remove("CODE_EXPLORER_MERMAID_JS")
        .output()
        .unwrap();
    assert_success(&output, "PDF with embedded Mermaid");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("Mermaid: 1/1 diagrams rendered"), "{text}");
    let pdf = fs::read(input.with_extension("pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(start.elapsed().as_secs_f64() < 15.0);
}

#[test]
fn reprise_document_language_is_explicit_and_consistent() {
    let repo = TestRepo::new("reprise-language");
    fs::write(
        repo.path().join("src/lib.rs"),
        "pub fn entry() { save(); }\nfn save() {}\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--skip-git"]), "analyze");
    for (lang, title, absent) in [
        ("en", "Overview", "Vue d'ensemble"),
        ("fr", "Vue d'ensemble", "Overview"),
    ] {
        let output = repo.path().join(lang);
        assert_success(
            &repo.explorer(&[
                "generate",
                "docs",
                "--path",
                path,
                "--lang",
                lang,
                "--output-dir",
                output.to_str().unwrap(),
            ]),
            "generate with explicit document language",
        );
        let index = fs::read_to_string(output.join("_index.json")).unwrap();
        let page = fs::read_to_string(output.join("overview.md")).unwrap();
        assert!(index.contains(title), "{index}");
        assert!(page.contains(title), "{page}");
        assert!(!page.contains(absent), "mixed language: {page}");
    }
}

#[test]
#[ignore = "requires Chromium rendering and pdfinfo; see docs/testing.md"]
fn reprise_pdf_bounds_tall_diagrams_to_one_printable_page() {
    let repo = TestRepo::new("reprise-tall-diagram");
    let input = repo.path().join("tall.md");
    let mut source = "# Tall graph\n\n```mermaid\nflowchart TD\n".to_string();
    for i in 0..60 {
        source.push_str(&format!("N{i}[Step {i}] --> N{}[Step {}]\n", i + 1, i + 1));
    }
    source.push_str("```\n\nEND OF REPORT\n");
    fs::write(&input, source).unwrap();
    let output = code_explorer()
        .args(["generate", "pdf", "--input", input.to_str().unwrap()])
        .output()
        .unwrap();
    assert_success(&output, "tall Mermaid PDF");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Mermaid: 1/1"));
    let info = Command::new("pdfinfo")
        .arg(input.with_extension("pdf"))
        .output()
        .unwrap();
    assert_success(&info, "pdfinfo");
    let text = String::from_utf8_lossy(&info.stdout);
    let pages: usize = text
        .lines()
        .find_map(|line| line.strip_prefix("Pages:"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        pages <= 4,
        "a single diagram was split across pages: {pages} pages"
    );
}

#[test]
fn reprise_utf16_sources_are_indexed_without_losing_symbols() {
    let repo = TestRepo::new("reprise-legacy-encoding");
    let code = "pub fn legacy_entry() { legacy_save(); }\nfn legacy_save() {}\n";
    let mut bytes = vec![0xff, 0xfe];
    for unit in code.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(repo.path().join("src/lib.rs"), bytes).unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap(), "--skip-git"]),
        "legacy source analysis",
    );
    let graph =
        code_explorer_db::snapshot::load_snapshot(&repo.path().join(".codeexplorer/graph.bin"))
            .unwrap();
    assert!(
        graph
            .iter_nodes()
            .any(|n| n.properties.name == "legacy_entry"),
        "UTF-16 source disappeared from the index"
    );
}

#[test]
fn reprise_status_text_matches_json_for_dirty_and_committed_changes() {
    let repo = TestRepo::new("reprise-status-consistency");
    let source = repo.path().join("src/lib.rs");
    fs::write(&source, "pub fn first() {}\n").unwrap();
    fs::write(
        repo.path().join(".git/info/exclude"),
        ".codeexplorer/\nexplorer-home/\n",
    )
    .unwrap();
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["-c", "commit.gpgsign=false", "commit", "-qm", "base"]);
    let path = repo.path().to_str().unwrap();
    assert_success(
        &repo.explorer(&["analyze", path, "--skip-git"]),
        "index baseline",
    );
    let check = |expected: &str, dirty: bool| {
        let plain = repo.explorer(&["status", path]);
        assert_success(&plain, "status text");
        let json = repo.explorer(&["status", path, "--json"]);
        assert_success(&json, "status json");
        let json: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!(json["status"], expected);
        assert_eq!(json["dirty_working_tree"], dirty);
        assert!(
            String::from_utf8_lossy(&plain.stdout)
                .lines()
                .any(|line| line.trim() == format!("Status: {expected}")),
            "{}",
            String::from_utf8_lossy(&plain.stdout)
        );
    };
    check("INDEXED", false);
    fs::write(&source, "pub fn second() {}\n").unwrap();
    check("STALE", true);
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "revision suivante",
    ]);
    check("STALE", false);
    assert_success(
        &repo.explorer(&["analyze", path, "--skip-git"]),
        "refresh index",
    );
    check("INDEXED", false);
}

#[test]
fn reprise_status_non_git_uses_source_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("app.py");
    fs::write(&source, "def first():\n    pass\n").unwrap();
    let run = |args: &[&str]| {
        code_explorer()
            .args(args)
            .env("CODE_EXPLORER_HOME", dir.path().join("explorer-home"))
            .env("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap())
            .output()
            .unwrap()
    };
    let path = dir.path().to_str().unwrap();
    let analyze = || assert_success(&run(&["analyze", path, "--skip-git"]), "analyze non-git");
    let check = |expected: &str| {
        let plain = run(&["status", path]);
        assert_success(&plain, "status non-git text");
        let json = run(&["status", path, "--json"]);
        assert_success(&json, "status non-git json");
        let json: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        assert!(json["current_commit"].is_null(), "{json}");
        assert_eq!(json["status"], expected, "{json}");
        assert_eq!(json["up_to_date"], expected == "INDEXED");
        assert!(String::from_utf8_lossy(&plain.stdout)
            .lines()
            .any(|line| line.trim() == format!("Status: {expected}")));
    };
    analyze();
    check("INDEXED");
    fs::write(&source, "def edited():\n    pass\n").unwrap();
    check("STALE");
    analyze();
    check("INDEXED");
    let extra = dir.path().join("extra.py");
    fs::write(&extra, "EXTRA = 1\n").unwrap();
    check("STALE");
    analyze();
    fs::remove_file(&extra).unwrap();
    check("STALE");
    analyze();
    check("INDEXED");
    let storage = code_explorer_core::storage::repo_manager::get_storage_path(dir.path());
    fs::remove_file(code_explorer_ingest::manifest::manifest_path(&storage)).unwrap();
    check("STALE");
}

#[test]
fn prelaunch_class_context_does_not_misdiagnose_fresh_index_as_legacy() {
    let repo = TestRepo::new("prelaunch-class-provenance");
    fs::write(
        repo.path().join("src/model.py"),
        "class Scaffold:\n    pass\n\nclass App(Scaffold):\n    pass\n",
    )
    .unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap(), "--skip-git"]),
        "analyze class",
    );
    let output = repo.explorer(&[
        "context",
        "Scaffold",
        "--repo",
        repo.path().to_str().unwrap(),
    ]);
    assert_success(&output, "context class");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("legacy"), "{stdout}");
    assert!(stdout.contains("liveness is not assessed for this symbol kind"));
    assert!(stdout.contains("App"));
}

#[test]
fn mcp_install_manages_both_instruction_files_without_losing_user_guidance() {
    let repo = TestRepo::new("mcp-instructions");
    fs::write(
        repo.path().join("CLAUDE.md"),
        "# Claude\nConsigne locale.\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("AGENTS.md"),
        "# Agents\n<!-- code-explorer:start -->\nAncienne consigne CE.\n<!-- code-explorer:end -->\nFin locale.\n",
    )
    .unwrap();
    let install = || {
        let output = code_explorer()
            .args(["mcp-install", "--client", "claude", "--scope", "project"])
            .current_dir(repo.path())
            .env("CODE_EXPLORER_HOME", &repo.explorer_home)
            .output()
            .unwrap();
        assert_success(&output, "mcp-install project instructions");
    };
    install();
    let claude = fs::read_to_string(repo.path().join("CLAUDE.md")).unwrap();
    let agents = fs::read_to_string(repo.path().join("AGENTS.md")).unwrap();
    assert!(claude.starts_with("# Claude\nConsigne locale.\n"));
    assert!(agents.starts_with("# Agents\n"));
    assert!(agents.ends_with("\nFin locale.\n"));
    assert!(!agents.contains("Ancienne consigne CE."));
    let section = |text: &str| {
        let start = text.find("<!-- code-explorer:start -->").unwrap();
        let end = text.find("<!-- code-explorer:end -->").unwrap();
        text[start..end].to_string()
    };
    assert_eq!(section(&claude), section(&agents));
    for text in [&claude, &agents] {
        assert_eq!(text.matches("<!-- code-explorer:start -->").count(), 1);
        for instruction in ["query", "context", "impact", "Verify", "tests and examples"] {
            assert!(text.contains(instruction), "missing {instruction}: {text}");
        }
    }
    install();
    assert_eq!(
        claude,
        fs::read_to_string(repo.path().join("CLAUDE.md")).unwrap()
    );
    assert_eq!(
        agents,
        fs::read_to_string(repo.path().join("AGENTS.md")).unwrap()
    );
}

#[test]
fn regression_exclude_tests_cli_filters_paths_and_inline_symbols() {
    use code_explorer_core::graph::{
        GraphNode, GraphRelationship, KnowledgeGraph, NodeLabel, NodeProperties, RelationshipType,
    };
    let repo = TestRepo::new("exclude-tests");
    let mut graph = KnowledgeGraph::new();
    for (id, path, inline) in [
        ("process_order", "src/lib.rs", false),
        ("prod_entry", "src/lib.rs", false),
        ("inline_test", "src/lib.rs", true),
        ("nested_helper", "src/lib.rs", true),
        ("external_test", "tests/service_test.rs", false),
        ("two_hop_test", "src/lib.rs", true),
    ] {
        graph.add_node(GraphNode {
            id: id.into(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: id.into(),
                file_path: path.into(),
                is_test: inline.then_some(true),
                ..Default::default()
            },
        });
    }
    for (i, source, target) in [
        ("a", "prod_entry", "process_order"),
        ("b", "inline_test", "process_order"),
        ("c", "nested_helper", "process_order"),
        ("d", "external_test", "process_order"),
        ("e", "two_hop_test", "prod_entry"),
    ] {
        graph.add_relationship(GraphRelationship {
            id: i.into(),
            source_id: source.into(),
            target_id: target.into(),
            rel_type: RelationshipType::Calls,
            confidence: 1.0,
            reason: "fixture".into(),
            step: None,
        });
    }
    code_explorer_db::snapshot::save_snapshot(&graph, &repo.path().join(".codeexplorer/graph.bin"))
        .unwrap();
    let path = repo.path().to_str().unwrap();
    for tool in ["context", "impact"] {
        let mut args = vec![tool, "process_order", "--repo", path];
        let plain = repo.explorer(&args);
        assert_success(&plain, tool);
        let text = String::from_utf8_lossy(&plain.stdout);
        for name in [
            "prod_entry",
            "inline_test",
            "external_test",
            "nested_helper",
        ] {
            assert!(text.contains(name), "{text}");
        }
        if let Ok(binary) = std::env::var("CE_BASELINE_BINARY") {
            let base = Command::new(binary)
                .args(&args)
                .env("CODE_EXPLORER_HOME", &repo.explorer_home)
                .output()
                .unwrap();
            assert_success(&base, "baseline default output");
            assert_eq!(plain.stdout, base.stdout, "{tool}: default bytes changed");
        }
        args.push("--exclude-tests");
        let filtered = repo.explorer(&args);
        assert_success(&filtered, "exclude-tests");
        let text = String::from_utf8_lossy(&filtered.stdout);
        assert!(text.contains("prod_entry"), "{text}");
        for name in [
            "inline_test",
            "external_test",
            "nested_helper",
            "two_hop_test",
            "service_test.rs",
        ] {
            assert!(!text.contains(name), "{tool} leaked {name}: {text}");
        }
        let excluded = repo.explorer(&[tool, "inline_test", "--repo", path, "--exclude-tests"]);
        assert!(
            !excluded.status.success(),
            "excluded target must report no result"
        );
        assert!(String::from_utf8_lossy(&excluded.stderr).contains("not found"));
    }
}

#[test]
fn regression_impact_cli_depth_and_owner_opt_in() {
    let repo = TestRepo::new("impact-depth");
    fs::write(repo.path().join("src/app.ts"), "class Owner { run() {} }\nfunction direct(o: Owner) { o.run(); }\nfunction consumer() { return new Owner(); }\nfunction caller() { direct(null); }\nfunction outer() { caller(); }\n").unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(
        &repo.explorer(&["analyze", path, "--skip-git"]),
        "analyze owners",
    );
    let output = repo.explorer(&[
        "impact",
        "Owner.run",
        "--repo",
        path,
        "--direction",
        "upstream",
        "--depth",
        "2",
    ]);
    assert_success(&output, "impact depth");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("direct"), "{text}");
    assert!(text.contains("caller"), "{text}");
    assert!(!text.contains("outer"), "{text}");
    assert!(!text.contains("consumer"), "{text}");
    let expanded = repo.explorer(&[
        "impact",
        "Owner.run",
        "--repo",
        path,
        "--direction",
        "upstream",
        "--depth",
        "2",
        "--expand-owners",
    ]);
    assert_success(&expanded, "explicit owner expansion");
    assert!(String::from_utf8_lossy(&expanded.stdout).contains("consumer"));
    for depth in ["0", "11"] {
        assert!(!repo
            .explorer(&["impact", "Owner.run", "--repo", path, "--depth", depth])
            .status
            .success());
    }
}

#[test]
fn missing_snapshot_explains_how_to_target_an_indexed_child() {
    let repo = TestRepo::new("parent-guidance");
    let output = code_explorer()
        .current_dir(repo.path())
        .args(["query", "example"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--repo") && stderr.contains("cd"),
        "{stderr}"
    );
}

#[test]
fn query_prioritizes_application_symbols_but_keeps_vendored_symbols() {
    let repo = TestRepo::new("query-third-party");
    fs::create_dir_all(repo.path().join("vendor")).unwrap();
    fs::create_dir_all(repo.path().join("node_modules/pkg")).unwrap();
    fs::write(repo.path().join("src/game.js"), "function toggleAutopilot() {}\nfunction bindTouchButton() {}\nfunction showFinishScreen() {}\n").unwrap();
    fs::write(
        repo.path().join("vendor/library.js"),
        "function finish() {}\nfunction controls() {}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("node_modules/pkg/library.js"),
        "function finishVendor() {}\n",
    )
    .unwrap();
    let indexed = repo.explorer(&["analyze", repo.path().to_str().unwrap()]);
    assert_success(&indexed, "analyze");
    let query = "autopilot touch controls finish race";
    let output = repo.explorer(&[
        "query",
        query,
        "--repo",
        repo.path().to_str().unwrap(),
        "--limit",
        "3",
    ]);
    assert_success(&output, "query");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for name in ["toggleAutopilot", "bindTouchButton", "showFinishScreen"] {
        assert!(stdout.contains(name), "{stdout}");
    }
    assert!(
        stdout.contains("3 résultats tiers masqués au-delà de cette page"),
        "{stdout}"
    );
    let vendor = repo.explorer(&[
        "query",
        "finishVendor",
        "--repo",
        repo.path().to_str().unwrap(),
        "--include-third-party",
    ]);
    assert_success(&vendor, "query vendor");
    assert!(String::from_utf8_lossy(&vendor.stdout).contains("finishVendor"));
}

#[test]
fn query_pasted_exact_name_precedes_project_partials() {
    let repo = TestRepo::new("query-pasted-exact");
    fs::create_dir_all(repo.path().join("node_modules/pkg")).unwrap();
    fs::write(repo.path().join("src/app.js"), "function HTTPServer() {}\n").unwrap();
    fs::write(
        repo.path().join("node_modules/pkg/index.js"),
        "function server() {}\n",
    )
    .unwrap();
    let indexed = repo.explorer(&["analyze", repo.path().to_str().unwrap()]);
    assert_success(&indexed, "analyze");
    for query in ["server;", "\"server\"", "SERVER()"] {
        let output = repo.explorer(&["query", query, "--repo", repo.path().to_str().unwrap()]);
        assert_success(&output, "query");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let exact = stdout.find("node_modules/pkg/index.js").expect(&stdout);
        let partial = stdout.find("src/app.js").expect(&stdout);
        assert!(exact < partial, "{query}: {stdout}");
    }
}

#[test]
fn context_shows_signatures_and_optional_bounded_source() {
    let repo = TestRepo::new("context-source");
    let fixtures = [
        (
            "src/lib.rs",
            "total_rs",
            "fn total_rs(value: i32) -> i32",
            "fn total_rs(value: i32) -> i32 { value + 1 }\n".to_owned(),
        ),
        (
            "src/app.ts",
            "total_ts",
            "export const total_ts = (value: number): number =>",
            "export const total_ts = (value: number): number => value + 1; const other = 2;\n"
                .to_owned(),
        ),
        (
            "src/component.tsx",
            "total_component_ts",
            "export const total_component_ts = memo(forwardRef((value: number): number =>",
            "export const total_component_ts = memo(forwardRef((value: number): number => value + 1));\n".to_owned(),
        ),
        (
            "src/app.py",
            "total_py",
            "def total_py(value: int) -> int:",
            format!(
                "def total_py(value: int) -> int:\n{}    return value + 1\n",
                "    # retained line\n".repeat(125)
            ),
        ),
    ];
    for (path, _, _, source) in &fixtures {
        fs::write(repo.path().join(path), source).unwrap();
    }
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--skip-git"]), "analyze");

    for (_, name, signature, _) in fixtures {
        let output = repo.explorer(&["context", name, "--repo", path]);
        assert_success(&output, "context");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.contains(&format!("Signature: {signature}\n")),
            "{text}"
        );
        assert!(
            !text.contains("value + 1") && !text.contains("retained line"),
            "{text}"
        );

        let output = repo.explorer(&["context", name, "--repo", path, "--with-source"]);
        assert_success(&output, "context --with-source");
        let text = String::from_utf8(output.stdout).unwrap();
        if name == "total_py" {
            let source = text.split_once("Source (truncated):\n").unwrap().1;
            let source = source.split_once("\n\nUsage:").unwrap().0;
            assert_eq!(source.lines().count(), 120);
            assert!(!source.contains("return value"));
        } else {
            assert!(
                text.contains("Source:\n") && text.contains("value + 1"),
                "{text}"
            );
            assert!(!text.contains("const other"), "{text}");
        }
    }
}

#[test]
fn context_shows_react_memo_with_comparator() {
    let repo = TestRepo::new("context-memo-comparator");
    let declaration = "export const MemoCompare = React.memo(Inner, areEqual)";
    fs::write(
        repo.path().join("src/component.tsx"),
        format!("function Inner() {{ return null; }}\nfunction areEqual() {{ return true; }}\n{declaration};\n"),
    ).unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--skip-git"]), "analyze");
    let output = repo.explorer(&["context", "MemoCompare", "--repo", path, "--with-source"]);
    assert_success(&output, "context --with-source");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains(&format!("Signature: {declaration}\n")),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("Source:\n{declaration}\n")),
        "{stdout}"
    );
}

#[cfg(unix)]
#[test]
fn context_with_closed_stdout_exits_silently() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::Stdio;
    let repo = TestRepo::new("closed-context");
    fs::write(repo.path().join("src/main.rs"), "fn Commands() {}\n").unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap()]),
        "analyze",
    );
    let (reader, writer) = UnixStream::pair().unwrap();
    drop(reader);
    let writer: OwnedFd = writer.into();
    let output = code_explorer()
        .args([
            "context",
            "Commands",
            "--repo",
            repo.path().to_str().unwrap(),
        ])
        .env("CODE_EXPLORER_HOME", &repo.explorer_home)
        .stdout(Stdio::from(writer))
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn query_callers_falls_back_for_non_callable_symbols() {
    let repo = TestRepo::new("callers-fallback");
    fs::write(
        repo.path().join("src/lib.rs"),
        "mod pagination_tests { fn paging() {} }\n",
    )
    .unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap()]),
        "analyze",
    );
    let output = repo.explorer(&[
        "query",
        "pagination_tests callers",
        "--repo",
        repo.path().to_str().unwrap(),
    ]);
    assert_success(&output, "query");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // The header echoes the query, so only a result location proves the fallback.
    assert!(stdout.contains("src/lib.rs"), "{stdout}");
    assert!(!stdout.contains("Callers of pagination_tests:"), "{stdout}");
}

#[test]
fn query_lists_indexed_callers_of_a_function() {
    let repo = TestRepo::new("callers-listed");
    fs::write(
        repo.path().join("src/app.js"),
        "function helper() {}\nfunction alpha() { helper(); }\nfunction beta() { helper(); }\n",
    )
    .unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap()]),
        "analyze",
    );
    for query in [
        "who calls helper",
        "helper callers",
        "callers of helper?",
        "qui appelle helper",
    ] {
        let output = repo.explorer(&["query", query, "--repo", repo.path().to_str().unwrap()]);
        assert_success(&output, "query");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("Callers of helper:"), "{query}: {stdout}");
        assert!(stdout.contains("alpha src/app.js:2"), "{query}: {stdout}");
        assert!(stdout.contains("beta src/app.js:3"), "{query}: {stdout}");
        assert!(!stdout.contains("src/app.js:1"), "{query}: {stdout}");
    }
}

/// Offset paging of comments and callers must not print a fictitious page
/// number, and an offset past the end must say so instead of an empty list.
#[test]
fn offset_pages_of_comments_and_callers_end_explicitly() {
    let repo = TestRepo::new("offset-comments-callers");
    fs::write(
        repo.path().join("src/app.js"),
        "function helper() {}\nfunction alpha() { helper(); }\nfunction beta() { helper(); }\n\
         // TODO first\n// TODO second\n// TODO third\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let run = |args: &[&str]| {
        let mut all = vec!["query"];
        all.extend_from_slice(args);
        all.extend_from_slice(&["--repo", path, "--compact"]);
        let output = repo.explorer(&all);
        assert_success(&output, "query");
        String::from_utf8(output.stdout).unwrap()
    };
    // Pages after the first carry the list id announced by the first one.
    let list_id = |query: &str| {
        run(&[query, "--limit", "1", "--offset", "0"])
            .split(" --list-id ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .map(str::to_owned)
            .unwrap()
    };
    let todo_id = list_id("TODO");
    let callers_id = list_id("callers of helper");

    let middle = run(&[
        "TODO",
        "--limit",
        "1",
        "--offset",
        "1",
        "--list-id",
        &todo_id,
    ]);
    assert!(middle.contains("[TODO] second"), "{middle}");
    assert!(!middle.contains("page 1"), "{middle}");
    assert!(middle.contains("page suivante : --offset 2"), "{middle}");
    let past = run(&[
        "TODO",
        "--limit",
        "1",
        "--offset",
        "10",
        "--list-id",
        &todo_id,
    ]);
    assert!(
        past.contains("No results for 'TODO' at offset 10."),
        "{past}"
    );
    assert!(!past.contains("page 1"), "{past}");

    let callers = run(&[
        "callers of helper",
        "--limit",
        "1",
        "--offset",
        "1",
        "--list-id",
        &callers_id,
    ]);
    assert!(callers.contains("beta"), "{callers}");
    let past = run(&[
        "callers of helper",
        "--limit",
        "1",
        "--offset",
        "5",
        "--list-id",
        &callers_id,
    ]);
    assert!(
        past.contains("No results for 'callers of helper' at offset 5."),
        "{past}"
    );
    assert!(!past.contains("Callers of helper:"), "{past}");
}

/// Live source lines feed the offset list. When a source changes between two
/// pages with the index unchanged, the announced continuation must not repeat
/// or skip a result silently: the list fingerprint makes the next page refuse
/// and ask to restart at offset 0.
#[test]
fn offset_pages_refuse_a_list_changed_between_pages() {
    let repo = TestRepo::new("offset-list-changed");
    let marker = "CURSOR_SENTINEL";
    for symbol in ["alpha", "beta", "gamma"] {
        let tail = if symbol == "alpha" {
            String::new()
        } else {
            format!("// {marker}\n")
        };
        fs::write(
            repo.path().join(format!("src/{symbol}.ts")),
            format!("export function {symbol}() {{}}\n{tail}"),
        )
        .unwrap();
    }
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let query = |extra: &[&str]| {
        let mut args = vec!["query", marker, "--repo", path, "--limit", "1", "--compact"];
        args.extend_from_slice(extra);
        repo.explorer(&args)
    };
    let list_id_of = |stdout: &str| {
        stdout
            .lines()
            .find_map(|line| line.strip_prefix("page suivante : --offset 1 --list-id "))
            .map(str::to_owned)
    };

    let first = query(&["--offset", "0"]);
    assert_success(&first, "first page");
    let first = String::from_utf8(first.stdout).unwrap();
    assert!(first.contains("src/beta.ts:"), "{first}");
    let list_id = list_id_of(&first).unwrap_or_else(|| panic!("no list id: {first}"));

    let bare = query(&["--offset", "1"]);
    assert!(!bare.status.success());
    assert!(
        String::from_utf8_lossy(&bare.stderr).contains("exige le --list-id"),
        "{}",
        String::from_utf8_lossy(&bare.stderr)
    );

    let unchanged = query(&["--offset", "1", "--list-id", &list_id]);
    assert_success(&unchanged, "unchanged list");
    let unchanged = String::from_utf8(unchanged.stdout).unwrap();
    assert!(unchanged.contains("src/gamma.ts:"), "{unchanged}");

    let alpha = repo.path().join("src/alpha.ts");
    let mut source = fs::read_to_string(&alpha).unwrap();
    source.push_str(&format!("// {marker}\n"));
    fs::write(&alpha, source).unwrap();
    let changed = query(&["--offset", "1", "--list-id", &list_id]);
    let stdout = String::from_utf8_lossy(&changed.stdout);
    let stderr = String::from_utf8_lossy(&changed.stderr);
    assert!(!changed.status.success(), "{stdout}\n{stderr}");
    assert!(stderr.contains("reprendre à --offset 0"), "{stderr}");
    assert!(!stdout.contains("src/"), "{stdout}");

    let restart = query(&["--offset", "0"]);
    assert_success(&restart, "restart");
    let restart = String::from_utf8(restart.stdout).unwrap();
    assert!(restart.contains("src/alpha.ts:"), "{restart}");
    assert_ne!(list_id_of(&restart), Some(list_id));

    // Indexed comments and callers carry the same contract.
    fs::write(
        repo.path().join("src/calls.js"),
        "function helper() {}\nfunction one() { helper(); }\nfunction two() { helper(); }\n// TODO one\n// TODO two\n",
    )
    .unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "reanalyze");
    for intent in ["TODO", "callers of helper"] {
        let page = repo.explorer(&[
            "query", intent, "--repo", path, "--limit", "1", "--offset", "0",
        ]);
        assert_success(&page, intent);
        let page = String::from_utf8(page.stdout).unwrap();
        let id = page
            .lines()
            .find_map(|line| line.strip_prefix("page suivante : --offset 1 --list-id "))
            .unwrap_or_else(|| panic!("no list id for {intent}: {page}"));
        let next = repo.explorer(&[
            "query",
            intent,
            "--repo",
            path,
            "--limit",
            "1",
            "--offset",
            "1",
            "--list-id",
            id,
        ]);
        assert_success(&next, intent);
        let stale = repo.explorer(&[
            "query",
            intent,
            "--repo",
            path,
            "--offset",
            "1",
            "--list-id",
            "autre",
        ]);
        assert!(!stale.status.success(), "{intent}");
        assert!(String::from_utf8_lossy(&stale.stderr).contains("reprendre à --offset 0"));
    }
    let without_offset = repo.explorer(&["query", marker, "--repo", path, "--list-id", "autre"]);
    assert!(!without_offset.status.success());
}

#[test]
fn default_caller_pages_validate_the_result_list() {
    let repo = TestRepo::new("default-caller-pages");
    let source = repo.path().join("src/lib.rs");
    let original =
        "pub fn target() {}\npub fn first() { target(); }\npub fn second() { target(); }\n";
    fs::write(&source, original).unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let query = "who calls target";
    let first = repo.explorer(&["query", query, "--repo", path, "--limit", "1", "--compact"]);
    assert_success(&first, "first caller page");
    let first = String::from_utf8(first.stdout).unwrap();
    assert!(first.contains("first"), "{first}");
    let list_id = first
        .lines()
        .find_map(|line| line.strip_prefix("Next page: --page 2 --list-id "))
        .expect("caller continuation must include its list fingerprint");
    let second = repo.explorer(&[
        "query",
        query,
        "--repo",
        path,
        "--limit",
        "1",
        "--compact",
        "--page",
        "2",
        "--list-id",
        list_id,
    ]);
    assert_success(&second, "second caller page");
    assert!(String::from_utf8_lossy(&second.stdout).contains("second"));
    let changed_limit = repo.explorer(&[
        "query",
        query,
        "--repo",
        path,
        "--limit",
        "2",
        "--compact",
        "--page",
        "2",
        "--list-id",
        list_id,
    ]);
    assert!(!changed_limit.status.success());

    fs::write(
        &source,
        format!("{original}pub fn third() {{ target(); }}\n"),
    )
    .unwrap();
    assert_success(&repo.explorer(&["analyze", path, "--force"]), "reindex");
    let stale = repo.explorer(&[
        "query",
        query,
        "--repo",
        path,
        "--limit",
        "1",
        "--compact",
        "--page",
        "2",
        "--list-id",
        list_id,
    ]);
    assert!(
        !stale.status.success(),
        "a changed caller list must be refused"
    );
    assert!(String::from_utf8_lossy(&stale.stderr).contains("La liste de résultats a changé"));
}

#[test]
fn default_query_pages_refuse_a_changed_result_list() {
    let repo = TestRepo::new("default-pages-changed-list");
    let alpha = repo.path().join("src/alpha.ts");
    fs::write(&alpha, "export function alpha() { return 1; }\n").unwrap();
    for name in ["beta", "gamma"] {
        fs::write(
            repo.path().join(format!("src/{name}.ts")),
            format!("export function {name}() {{ return 1; }}\n// UNIQUE_MARKER_7DEC\n"),
        )
        .unwrap();
    }
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let query = "UNIQUE_MARKER_7DEC";
    let first = repo.explorer(&["query", query, "--repo", path, "--limit", "1", "--compact"]);
    assert_success(&first, "first default page");
    let first = String::from_utf8(first.stdout).unwrap();
    assert!(first.contains("src/beta.ts:2"), "{first}");
    let list_id = first
        .lines()
        .find_map(|line| line.strip_prefix("Next page: --page 2 --list-id "))
        .expect("the advertised continuation must include its list fingerprint");

    let next = |id: Option<&str>| {
        let mut args = vec![
            "query",
            query,
            "--repo",
            path,
            "--limit",
            "1",
            "--compact",
            "--page",
            "2",
        ];
        if let Some(id) = id {
            args.extend(["--list-id", id]);
        }
        repo.explorer(&args)
    };
    let unchanged = next(Some(list_id));
    assert_success(&unchanged, "unchanged second page");
    assert!(String::from_utf8_lossy(&unchanged.stdout).contains("src/gamma.ts:2"));
    assert!(
        !next(None).status.success(),
        "a continuation needs a fingerprint"
    );
    let changed_limit = repo.explorer(&[
        "query",
        query,
        "--repo",
        path,
        "--limit",
        "2",
        "--compact",
        "--page",
        "2",
        "--list-id",
        list_id,
    ]);
    assert!(
        !changed_limit.status.success(),
        "changing the page size must not silently skip results"
    );
    let offset_first = repo.explorer(&[
        "query",
        query,
        "--repo",
        path,
        "--limit",
        "1",
        "--compact",
        "--offset",
        "0",
    ]);
    assert_success(&offset_first, "first offset page");
    let offset_first = String::from_utf8(offset_first.stdout).unwrap();
    let offset_id = offset_first
        .lines()
        .find_map(|line| line.strip_prefix("page suivante : --offset 1 --list-id "))
        .expect("offset continuation must contain its fingerprint");
    let offset_next = repo.explorer(&[
        "query",
        query,
        "--repo",
        path,
        "--limit",
        "2",
        "--compact",
        "--offset",
        "1",
        "--list-id",
        offset_id,
    ]);
    assert_success(&offset_next, "offset page with a different limit");
    assert!(String::from_utf8_lossy(&offset_next.stdout).contains("src/gamma.ts:2"));

    fs::write(
        &alpha,
        "export function alpha() { return 1; }\n// UNIQUE_MARKER_7DEC\n",
    )
    .unwrap();
    let stale = next(Some(list_id));
    assert!(
        !stale.status.success(),
        "a changed result list must be refused"
    );
    assert!(String::from_utf8_lossy(&stale.stderr).contains("La liste de résultats a changé"));
    for name in ["alpha", "beta", "gamma"] {
        fs::write(
            repo.path().join(format!("src/{name}.ts")),
            format!("export function {name}() {{ return 1; }}\n"),
        )
        .unwrap();
    }
    let emptied = next(Some(list_id));
    assert!(
        !emptied.status.success(),
        "an emptied list must also be refused"
    );
    assert!(String::from_utf8_lossy(&emptied.stderr).contains("La liste de résultats a changé"));
}

/// Fixture with more matches for `widget` than the hybrid candidate pool.
fn write_widget_fixture(repo: &TestRepo, count: usize) {
    for index in 0..count {
        fs::write(
            repo.path().join(format!("src/widget_{index:02}.ts")),
            format!("export function widget{index:02}() {{ return {index}; }}\n"),
        )
        .unwrap();
    }
}

/// Rows of a `--compact` result page.
fn compact_rows(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter(|line| line.contains(" | "))
        .map(str::to_string)
        .collect()
}

#[test]
fn hybrid_query_pages_continue_with_their_list_id() {
    // Without embeddings the hybrid path falls back to BM25 and warns; the
    // candidate pool must still be the same on every page of one walk.
    let repo = TestRepo::new("hybrid-pages-continue");
    write_widget_fixture(&repo, 24);
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");

    for limit in ["10", "5"] {
        let mut rows = Vec::new();
        let mut list_id: Option<String> = None;
        let mut page = 1usize;
        let last_page = loop {
            let page_arg = page.to_string();
            let mut args = vec![
                "query",
                "widget",
                "--repo",
                path,
                "--hybrid",
                "--compact",
                "--limit",
                limit,
                "--page",
                &page_arg,
            ];
            if let Some(id) = list_id.as_deref() {
                args.extend(["--list-id", id]);
            }
            let output = repo.explorer(&args);
            assert_success(&output, &format!("hybrid page {page} with --limit {limit}"));
            let stdout = String::from_utf8(output.stdout).unwrap();
            let page_rows = compact_rows(&stdout);
            assert!(!page_rows.is_empty(), "{stdout}");
            rows.extend(page_rows);
            let next = format!("Next page: --page {} --list-id ", page + 1);
            match stdout
                .lines()
                .find_map(|line| line.strip_prefix(next.as_str()))
            {
                Some(id) => list_id = Some(id.to_string()),
                None => break stdout,
            }
            page += 1;
            assert!(page <= 20, "the walk must end");
        };
        // The walk covers the whole bounded pool once, then says where it ends.
        assert_eq!(rows.len(), 20, "--limit {limit}: {rows:#?}");
        let distinct: std::collections::HashSet<&String> = rows.iter().collect();
        assert_eq!(distinct.len(), rows.len(), "--limit {limit}: {rows:#?}");
        assert!(
            last_page.contains("limitée aux 20 premiers résultats"),
            "{last_page}"
        );
    }
}

#[test]
fn rerank_query_does_not_advertise_a_page_it_cannot_continue() {
    let repo = TestRepo::new("rerank-single-page");
    write_widget_fixture(&repo, 24);
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    // An empty HOME holds no LLM config: the reranker falls back to the
    // pre-rerank order without contacting any provider.
    let home = repo.path().join("empty-home");
    fs::create_dir_all(&home).unwrap();
    let run = |extra: &[&str]| {
        code_explorer()
            .args([
                "query",
                "widget",
                "--repo",
                path,
                "--rerank",
                "--compact",
                "--limit",
                "10",
            ])
            .args(extra)
            .env("CODE_EXPLORER_HOME", &repo.explorer_home)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env_remove("HOMEDRIVE")
            .env_remove("HOMEPATH")
            .output()
            .unwrap()
    };

    let first = run(&[]);
    assert_success(&first, "rerank first page");
    let stdout = String::from_utf8(first.stdout).unwrap();
    assert_eq!(compact_rows(&stdout).len(), 10, "{stdout}");
    assert!(!stdout.contains("Next page"), "{stdout}");
    assert!(stdout.contains("--rerank ne pagine pas"), "{stdout}");

    for extra in [
        &["--page", "2"][..],
        &["--page", "2", "--list-id", "0000000000000000"][..],
    ] {
        let refused = run(extra);
        assert!(!refused.status.success(), "{extra:?} must be refused");
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(stderr.contains("--rerank ne pagine pas"), "{stderr}");
    }
}

#[test]
fn default_query_pages_do_not_repeat_an_indexed_declaration() {
    let repo = TestRepo::new("default-pages-declarations-once");
    fs::write(
        repo.path().join("src/app.ts"),
        "export function AlphaThing(): number { return 1; }\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");

    let query = "AlphaThing MissingThing";
    let all = repo.explorer(&["query", query, "--repo", path, "--limit", "10", "--compact"]);
    assert_success(&all, "default query");
    let stdout = String::from_utf8(all.stdout).unwrap();
    assert_eq!(
        stdout
            .lines()
            .filter(|line| line.starts_with("src/app.ts:1"))
            .count(),
        1,
        "the indexed declaration and its live source line must not be repeated: {stdout}"
    );

    let second = repo.explorer(&[
        "query",
        query,
        "--repo",
        path,
        "--limit",
        "1",
        "--compact",
        "--page",
        "2",
    ]);
    assert!(
        !second.status.success(),
        "a continuation needs a fingerprint"
    );
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("--list-id"),
        "the refusal must explain how to continue"
    );
}

#[test]
fn default_query_keeps_distinct_declarations_with_the_same_name() {
    let repo = TestRepo::new("default-pages-distinct-declarations");
    for file in ["src/app.ts", "src/other.ts"] {
        fs::write(
            repo.path().join(file),
            "export function AlphaThing(): number { return 1; }\n",
        )
        .unwrap();
    }
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let result = repo.explorer(&[
        "query",
        "AlphaThing MissingThing",
        "--repo",
        path,
        "--limit",
        "10",
        "--compact",
    ]);
    assert_success(&result, "default query");
    let stdout = String::from_utf8(result.stdout).unwrap();
    for file in ["src/app.ts:1", "src/other.ts:1"] {
        assert_eq!(
            stdout.lines().filter(|line| line.starts_with(file)).count(),
            1,
            "each separate declaration must appear once: {stdout}"
        );
    }
}

/// Declarations read again from the current sources only supplement what the
/// index lacks. With the index and the sources unchanged, an offset walk must
/// list each declaration once, whatever label the live line carries, while
/// distinct declarations sharing a name stay listed.
#[test]
fn offset_pages_list_each_declaration_once() {
    let repo = TestRepo::new("offset-declarations-once");
    let app = repo.path().join("src/app.ts");
    fs::write(&app, "export function AlphaThing(): number { return 1; }\n").unwrap();
    fs::write(
        repo.path().join("src/lib.rs"),
        "pub struct EtaThing;\nimpl EtaThing {\n    pub fn KappaThing(&self) {}\n}\n\
         pub struct ThetaThing;\nimpl ThetaThing {\n    pub fn KappaThing(&self) {}\n}\n\
         pub fn LambdaThing() { let _ = \"Missing_Mu\"; }\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("src/srv.rs"),
        "pub fn dispatch() { search_thing_now(); }\npub fn search_thing_now() {}\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");

    // Follow every announced continuation, one result per page.
    let walk = |query: &str| {
        let mut rows: Vec<String> = Vec::new();
        let mut list_id: Option<String> = None;
        for offset in 0..50usize {
            let offset_arg = offset.to_string();
            let mut args = vec![
                "query",
                query,
                "--repo",
                path,
                "--limit",
                "1",
                "--compact",
                "--offset",
                &offset_arg,
            ];
            if let Some(id) = list_id.as_deref() {
                args.extend(["--list-id", id]);
            }
            let page = repo.explorer(&args);
            assert_success(&page, query);
            let stdout = String::from_utf8(page.stdout).unwrap();
            rows.extend(
                stdout
                    .lines()
                    .filter(|line| line.starts_with("src/"))
                    .map(str::to_owned),
            );
            let next = format!("page suivante : --offset {} --list-id ", offset + 1);
            match stdout.lines().find_map(|line| line.strip_prefix(&next)) {
                Some(id) => list_id = Some(id.to_owned()),
                None => return rows,
            }
        }
        panic!("walk did not end: {rows:?}");
    };
    // `src/app.ts:1-1 [Function  ] AlphaThing | …` → `src/app.ts:1 AlphaThing`:
    // the label and the end line differ between a live and an indexed line.
    let declaration = |row: &str| {
        let (location, rest) = row.split_once(" [").unwrap();
        let start = location
            .split_once('-')
            .map_or(location, |(start, _)| start);
        let name = rest
            .split_once("] ")
            .unwrap()
            .1
            .split(" | ")
            .next()
            .unwrap();
        format!("{start} {}", name.trim())
    };
    let assert_once = |rows: &[String], expected: &[&str]| {
        let mut seen = std::collections::HashSet::new();
        for row in rows {
            assert!(
                seen.insert(declaration(row)),
                "declaration listed twice: {row}\n{rows:#?}"
            );
        }
        for wanted in expected {
            assert!(seen.contains(*wanted), "missing {wanted}: {rows:#?}");
        }
    };

    assert_once(
        &walk("AlphaThing MissingThing"),
        &["src/app.ts:1 AlphaThing"],
    );
    assert_once(
        &walk("KappaThing MissingThing"),
        &["src/lib.rs:3 KappaThing", "src/lib.rs:7 KappaThing"],
    );
    // A marker scan replaces the file's indexed symbols with one File line;
    // the live declaration on that line must not come back next to it.
    let marker = walk("LambdaThing Missing_Mu");
    assert_once(&marker, &["src/lib.rs:9 lib.rs"]);
    assert!(
        !marker.iter().any(|row| row.contains("[Source")),
        "{marker:#?}"
    );
    // When the File line points elsewhere (a call), the declaration whose
    // indexed node it replaced stays listed, once.
    assert_once(
        &walk("search_thing_now MissingThing"),
        &["src/srv.rs:1 srv.rs", "src/srv.rs:2 search_thing_now"],
    );

    // A declaration added after indexing is still found, once.
    fs::write(
        &app,
        "export function AlphaThing(): number { return 1; }\nexport function NewThing(): number { return 2; }\n",
    )
    .unwrap();
    assert_once(
        &walk("AlphaThing NewThing"),
        &["src/app.ts:1 AlphaThing", "src/app.ts:2 NewThing"],
    );
}

/// A File line of the marker scan shows only the start of its source line.
/// On a long (minified) line, a declaration that starts past that excerpt is
/// not shown by the File line: an offset walk must keep a row naming it,
/// while a declaration the excerpt does show is still listed once.
#[test]
fn offset_pages_keep_a_declaration_cut_from_the_file_excerpt() {
    let repo = TestRepo::new("offset-declaration-cut");
    fs::write(
        repo.path().join("src/feature.ts"),
        format!(
            "export const START_MARKER = \"{}\"; export function target_feature() {{ return \"MISSING_CONFIG\"; }}\n",
            "x".repeat(230)
        ),
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let query = "target_feature START_MARKER MISSING_CONFIG";
    let walk = |compact: bool| offset_walk_rows(&repo, query, compact);
    let names = row_names;

    let compact = walk(true);
    let file_rows: Vec<&String> = compact
        .iter()
        .filter(|row| row.contains("[File      ] feature.ts |"))
        .collect();
    assert_eq!(file_rows.len(), 1, "{compact:#?}");
    // The File line shows the first 120 characters only.
    assert!(file_rows[0].contains("START_MARKER"), "{compact:#?}");
    assert!(!file_rows[0].contains("target_feature"), "{compact:#?}");
    assert_eq!(
        compact
            .iter()
            .filter(|row| names(row, "target_feature"))
            .count(),
        1,
        "no single row names target_feature: {compact:#?}"
    );
    assert!(
        !compact.iter().any(|row| names(row, "START_MARKER")),
        "START_MARKER is already shown by the File line: {compact:#?}"
    );

    let normal = walk(false);
    assert_eq!(
        normal
            .iter()
            .filter(|row| names(row, "target_feature"))
            .count(),
        1,
        "no single row names target_feature: {normal:#?}"
    );
}

/// The excerpt of a File line can end inside a longer identifier: here it ends
/// with `function run_job`, cut from `run_jobs`. The declaration of `run_job`
/// further on the line is not shown by the File line and keeps its own row.
#[test]
fn offset_pages_keep_a_declaration_behind_an_identifier_cut_by_the_excerpt() {
    let repo = TestRepo::new("offset-declaration-cut-identifier");
    fs::write(
        repo.path().join("src/trunc.ts"),
        format!(
            "export const TR_MARKER = \"{}\"; export function run_jobs() {{ return 1; }} export function run_job() {{ return \"TR_MISSING\"; }}\n",
            "z".repeat(68)
        ),
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let query = "run_job TR_MARKER TR_MISSING";

    let compact = offset_walk_rows(&repo, query, true);
    let file_rows: Vec<&String> = compact
        .iter()
        .filter(|row| row.contains("[File      ] trunc.ts |"))
        .collect();
    assert_eq!(file_rows.len(), 1, "{compact:#?}");
    // The 120-character excerpt stops inside `run_jobs`.
    assert!(
        file_rows[0].ends_with("export function run_job"),
        "{compact:#?}"
    );
    for rows in [compact.clone(), offset_walk_rows(&repo, query, false)] {
        assert_eq!(
            rows.iter().filter(|row| row_names(row, "run_job")).count(),
            1,
            "no single row names run_job: {rows:#?}"
        );
        assert!(
            !rows.iter().any(|row| row_names(row, "TR_MARKER")),
            "TR_MARKER is already shown by the File line: {rows:#?}"
        );
    }
}

/// The excerpt of a File line can show a name used before its declaration:
/// here `helper_fn` is the value of `U_MARKER`, and its declaration starts past
/// the excerpt. A single Source row retains the named declaration and the same
/// source evidence, without assuming the visible occurrence declares it.
#[test]
fn offset_pages_keep_a_declaration_whose_name_the_excerpt_only_uses() {
    let repo = TestRepo::new("offset-declaration-after-use");
    fs::write(
        repo.path().join("src/usage.ts"),
        format!(
            "export const U_MARKER = helper_fn; const pad = \"{}\"; export function helper_fn() {{ return \"U_MISSING\"; }}\n",
            "z".repeat(100)
        ),
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let query = "helper_fn U_MARKER U_MISSING";

    let compact = offset_walk_rows(&repo, query, true);
    let evidence_rows: Vec<&String> = compact
        .iter()
        .filter(|row| row_names(row, "helper_fn") && row.contains("U_MARKER = helper_fn;"))
        .collect();
    assert_eq!(evidence_rows.len(), 1, "{compact:#?}");
    // The excerpt shows the use of `helper_fn`, not its declaration.
    assert!(
        evidence_rows[0].contains("U_MARKER = helper_fn;")
            && !evidence_rows[0].contains("function"),
        "{compact:#?}"
    );
    for rows in [compact.clone(), offset_walk_rows(&repo, query, false)] {
        assert_eq!(
            rows.iter()
                .filter(|row| row_names(row, "helper_fn"))
                .count(),
            1,
            "no single row names helper_fn: {rows:#?}"
        );
    }
}

#[test]
fn offset_pages_coalesce_a_declaration_and_its_file_evidence() {
    let repo = TestRepo::new("offset-declaration-split-occurrences");
    fs::write(
        repo.path().join("src/twice.ts"),
        format!(
            "export function twice_fn() {{ return \"TW_MISSING\"; }} const pad = \"{}\"; export const TW_MARKER = twice_fn;\n",
            "z".repeat(120)
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("src/comment.ts"),
        format!(
            "export function comment_fn() {{ return \"CM_MISSING\"; }} const CM_MARKER = 1; // {} comment_fn\n",
            "z".repeat(120)
        ),
    )
    .unwrap();
    fs::write(
        repo.path().join("src/usage.ts"),
        format!(
            "export const U_MARKER = helper_fn; const pad = \"{}\"; export function helper_fn() {{ return \"U_MISSING\"; }}\n",
            "z".repeat(120)
        ),
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    for (query, name, file) in [
        ("twice_fn TW_MARKER TW_MISSING", "twice_fn", "twice.ts"),
        (
            "comment_fn CM_MARKER CM_MISSING",
            "comment_fn",
            "comment.ts",
        ),
        ("helper_fn U_MARKER U_MISSING", "helper_fn", "usage.ts"),
    ] {
        for compact in [true, false] {
            let rows = offset_walk_rows(&repo, query, compact);
            assert_eq!(
                rows.iter().filter(|row| row_names(row, name)).count(),
                1,
                "{rows:#?}"
            );
            assert!(
                !rows
                    .iter()
                    .any(|row| row.contains("[File") && row.contains(file)),
                "the file line duplicates the source evidence: {rows:#?}"
            );
        }
    }
}

/// Follow every continuation an offset walk announces, one result per page,
/// and keep the result lines (compact rows, or numbered rows and their evidence).
fn offset_walk_rows(repo: &TestRepo, query: &str, compact: bool) -> Vec<String> {
    let path = repo.path().to_str().unwrap();
    let mut rows: Vec<String> = Vec::new();
    let mut list_id: Option<String> = None;
    for offset in 0..20usize {
        let offset_arg = offset.to_string();
        let mut args = vec![
            "query",
            query,
            "--repo",
            path,
            "--limit",
            "1",
            "--offset",
            &offset_arg,
        ];
        if compact {
            args.push("--compact");
        }
        if let Some(id) = list_id.as_deref() {
            args.extend(["--list-id", id]);
        }
        let page = repo.explorer(&args);
        assert_success(&page, query);
        let stdout = String::from_utf8(page.stdout).unwrap();
        rows.extend(
            stdout
                .lines()
                .filter(|line| {
                    line.starts_with("src/")
                        || line.trim_start().starts_with(&format!("{}. [", offset + 1))
                        || line.trim_start().starts_with("preuve:")
                })
                .map(str::to_owned),
        );
        let next = format!("page suivante : --offset {} --list-id ", offset + 1);
        match stdout.lines().find_map(|line| line.strip_prefix(&next)) {
            Some(id) => list_id = Some(id.to_owned()),
            None => return rows,
        }
    }
    panic!("walk did not end: {rows:?}");
}

/// Whether a result row names `name`; the label column is padded:
/// `[Source    ] target_feature`.
fn row_names(row: &str, name: &str) -> bool {
    row.split_once("] ")
        .is_some_and(|(_, rest)| rest.split_whitespace().next() == Some(name))
}

#[test]
fn query_callers_falls_back_when_no_caller_is_indexed() {
    let repo = TestRepo::new("callers-none");
    fs::write(
        repo.path().join("src/app.js"),
        "function lonely() {}\nfunction other() {}\n",
    )
    .unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap()]),
        "analyze",
    );
    let output = repo.explorer(&[
        "query",
        "who calls lonely",
        "--repo",
        repo.path().to_str().unwrap(),
    ]);
    assert_success(&output, "query");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("Callers of lonely:"), "{stdout}");
    assert!(stdout.contains("src/app.js:1"), "{stdout}");
}

#[test]
fn query_finds_explicit_declarations_added_after_indexing() {
    let repo = TestRepo::new("live-declarations");
    let source = repo.path().join("src/app.js");
    fs::write(&source, "function existing() {}\n").unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap()]),
        "analyze",
    );
    fs::write(
        &source,
        "function existing() {}\nfunction freshThing() {}\nfunction newThing() {}\n",
    )
    .unwrap();
    let output = repo.explorer(&[
        "query",
        "freshThing newThing",
        "--repo",
        repo.path().to_str().unwrap(),
    ]);
    assert_success(&output, "query");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // The header echoes the query, so check result locations and evidence.
    assert!(
        stdout.contains("src/app.js:2") && stdout.contains("src/app.js:3"),
        "{stdout}"
    );
    assert!(
        stdout.contains("preuve: function freshThing() {}")
            && stdout.contains("preuve: function newThing() {}"),
        "{stdout}"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("index perime"));
}

#[test]
fn hcl_query_shows_verified_declaration_and_refuses_changed_source() {
    let repo = TestRepo::new("hcl-query-evidence");
    let source = repo.path().join("main.tf");
    fs::write(
        &source,
        "resource \"aws_instance\" \"web\" {\n  ami = \"abc\"\n}\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let query = || repo.explorer(&["query", "aws_instance.web", "--repo", path, "--compact"]);
    let first = query();
    assert_success(&first, "query fresh HCL");
    let first = String::from_utf8_lossy(&first.stdout);
    assert!(
        first.contains("main.tf:1-3 [CodeElement] aws_instance.web"),
        "{first}"
    );
    assert!(
        first.contains("resource \"aws_instance\" \"web\" {"),
        "{first}"
    );
    assert!(!first.contains("extrait non concordant"), "{first}");

    fs::write(&source, "resource \"aws_instance\" \"changed\" {}\n").unwrap();
    let stale = query();
    assert_success(&stale, "query stale HCL");
    let stale = String::from_utf8_lossy(&stale.stdout);
    assert!(stale.contains("extrait non concordant"), "{stale}");
    assert!(
        !stale.contains("resource \"aws_instance\" \"changed\""),
        "{stale}"
    );
}

#[test]
fn hcl_file_results_do_not_report_stale_excerpts() {
    let repo = TestRepo::new("hcl-file-query-evidence");
    fs::write(
        repo.path().join("variables.tf"),
        "variable \"region\" {\n  type = string\n}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("variables.tfvars"),
        "region = \"europe\"\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("variables.hcl"),
        "settings {\n  region = \"europe\"\n}\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");

    let compact = repo.explorer(&["query", "variables", "--repo", path, "--compact"]);
    let normal = repo.explorer(&["query", "variables", "--repo", path]);
    assert_success(&compact, "query compact HCL files");
    assert_success(&normal, "query normal HCL files");
    let outputs = [
        String::from_utf8_lossy(&compact.stdout),
        String::from_utf8_lossy(&normal.stdout),
    ];
    for stdout in &outputs {
        for filename in ["variables.tf", "variables.tfvars", "variables.hcl"] {
            assert!(
                stdout.lines().any(|line| {
                    line.contains("[File") && line.split_whitespace().any(|part| part == filename)
                }),
                "missing File result {filename}:\n{stdout}"
            );
        }
    }
    assert!(
        outputs
            .iter()
            .all(|stdout| !stdout.contains("extrait non concordant")),
        "fresh HCL file results must not report stale excerpts:\ncompact:\n{}\nnormal:\n{}",
        outputs[0],
        outputs[1]
    );
}

/// `query` shows a dotted name; `context` and `impact` must accept that same name.
fn assert_dotted_names_reach_context_and_impact(
    repo: &TestRepo,
    cases: &[(&str, &str, &str, &str)],
) {
    let path = repo.path().to_str().unwrap();
    for &(input, name, file, source) in cases {
        let context = repo.explorer(&["context", input, "--repo", path, "--with-source"]);
        assert_success(&context, &format!("context {input}"));
        let stdout = String::from_utf8_lossy(&context.stdout);
        assert!(
            stdout.contains(&format!("Symbol: {name} (")),
            "{input}: {stdout}"
        );
        assert!(
            stdout.contains(&format!("File:   {file}\n")),
            "{input}: {stdout}"
        );
        assert!(stdout.contains(source), "{input}: {stdout}");
        let impact = repo.explorer(&["impact", input, "--repo", path]);
        assert_success(&impact, &format!("impact {input}"));
        let stdout = String::from_utf8_lossy(&impact.stdout);
        assert!(
            stdout.contains(&format!("Impact Analysis for '{name}'")),
            "{input}: {stdout}"
        );
    }
}

#[test]
fn terraform_addresses_reach_context_and_impact() {
    let repo = TestRepo::new("hcl-dotted-context");
    fs::create_dir_all(repo.path().join("modules/networking")).unwrap();
    fs::create_dir_all(repo.path().join("aws")).unwrap();
    fs::write(
        repo.path().join("modules/networking/main.tf"),
        "resource \"aws_vpc\" \"main\" {\n  cidr_block = var.vpc_cidr\n}\n\nlocals {\n  region = \"eu-west-3\"\n}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("modules/networking/variables.tf"),
        "variable \"vpc_cidr\" {\n  type = string\n}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("aws/main.tf"),
        "module \"vpc\" {\n  source = \"../modules/networking\"\n}\n\nlocals {\n  tags   = { team = \"infra\" }\n  region = \"eu-west-1\"\n}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("aws/outputs.tf"),
        "output \"vpc_id\" {\n  value = module.vpc.vpc_id\n}\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");

    let vpc = "resource \"aws_vpc\" \"main\" {";
    assert_dotted_names_reach_context_and_impact(
        &repo,
        &[
            (
                "aws_vpc.main",
                "aws_vpc.main",
                "modules/networking/main.tf",
                vpc,
            ),
            (
                "modules/networking/main.tf:aws_vpc.main",
                "aws_vpc.main",
                "modules/networking/main.tf",
                vpc,
            ),
            (
                "var.vpc_cidr",
                "var.vpc_cidr",
                "modules/networking/variables.tf",
                "variable \"vpc_cidr\" {",
            ),
            (
                "module.vpc",
                "module.vpc",
                "aws/main.tf",
                "module \"vpc\" {",
            ),
            (
                "output.vpc_id",
                "output.vpc_id",
                "aws/outputs.tf",
                "output \"vpc_id\" {",
            ),
            (
                "local.tags",
                "local.tags",
                "aws/main.tf",
                "tags   = { team = \"infra\" }",
            ),
            (
                "aws/main.tf:local.region",
                "local.region",
                "aws/main.tf",
                "region = \"eu-west-1\"",
            ),
        ],
    );

    // Two files declare `local.region`: the bare address lists both IDs.
    let ambiguous = repo.explorer(&["context", "local.region", "--repo", path]);
    assert!(!ambiguous.status.success());
    let stderr = String::from_utf8_lossy(&ambiguous.stderr);
    assert!(
        stderr.contains("Ambiguous symbol 'local.region'")
            && stderr.contains("Variable:aws/main.tf:local.region")
            && stderr.contains("Variable:modules/networking/main.tf:local.region"),
        "{stderr}"
    );
    let wrong_file = repo.explorer(&["context", "aws/main.tf:aws_vpc.main", "--repo", path]);
    assert!(!wrong_file.status.success());
    assert!(
        String::from_utf8_lossy(&wrong_file.stderr).contains("not found"),
        "{}",
        String::from_utf8_lossy(&wrong_file.stderr)
    );
}

#[test]
fn scala_sql_and_shell_dotted_names_reach_context_and_impact() {
    let repo = TestRepo::new("dotted-scala-sql-shell");
    fs::create_dir_all(repo.path().join("db")).unwrap();
    fs::create_dir_all(repo.path().join("scripts")).unwrap();
    fs::write(
        repo.path().join("src/Jobs.scala"),
        "object Jobs {\n  def run(): Unit = helper()\n  def helper(): Unit = ()\n}\n\ntrait Greeter {\n  def greet(): String = \"hi\"\n}\n\nclass Worker {\n  def work(): Unit = Jobs.run()\n}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("db/schema.sql"),
        "CREATE SCHEMA audit;\n\nCREATE FUNCTION audit.trace() RETURNS integer AS $$\nBEGIN\n  RETURN 1;\nEND;\n$$ LANGUAGE plpgsql;\n\nCREATE FUNCTION public.helper(x integer) RETURNS integer AS $$\nBEGIN\n  RETURN audit.trace();\nEND;\n$$ LANGUAGE plpgsql;\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("scripts/deploy.sh"),
        "deploy.prod() {\n  echo deploying\n}\n\nmain() {\n  deploy.prod\n}\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");

    assert_dotted_names_reach_context_and_impact(
        &repo,
        &[
            (
                "Jobs.run",
                "run",
                "src/Jobs.scala",
                "def run(): Unit = helper()",
            ),
            (
                "Greeter.greet",
                "greet",
                "src/Jobs.scala",
                "def greet(): String = \"hi\"",
            ),
            (
                "Worker.work",
                "work",
                "src/Jobs.scala",
                "def work(): Unit = Jobs.run()",
            ),
            (
                "audit.trace",
                "trace",
                "db/schema.sql",
                "CREATE FUNCTION audit.trace()",
            ),
            (
                "db/schema.sql:public.helper",
                "helper",
                "db/schema.sql",
                "CREATE FUNCTION public.helper(x integer)",
            ),
            (
                "deploy.prod",
                "deploy.prod",
                "scripts/deploy.sh",
                "deploy.prod() {",
            ),
        ],
    );

    // The SQL caller found through the schema-qualified name is the real one.
    let impact = repo.explorer(&[
        "impact",
        "audit.trace",
        "--repo",
        path,
        "--direction",
        "upstream",
    ]);
    assert_success(&impact, "impact audit.trace");
    let stdout = String::from_utf8_lossy(&impact.stdout);
    assert!(
        stdout.contains("ID: Function:db/schema.sql:audit.trace") && stdout.contains("helper"),
        "{stdout}"
    );
    let missing = repo.explorer(&["context", "other.trace", "--repo", path]);
    assert!(!missing.status.success());
}

#[test]
fn indexed_shell_function_is_not_duplicated_by_live_fallback() {
    let repo = TestRepo::new("indexed-shell-no-duplicate");
    fs::write(
        repo.path().join("setup.sh"),
        "multi_sh() {\n  echo ready\n}\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(&repo.explorer(&["analyze", path]), "analyze");
    let output = repo.explorer(&["query", "multi_sh", "--repo", path, "--compact"]);
    assert_success(&output, "query indexed shell function");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let matches: Vec<_> = stdout
        .lines()
        .filter(|line| line.contains("[Function") && line.contains("multi_sh"))
        .collect();
    assert_eq!(matches.len(), 1, "duplicate shell declaration: {stdout}");
    assert!(matches[0].contains("setup.sh:1-3"), "{stdout}");

    // A shell script added after indexing still needs the live fallback.
    fs::write(repo.path().join("late.sh"), "late_shell() { :; }\n").unwrap();
    let output = repo.explorer(&["query", "late_shell", "--repo", path, "--compact"]);
    assert_success(&output, "query newly added shell function");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("late.sh:1-1") && stdout.contains("late_shell"),
        "{stdout}"
    );
}

#[test]
fn query_finds_shell_functions_without_executing_script() {
    let repo = TestRepo::new("shell-declarations");
    fs::write(
        repo.path().join("setup.sh"),
        "build_release() { :; }\nfunction publish_release { :; }\ngo() { :; }\n",
    )
    .unwrap();
    fs::write(repo.path().join("src/main.rs"), "fn unrelated() {}\n").unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap()]),
        "analyze",
    );
    let output = repo.explorer(&[
        "query",
        "build_release publish_release",
        "--repo",
        repo.path().to_str().unwrap(),
    ]);
    assert_success(&output, "query");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("build_release") && stdout.contains("publish_release"),
        "{stdout}"
    );
    assert!(
        stdout.contains("setup.sh:1") && stdout.contains("setup.sh:2"),
        "{stdout}"
    );
    let exact = repo.explorer(&["query", "go", "--repo", repo.path().to_str().unwrap()]);
    assert_success(&exact, "query shell by exact name");
    assert!(String::from_utf8_lossy(&exact.stdout).contains("setup.sh:3"));
}

#[test]
fn query_flags_mismatched_module_excerpt_after_source_changes() {
    let repo = TestRepo::new("stale-module-excerpt");
    let source = repo.path().join("src/lib.rs");
    fs::write(&source, "mod tracked_module { fn example() {} }\n").unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo.path().to_str().unwrap()]),
        "analyze",
    );
    fs::write(
        &source,
        "// inserted line\nmod tracked_module { fn example() {} }\n",
    )
    .unwrap();
    let output = repo.explorer(&[
        "query",
        "tracked_module",
        "--repo",
        repo.path().to_str().unwrap(),
    ]);
    assert_success(&output, "query");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("extrait non concordant"), "{stdout}");
    assert!(!stdout.contains("preuve: // inserted line"), "{stdout}");
}

#[test]
fn offset_pages_cover_more_than_5000_results_with_vendored_files() {
    use std::collections::HashSet;
    let repo = TestRepo::new("offset-vendored");
    let mut expected = HashSet::new();
    for file in 0..55 {
        let count = if file == 54 { 60 } else { 100 };
        let path = if file == 54 {
            "aa_gen.js".to_string()
        } else {
            format!("m{file:02}.js")
        };
        let content: String = (0..count)
            .map(|n| {
                let name = format!("needle_{file:02}_{n:03}");
                expected.insert(name.clone());
                format!("export function {name}() {{}}\n")
            })
            .collect();
        fs::write(repo.path().join("src").join(path), content).unwrap();
    }
    fs::write(
        repo.path().join(".gitattributes"),
        "src/aa_gen.js linguist-vendored\n",
    )
    .unwrap();
    let path = repo.path().to_str().unwrap();
    assert_success(
        &repo.explorer(&["analyze", path, "--skip-git", "--no-docs"]),
        "analyze",
    );
    let mut offset = 0usize;
    let mut found = HashSet::new();
    let mut names = HashSet::new();
    let mut count = 0;
    let mut list_id: Option<String> = None;
    loop {
        let value = offset.to_string();
        let mut args = vec![
            "query",
            "needle",
            "--repo",
            path,
            "--limit",
            "50",
            "--offset",
            &value,
            "--compact",
        ];
        if let Some(id) = &list_id {
            args.extend_from_slice(&["--list-id", id]);
        }
        let output = repo.explorer(&args);
        assert_success(&output, "query offset");
        let stdout = String::from_utf8(output.stdout).unwrap();
        for row in stdout.lines().filter(|line| line.contains(" | ")) {
            let identity = row.split(" | ").next().unwrap();
            assert!(
                found.insert(identity.to_string()),
                "duplicate at offset {offset}: {identity}"
            );
            let name = identity.split("] ").nth(1).unwrap();
            assert!(names.insert(name.to_string()), "duplicate symbol {name}");
            count += 1;
        }
        let next = stdout
            .lines()
            .find_map(|line| line.strip_prefix("page suivante : --offset "));
        match next {
            Some(next) => {
                let (next, id) = next.split_once(" --list-id ").unwrap();
                let next: usize = next.parse().unwrap();
                assert!(next > offset && next <= 5460);
                offset = next;
                list_id = Some(id.to_string());
            }
            None => break,
        }
    }
    // Past the end, with the list id of the walk (required when offset > 0).
    let empty = repo.explorer(&[
        "query",
        "needle",
        "--repo",
        path,
        "--limit",
        "50",
        "--offset",
        "9000",
        "--list-id",
        list_id.as_deref().unwrap(),
        "--compact",
    ]);
    assert_success(&empty, "query beyond end");
    let text = String::from_utf8(empty.stdout).unwrap();
    assert!(text.contains("No results for 'needle' at offset 9000."));
    assert!(!text.contains("page 1"));
    assert_eq!(count, 5460, "pagination ended at offset {offset}");
    assert_eq!(found.len(), 5460);
    assert_eq!(names, expected);
    assert_eq!(
        found.iter().filter(|row| row.contains("aa_gen.js")).count(),
        60
    );
}

#[test]
fn trace_files_zero_depth_does_not_seed_class_members() {
    let repo = TestRepo::new("trace-depth-zero");
    fs::write(
        repo.path().join("src/hello.ts"),
        "export class Hello { greet() { return 1; } }\n",
    )
    .unwrap();
    let repo_arg = repo.path().to_str().unwrap();
    assert_success(
        &repo.explorer(&["analyze", repo_arg, "--skip-git", "--no-docs"]),
        "analyze trace fixture",
    );
    let trace = |depth: &str| {
        repo.explorer(&[
            "trace-files",
            "Hello",
            "--path",
            repo_arg,
            "--depth",
            depth,
            "--json",
        ])
    };
    let zero = trace("0");
    assert_success(&zero, "trace depth zero");
    let stdout = String::from_utf8_lossy(&zero.stdout);
    assert!(stdout.contains("Hello (Class)"));
    assert!(
        !stdout.contains("greet (Method)"),
        "depth 0 must exclude greet (Method); got: {stdout}"
    );
    let one = trace("1");
    assert_success(&one, "trace depth one");
    assert!(String::from_utf8_lossy(&one.stdout).contains("greet (Method)"));
}

#[test]
fn rattle_analyze_query_context_and_impact_end_to_end() {
    let repo = TestRepo::new("rattle-e2e");
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::create_dir_all(repo.path().join("specs")).unwrap();
    let lib_source = r#"ghost { from Rattle.demo.specs use Spec };

pub mod math;
use crate::math::add_bounded;

pub struct Counter {
    n: u8,
}

impl Counter {
    pub fn go(&self, x: u8) -> u8 {
        add_bounded(x, 1)
    }
}

pub fn caller(a: u8, b: u8) -> u8
    requires fits { a + b < 100 }
    ensures exact { result ≡ a + b }
{
    let _check = || requires ready { true } { 0 };
    add_bounded(a, b)
}
"#;
    fs::write(repo.path().join("src/lib.rt"), lib_source).unwrap();
    fs::write(
        repo.path().join("src/math.rt"),
        r#"pub fn add_bounded(x: u8, y: u8) -> u8
    requires { x + y < 255 }
    ensures { result ≡ x + y }
{
    x + y
}
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("specs/Lib.antt"),
        "mod specs where\npub def antt_only_symbol : ℕ = 1\n",
    )
    .unwrap();

    let repo_arg = repo.path().to_str().unwrap();
    let analyze = repo.explorer(&["analyze", repo_arg, "--skip-git", "--no-docs"]);
    assert_success(&analyze, "analyze rattle fixture");

    // Query finds the Rattle function and its contract annotations.
    let query_fn = repo.explorer(&["query", "add_bounded", "--repo", repo_arg]);
    assert_success(&query_fn, "query add_bounded");
    let query_fn_out = String::from_utf8_lossy(&query_fn.stdout);
    assert!(
        query_fn_out.contains("add_bounded") && query_fn_out.contains("src/math.rt"),
        "{query_fn_out}"
    );

    for contract_query in ["caller.requires.fits", "requires.fits"] {
        let query_contract = repo.explorer(&["query", contract_query, "--repo", repo_arg]);
        assert_success(&query_contract, contract_query);
        let out = String::from_utf8_lossy(&query_contract.stdout);
        assert!(
            !out.contains("No results")
                && out.contains("[Annotation")
                && out.contains("caller.requires.fits")
                && out.contains("src/lib.rt")
                && !out.contains("extrait non concordant")
                && out.contains("requires fits"),
            "unexpected query output for {contract_query}:\n{out}"
        );
    }

    let (line, column) = lib_source
        .lines()
        .enumerate()
        .find_map(|(line, text)| {
            text.find("|| requires ready")
                .map(|column| (line + 1, column + 1))
        })
        .unwrap();
    let closure_contract = format!("closure@{line}:{column}.requires.ready");
    let query_closure = repo.explorer(&["query", &closure_contract, "--repo", repo_arg]);
    assert_success(&query_closure, "query closure contract and owner");
    let closure_out = String::from_utf8_lossy(&query_closure.stdout);
    let has_owner_excerpt =
        closure_out
            .lines()
            .zip(closure_out.lines().skip(1))
            .any(|(result, excerpt)| {
                result.contains("[CodeElement]")
                    && excerpt
                        .trim_start()
                        .starts_with("preuve: let _check = || requires ready")
            });
    assert!(
        closure_out
            .lines()
            .any(|line| line.contains("[Annotation]") && line.contains(&closure_contract))
            && has_owner_excerpt
            && !closure_out.contains("extrait non concordant"),
        "expected verified excerpts for the closure and its contract:\n{closure_out}"
    );

    let query_antt = repo.explorer(&["query", "antt_only_symbol", "--repo", repo_arg]);
    assert_success(&query_antt, "query antt_only_symbol");
    let query_antt_out = String::from_utf8_lossy(&query_antt.stdout);
    assert_eq!(
        query_antt_out.trim(),
        "No results for 'antt_only_symbol'.",
        "the .antt symbol must be absent from the search index"
    );
    let analyze_out = String::from_utf8_lossy(&analyze.stdout);
    assert!(
        analyze_out
            .lines()
            .any(|line| line.split_whitespace().eq(["Files:", "2"])),
        "expected the two .rt files in the index:\n{analyze_out}"
    );

    // Context --with-source returns original .rt source including contract clauses.
    let ctx = repo.explorer(&["context", "caller", "--repo", repo_arg, "--with-source"]);
    assert_success(&ctx, "context caller --with-source");
    let ctx_out = String::from_utf8_lossy(&ctx.stdout);
    assert!(
        ctx_out.contains("requires fits") && ctx_out.contains("result ≡ a + b"),
        "expected original Rattle contracts in context --with-source output:\n{ctx_out}"
    );

    // Impact upstream resolves both free caller and impl method Counter.go in src/lib.rt.
    let impact = repo.explorer(&[
        "impact",
        "add_bounded",
        "--repo",
        repo_arg,
        "--direction",
        "upstream",
    ]);
    assert_success(&impact, "impact add_bounded");
    let impact_out = String::from_utf8_lossy(&impact.stdout);
    assert!(
        impact_out.contains("caller")
            && impact_out.contains("go")
            && impact_out.contains("src/lib.rt"),
        "expected upstream caller and Counter.go in src/lib.rt:\n{impact_out}"
    );

    // Context on impl method does not attribute its call to File.
    let ctx_go = repo.explorer(&["context", "Counter.go", "--repo", repo_arg]);
    assert_success(&ctx_go, "context Counter.go");
    let ctx_go_out = String::from_utf8_lossy(&ctx_go.stdout);
    assert!(
        ctx_go_out.contains("add_bounded") && !ctx_go_out.contains("<- File lib.rt"),
        "expected Counter.go -> add_bounded without File caller:\n{ctx_go_out}"
    );

    // Modifying src/lib.rt invalidates the authenticated excerpt hash for the annotation.
    let lib_path = repo.path().join("src/lib.rt");
    let mut updated = fs::read_to_string(&lib_path).unwrap();
    updated.push_str("\n// modified after indexing\n");
    fs::write(&lib_path, updated).unwrap();
    let stale_query = repo.explorer(&["query", "caller.requires.fits", "--repo", repo_arg]);
    assert_success(&stale_query, "query caller.requires.fits after edit");
    let stale_out = String::from_utf8_lossy(&stale_query.stdout);
    assert!(
        stale_out.contains("extrait non concordant"),
        "expected stale excerpt warning after modifying src/lib.rt:\n{stale_out}"
    );
}
