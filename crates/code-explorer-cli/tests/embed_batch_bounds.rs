//! Exercise the real CLI against a disposable, isolated index.
use std::{fs, process::Command};

fn assert_invalid_option(option: &str, value: &str, expected: &str) {
    let root = tempfile::Builder::new()
        .prefix("code-explorer-embed-bounds-")
        .disable_cleanup(true)
        .tempdir()
        .unwrap();
    let repo = root.path().join("repo");
    let home = root.path().join("home");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(repo.join("lib.rs"), "pub fn example() {}\n").unwrap();
    let model = root.path().join("empty.onnx");
    fs::write(&model, []).unwrap();

    let index = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args(["analyze", repo.to_str().unwrap(), "--skip-git", "--no-docs"])
        .env("HOME", &home)
        .env("CODE_EXPLORER_HOME", &home)
        .output()
        .unwrap();
    assert!(
        index.status.success(),
        "indexing failed: {}",
        String::from_utf8_lossy(&index.stderr)
    );
    let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
        .args([
            "embed",
            "--repo",
            repo.to_str().unwrap(),
            "--model",
            model.to_str().unwrap(),
            option,
            value,
        ])
        .env("HOME", &home)
        .env("CODE_EXPLORER_HOME", &home)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    eprintln!("CLI stderr:\n{stderr}");
    assert!(
        stderr.contains(expected),
        "{option} {value}: expected {expected:?}; CLI panicked: {}",
        stderr.contains("panicked")
    );
    assert!(!stderr.contains("panicked"), "CLI panicked: {stderr}");
}

#[test]
fn embed_rejects_zero_batch_without_panicking() {
    assert_invalid_option("--batch", "0", "--batch must be greater than zero");
}

#[test]
fn embed_rejects_overflowing_batch_without_panicking() {
    assert_invalid_option("--batch", &usize::MAX.to_string(), "--batch is too large");
}

#[test]
fn embed_rejects_zero_dimension_without_panicking() {
    assert_invalid_option("--dim", "0", "--dim must be between 1 and 65536");
}

#[test]
fn embed_rejects_overflowing_dimension_without_panicking() {
    assert_invalid_option(
        "--dim",
        &usize::MAX.to_string(),
        "--dim must be between 1 and 65536",
    );
}
