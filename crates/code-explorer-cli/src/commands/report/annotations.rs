//! Annotations of an audit: the consultant's verdict on each finding.
//!
//! The audit lists findings the tool can only *suspect* (a dead-code candidate
//! may be called by reflection, a cycle may come from two same-name methods).
//! The consultant checks them and writes the verdict in a small JSON file;
//! the next generation reads it back, so the delivered report separates
//! "confirmés" from "à confirmer".
//!
//! Identifiers are stable hashes of what the finding *is* (file + symbol, file
//! pair, sorted cycle members), not of where it sits in the list, so a verdict
//! survives a regeneration.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Version of the annotations file format.
pub const SCHEMA_VERSION: u32 = 1;

/// What the consultant decided about a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Checked and real.
    Confirmed,
    /// Not checked yet.
    ToConfirm,
    /// Checked and wrong (called by reflection, same-name receiver…).
    FalsePositive,
}

impl Status {
    pub fn label_fr(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmé",
            Self::ToConfirm => "à confirmer",
            Self::FalsePositive => "faux positif",
        }
    }
}

/// One verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: String,
    /// Human-readable reminder of what the id stands for (ignored on read).
    #[serde(default)]
    pub label: String,
    pub status: Status,
    #[serde(default)]
    pub note: String,
}

/// The annotations file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnnotationFile {
    #[serde(default = "schema_version")]
    pub version: u32,
    /// Commit the skeleton was generated for (informational).
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
}

fn schema_version() -> u32 {
    SCHEMA_VERSION
}

/// 32-bit FNV-1a, hex. No dependency, stable across platforms and releases.
fn fnv1a(key: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in key.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// `prefix-xxxxxxxx` identifier of a finding.
pub fn stable_id(prefix: &str, key: &str) -> String {
    format!("{prefix}-{:08x}", fnv1a(key))
}

/// Where the annotations live when `--annotations` is not given.
pub fn default_path(repo_path: &Path) -> PathBuf {
    repo_path
        .join(".codeexplorer")
        .join("audit-annotations.json")
}

/// Read an annotations file. `Ok(None)` when it does not exist; an invalid
/// file is an error (a silently ignored verdict would be worse).
pub fn load(path: &Path) -> Result<Option<AnnotationFile>> {
    if !path.exists() {
        return Ok(None);
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("lecture de {}", path.display()))?;
    let file: AnnotationFile = serde_json::from_str(&text)
        .with_context(|| format!("annotations invalides dans {}", path.display()))?;
    Ok(Some(file))
}

/// Verdicts by finding id (the last one wins if an id is repeated).
pub fn by_id(file: &AnnotationFile) -> HashMap<String, Annotation> {
    file.annotations
        .iter()
        .map(|a| (a.id.clone(), a.clone()))
        .collect()
}

/// A skeleton with every listed finding "à confirmer", ready to edit.
pub fn skeleton(commit: &str, findings: &[(String, String)]) -> AnnotationFile {
    AnnotationFile {
        version: SCHEMA_VERSION,
        commit: commit.to_string(),
        annotations: findings
            .iter()
            .map(|(id, label)| Annotation {
                id: id.clone(),
                label: label.clone(),
                status: Status::ToConfirm,
                note: String::new(),
            })
            .collect(),
    }
}

/// Write a skeleton, never overwriting a file that exists.
pub fn write_skeleton(path: &Path, file: &AnnotationFile) -> Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(file)? + "\n")
        .with_context(|| format!("écriture de {}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_and_distinct() {
        let a = stable_id("DED", "Method:src/A.cs:Foo");
        assert_eq!(a, stable_id("DED", "Method:src/A.cs:Foo"));
        assert_ne!(a, stable_id("DED", "Method:src/A.cs:Bar"));
        assert!(a.starts_with("DED-") && a.len() == 12, "{a}");
        // Pinned value: an id written in an annotations file must keep meaning
        // the same finding in the next release.
        assert_eq!(stable_id("HOT", "src/a.cs"), "HOT-3ef1a593");
    }

    #[test]
    fn skeleton_round_trips_and_is_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("ce-annot-test-{}", std::process::id()));
        let path = dir.join("sub").join("annotations.json");
        let _ = std::fs::remove_dir_all(&dir);
        let sk = skeleton(
            "abc123",
            &[("DED-00000001".into(), "Foo (src/A.cs:3)".into())],
        );
        assert!(write_skeleton(&path, &sk).unwrap());
        // A second write must not touch the consultant's edits.
        std::fs::write(
            &path,
            r#"{"annotations":[{"id":"DED-00000001","status":"confirmed","note":"mort"}]}"#,
        )
        .unwrap();
        assert!(!write_skeleton(&path, &sk).unwrap());
        let loaded = load(&path).unwrap().unwrap();
        assert_eq!(loaded.version, SCHEMA_VERSION);
        let map = by_id(&loaded);
        assert_eq!(map["DED-00000001"].status, Status::Confirmed);
        assert_eq!(map["DED-00000001"].note, "mort");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_is_none_and_invalid_file_is_an_error() {
        let dir = std::env::temp_dir().join(format!("ce-annot-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load(&dir.join("absent.json")).unwrap().is_none());
        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{ pas du json").unwrap();
        assert!(load(&bad).is_err());
        let unknown_status = dir.join("status.json");
        std::fs::write(
            &unknown_status,
            r#"{"annotations":[{"id":"X","status":"peut-etre"}]}"#,
        )
        .unwrap();
        assert!(load(&unknown_status).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
