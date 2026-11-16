//! The written contract of `report --audit` (docs/AUDIT-REPORT.md, « Contrat »)
//! may only promise what a named test checks.
//!
//! Every guarantee row `| G… |` must end with the names of the tests that
//! cover it, and each name must be a real `#[test]` of this workspace. Every
//! row `| N… |` lists a case no test covers: nothing is promised for it.

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn contract() -> String {
    fs::read_to_string(root().join("docs/AUDIT-REPORT.md")).unwrap()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !matches!(name.as_str(), "target" | "node_modules" | ".git") {
                rust_files(&path, out);
            }
        } else if name.ends_with(".rs") {
            out.push(path);
        }
    }
}

/// Names of every `#[test]` function under `crates/`.
fn test_names() -> Vec<String> {
    let mut files = Vec::new();
    rust_files(&root().join("crates"), &mut files);
    let mut names = Vec::new();
    for f in files {
        let text = fs::read_to_string(&f).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let Some(rest) = line.trim_start().strip_prefix("fn ") else {
                continue;
            };
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let attributed = lines[i.saturating_sub(3)..i]
                .iter()
                .any(|l| l.trim() == "#[test]");
            if attributed && !name.is_empty() {
                names.push(name);
            }
        }
    }
    names
}

/// The rows of the contract tables whose first cell starts with `prefix`,
/// as `(id, cells)`.
fn rows(doc: &str, prefix: char) -> Vec<(String, Vec<String>)> {
    doc.lines()
        .filter_map(|l| {
            let cells: Vec<String> = l
                .trim()
                .strip_prefix('|')?
                .trim_end_matches('|')
                .split('|')
                .map(|c| c.trim().to_string())
                .collect();
            let id = cells.first()?.trim_matches('*').to_string();
            let digits = id.strip_prefix(prefix)?;
            (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
                .then_some((id, cells))
        })
        .collect()
}

fn backticked(cell: &str) -> Vec<String> {
    cell.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

#[test]
fn every_guarantee_of_the_contract_is_covered_by_a_named_test() {
    let doc = contract();
    let guarantees = rows(&doc, 'G');
    assert!(
        guarantees.len() >= 15,
        "le contrat doit lister ses garanties (lignes `| G1 | … |`) : {} trouvée(s)",
        guarantees.len()
    );
    let known = test_names();
    let mut missing = Vec::new();
    for (id, cells) in &guarantees {
        assert!(cells.len() >= 3, "{id} : garantie, conditions, tests");
        let tests = backticked(cells.last().unwrap());
        if tests.is_empty() {
            missing.push(format!("{id} : aucun test nommé"));
        }
        for t in tests {
            if !known.contains(&t) {
                missing.push(format!("{id} : `{t}` n'est pas un test du dépôt"));
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn the_contract_lists_the_cases_no_test_covers() {
    let doc = contract();
    let uncovered = rows(&doc, 'N');
    assert!(
        uncovered.len() >= 8,
        "{} cas non couvert(s) listé(s)",
        uncovered.len()
    );
    let text = uncovered
        .iter()
        .flat_map(|(_, c)| c.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    // The two variants of the last review are named: the adapter as a case
    // no test covers (it is set aside, but shown « exclu, à valider »), the
    // inherited member as a guarantee a test now covers.
    assert!(text.contains("Lodash 4.17.21 adapter for Acme checkout"));
    let guarantees = rows(&doc, 'G')
        .iter()
        .flat_map(|(_, c)| c.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(guarantees.contains("Base.Calculator"));
    assert!(guarantees.contains("exclu, à valider"));
    // A case with no test cannot cite one.
    for (id, cells) in &uncovered {
        let known = test_names();
        for t in backticked(cells.last().unwrap()) {
            assert!(
                !known.contains(&t),
                "{id} : `{t}` est un test, le cas n'est donc pas « non couvert »"
            );
        }
    }
}

#[test]
fn the_contract_does_not_use_the_unrestricted_labels() {
    let doc = contract();
    for banned in [
        "existence prouvée",
        "existence est prouvée",
        "preuve de sa provenance",
        "exclus sur preuve seulement",
        "ne prouvent rien",
    ] {
        assert!(
            !doc.contains(banned),
            "formulation universelle à retirer : « {banned} »"
        );
    }
}
