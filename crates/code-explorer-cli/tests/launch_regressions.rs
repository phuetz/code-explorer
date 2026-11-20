//! Launch regressions: test real CLI output on an indexed, deterministic call graph.
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

struct Repo(PathBuf);
impl Repo {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "ce-launch-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let mut source = String::from("export function dependency() {}\nexport function sanitizeModelOutput() { dependency(); }\nexport function Fatalf() {}\n");
        for i in 0..20 {
            source.push_str(&format!(
                "export function caller{i:02}() {{ sanitizeModelOutput(); Fatalf(); }}\n"
            ));
        }
        source.push_str("export function sanitizeLLMOutput() { sanitizeModelOutput(); Fatalf(); }\nexport function sanitizePeerText() { sanitizeModelOutput(); Fatalf(); }\n");
        for i in 0..10 {
            source.push_str(&format!("export function logOnly{i}() {{ Fatalf(); }}\n"));
        }
        fs::write(root.join("app.js"), source).unwrap();
        let repo = Self(root);
        repo.run(&["analyze", ".", "--skip-git"]);
        repo
    }
    fn command(&self) -> Command {
        let mut command = Command::new(
            std::env::var_os("CODE_EXPLORER_LAUNCH_TEST_BINARY")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_code-explorer").into()),
        );
        command
            .current_dir(&self.0)
            .env("CODE_EXPLORER_HOME", self.0.join("ce-home"));
        command
    }
    fn run(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().unwrap();
        assert_ok(&output);
        String::from_utf8(output.stdout).unwrap()
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn assert_ok(output: &Output) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn launch_impact_names_every_direct_caller_and_explains_directions() {
    let repo = Repo::new();
    let output = repo.run(&["impact", "sanitizeModelOutput", "--direction", "both"]);
    assert!(
        output.contains("Downstream (calls / dependencies)"),
        "{output}"
    );
    assert!(
        output.contains("Upstream (called by / potentially impacted if modified)"),
        "{output}"
    );
    let (downstream, upstream) = output.split_once("Upstream").unwrap();
    assert!(downstream.contains("dependency"), "{output}");
    for name in [
        "sanitizeLLMOutput",
        "sanitizePeerText",
        "caller00",
        "caller19",
    ] {
        assert!(upstream.contains(name), "missing {name}: {output}");
    }
    assert!(!output.contains("... and"), "{output}");
    assert!(!output.contains("Total affected"), "{output}");
    assert!(repo
        .run(&["impact", "sanitizeModelOutput", "--direction", "upstream"])
        .contains("sanitizePeerText"));
    assert!(!repo
        .run(&["impact", "sanitizeModelOutput", "--direction", "downstream"])
        .contains("sanitizePeerText"));
}

#[test]
fn launch_demo_prefers_application_logic_over_logging_and_keeps_override() {
    let repo = Repo::new();
    let output = repo.run(&["demo"]);
    assert!(output.contains("change `sanitizeModelOutput`"), "{output}");
    assert!(output.contains("estimate"), "{output}");
    assert!(repo
        .run(&["demo", "--symbol", "Fatalf"])
        .contains("change `Fatalf`"));
}

#[cfg(unix)]
#[test]
fn launch_closed_stdout_query_and_impact_exit_zero_without_panic() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::Stdio;
    let repo = Repo::new();
    for args in [
        vec!["query", "sanitize"],
        vec!["impact", "sanitizeModelOutput"],
        vec!["context", "sanitizeModelOutput"],
        vec!["demo"],
    ] {
        let (reader, writer) = UnixStream::pair().unwrap();
        drop(reader);
        let writer: OwnedFd = writer.into();
        let output = repo
            .command()
            .args(&args)
            .stdout(Stdio::from(writer))
            .output()
            .unwrap();
        assert_ok(&output);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"));
    }
    let error = repo
        .command()
        .args(["query", "sanitize", "--limit", "0"])
        .output()
        .unwrap();
    assert!(
        !error.status.success(),
        "real errors must retain their exit code"
    );
}

#[test]
fn launch_readme_uses_the_measured_comparison_and_replay() {
    let readme = include_str!("../../../README.md");
    for expected in [
        "2 071",
        "153 705",
        "1 100",
        "docs/bench/ollama-callers.md",
        "grep seul",
        "Aucune session d’agent",
    ] {
        assert!(readme.contains(expected), "missing {expected}");
    }
    for obsolete in ["~40×", "164×", "Median **~36×**"] {
        assert!(!readme.contains(obsolete), "obsolete claim: {obsolete}");
    }
}
