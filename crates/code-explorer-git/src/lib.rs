pub mod coupling;
pub mod hotspots;
pub mod ownership;
pub mod types;

/// Stable history window anchored to an explicit build epoch or the current commit.
/// Regenerating a document must not silently change its history as wall time passes.
pub(crate) fn history_since(repo: &std::path::Path, days: u32) -> String {
    let epoch = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .or_else(|| {
            let output = code_explorer_core::storage::git::command(repo)
                .args(["show", "-s", "--format=%ct", "HEAD"])
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse::<i64>()
                .ok()
        })
        .unwrap_or(0);
    format!("@{}", epoch.saturating_sub(i64::from(days) * 86_400))
}
