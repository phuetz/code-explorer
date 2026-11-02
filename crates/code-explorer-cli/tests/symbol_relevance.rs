//! Contrat de rappel CLI sur un corpus factice partagé avec le banc Python.
use std::{fs, process::Command};

#[test]
fn symbol_relevance_camel_case_and_module_properties() {
    let work = tempfile::tempdir().unwrap();
    let corpus = work.path().join("corpus");
    fs::create_dir(&corpus).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/fixtures/symbol-relevance");
    for name in ["physics.js", "controls.ts", "commands.cs", "config.py"] {
        fs::copy(fixture.join(name), corpus.join(name)).unwrap();
    }
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_code-explorer"))
            .args(args)
            .current_dir(&corpus)
            .env("CODE_EXPLORER_HOME", work.path().join("home"))
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    run(&["analyze", ".", "--skip-git"]);
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(fixture.join("cases.json")).unwrap()).unwrap();
    for case in cases {
        let query = case["query"].as_str().unwrap();
        let output = run(&["query", query, "--limit", "5", "--compact"]);
        let identities: Vec<_> = output
            .lines()
            .filter_map(|line| {
                let (location, rest) = line.split_once(" [")?;
                let (label, rest) = rest.split_once(']')?;
                let (name, _) = rest.trim().split_once(" |")?;
                let path = location.split(':').next()?.replace('\\', "/");
                Some(serde_json::json!([path, label.trim(), name]))
            })
            .collect();
        let expected = case["expected"].as_array().unwrap();
        if expected.is_empty() {
            assert!(
                identities.is_empty() && output.contains("No results for"),
                "{query}: {output}"
            );
        }
        for identity in expected {
            assert!(
                identities.contains(identity),
                "{query}: missing {identity} in {output}"
            );
        }
        if let Some(forbidden) = case["forbidden"].as_array() {
            for identity in forbidden {
                assert!(
                    !identities.contains(identity),
                    "{query}: forbidden {identity} in {output}"
                );
            }
        }
        if !case["first"].is_null() {
            assert_eq!(
                identities.first(),
                Some(&case["first"]),
                "{query}: {output}"
            );
        }
    }
}
