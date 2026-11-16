//! Real TypeScript regression for worktree freshness and identifier search.
use std::{fs, process::Command};

struct Fixture(tempfile::TempDir);
impl Fixture {
    fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        f.git(&["init", "-q"]);
        f.git(&["config", "core.autocrlf", "false"]);
        f.write(".gitignore", ".codeexplorer/\nhome/\nignored.ts\n");
        f.write("client.ts", "import { service } from './server';\nexport function handleCreateDraft() { return service.create(); }\nexport function createDossier() { return service.create(); }\n");
        f.write("server.ts", "export class Service { create() { return 1; } }\nexport const service = new Service();\n");
        f.write("checks.ts", "export const AUTOBLOG_SOURCES_LOCALES_RACINES = ['local'];\nexport function check() { throw new Error('adresse non publique refusée'); }\n");
        f.write("old.ts", "export function obsolete() {}\n");
        for name in [
            ".gitignore",
            "client.ts",
            "server.ts",
            "checks.ts",
            "old.ts",
        ] {
            f.git(&["add", name]);
        }
        f.git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Provide a stable source baseline",
        ]);
        f.run(&["analyze", ".", "--skip-git"]);
        f
    }
    fn write(&self, path: &str, text: &str) {
        fs::write(self.0.path().join(path), text).unwrap();
    }
    fn git(&self, args: &[&str]) {
        assert!(Command::new("git")
            .args(args)
            .current_dir(self.0.path())
            .output()
            .unwrap()
            .status
            .success());
    }
    fn run(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
            .args(args)
            .current_dir(self.0.path())
            .env("CODE_EXPLORER_HOME", self.0.path().join("home"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
    fn status(&self, count: usize) {
        let text = self.run(&["status", "--json"]);
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["changed_source_files"], count, "{text}");
        assert_eq!(value["up_to_date"], count == 0, "{text}");
    }
}

#[test]
fn worktree_changes_are_counted_relative_to_index() {
    let f = Fixture::new();
    f.status(0);
    f.write("ignored.ts", "export function ignored() {}\n");
    f.status(0);
    f.write("client.ts", "export function relocateLocalSources() {}\n");
    f.status(1);
    f.write("new.ts", "export function added() {}\n");
    f.status(2); // untracked sources are part of the indexing scope
    f.git(&["add", "new.ts"]);
    f.status(2);
    fs::remove_file(f.0.path().join("old.ts")).unwrap();
    f.status(3);
    let text = f.run(&["status"]);
    assert!(
        text.contains("STALE") && text.contains("3 changed source files"),
        "{text}"
    );
    f.run(&["analyze", ".", "--incremental", "--skip-git"]);
    f.status(0); // dirty Git tree is freshly indexed
    let text = f.run(&["query", "relocateLocalSources", "--compact"]);
    assert!(
        text.contains("client.ts:1") && !text.contains("No results"),
        "{text}"
    );
}

#[test]
fn query_names_and_help_define_the_search_boundary() {
    let f = Fixture::new();
    for (query, expected) in [
        ("createDraft", "handleCreateDraft"),
        ("createDossier", "createDossier"),
        (
            "AUTOBLOG_SOURCES_LOCALES_RACINES",
            "AUTOBLOG_SOURCES_LOCALES_RACINES",
        ),
    ] {
        let text = f.run(&["query", query, "--compact", "--limit", "1"]);
        assert!(
            text.lines().nth(1).unwrap_or_default().contains(expected),
            "{text}"
        );
    }
    let help = f.run(&["query", "--help"]);
    assert!(
        help.contains("search_code") && help.contains("literal"),
        "{help}"
    );
}

#[test]
fn missing_manifest_is_not_reported_fresh() {
    let f = Fixture::new();
    fs::remove_file(f.0.path().join(".codeexplorer/manifest.json")).unwrap();
    let text = f.run(&["status", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["up_to_date"], false, "{text}");
    assert!(value["changed_source_files"].is_null(), "{text}");
}

#[test]
fn documents_participate_in_freshness_and_normal_reanalysis() {
    let f = Fixture::new();
    f.write("guide.md", "# OriginalTitle\n\nSynthetic text.\n");
    f.run(&["analyze", ".", "--include-docs", "--skip-git"]);
    f.status(0);
    f.write("guide.md", "# UpdatedTitle\n\nSynthetic text changed.\n");
    f.status(1);
    let output = f.run(&["analyze", ".", "--include-docs", "--skip-git"]);
    assert!(
        !output.contains("already indexed and up-to-date"),
        "{output}"
    );
    f.status(0);
    let text = f.run(&["query", "UpdatedTitle", "--compact"]);
    assert!(text.contains("UpdatedTitle"), "{text}");
    fs::remove_file(f.0.path().join("guide.md")).unwrap();
    f.status(1);
    f.run(&["analyze", ".", "--include-docs", "--skip-git"]);
    f.status(0);
    f.write("new.md", "# ReaddedTitle\n");
    f.status(1);
    f.run(&["analyze", ".", "--include-docs", "--skip-git"]);
    f.status(0);
    let text = f.run(&["query", "ReaddedTitle", "--compact"]);
    assert!(text.contains("ReaddedTitle"), "{text}");
}

#[test]
fn git_status_ignores_foreign_environment_and_reports_unknown() {
    let f = Fixture::new();
    let clean: serde_json::Value = serde_json::from_str(&f.run(&["status", "--json"])).unwrap();
    assert_eq!(clean["dirty_working_tree"], false);
    f.write("new.ts", "export function new_fixture() {}\n");
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(["status", "--json"])
        .current_dir(f.0.path())
        .env("CODE_EXPLORER_HOME", f.0.path().join("home"))
        .env("GIT_DIR", f.0.path().join("missing-git-dir"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status["dirty_working_tree"], true, "{status}");
    let no_git = tempfile::tempdir().unwrap();
    let storage = no_git.path().join(".codeexplorer");
    code_explorer_core::storage::repo_manager::save_meta(
        &storage,
        &code_explorer_core::storage::repo_manager::RepoMeta {
            repo_path: no_git.path().display().to_string(),
            last_commit: "unknown".into(),
            indexed_at: String::new(),
            stats: None,
            schema_version: None,
        },
    )
    .unwrap();
    code_explorer_db::snapshot::save_snapshot(
        &code_explorer_core::graph::KnowledgeGraph::new(),
        &storage.join("graph.bin"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(["status", "--json"])
        .current_dir(no_git.path())
        .env("CODE_EXPLORER_HOME", no_git.path().join("home"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(status["dirty_working_tree"].is_null(), "{status}");
}
