//! A node type that disappears must not leave its CSV after `analyze --force`.

use std::fs;
use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .current_dir(dir)
        .env("CODE_EXPLORER_HOME", dir.join("home"))
        .args(args)
        .output()
        .expect("launch CLI")
}

#[test]
fn analyze_force_drops_api_endpoint_csv_when_the_route_file_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("urls.py"),
        "from django.urls import path\nfrom . import views\nurlpatterns = [path(\"login/\", views.LoginView.as_view())]\n",
    )
    .unwrap();

    let first = run(dir.path(), &["analyze", ".", "--skip-git"]);
    assert!(
        first.status.success(),
        "analyze failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    let csv = dir.path().join(".codeexplorer/csv/ApiEndpoint.csv");
    let body = fs::read_to_string(&csv)
        .unwrap_or_else(|err| panic!("ApiEndpoint.csv missing after the first analyze ({err})"));
    assert!(body.contains("login"), "{body}");

    fs::remove_file(dir.path().join("urls.py")).unwrap();
    fs::write(dir.path().join("app.py"), "x = 1\n").unwrap();

    let second = run(dir.path(), &["analyze", ".", "--skip-git", "--force"]);
    assert!(
        second.status.success(),
        "analyze --force failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );

    if csv.exists() {
        let left = fs::read_to_string(&csv).unwrap();
        let rows = left
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with("id,"))
            .count();
        assert_eq!(
            rows, 0,
            "stale ApiEndpoint.csv must be gone or empty:\n{left}"
        );
    }

    let files = fs::read_to_string(dir.path().join(".codeexplorer/csv/File.csv"))
        .expect("File.csv still exported");
    assert!(files.contains("app.py"), "{files}");
}
