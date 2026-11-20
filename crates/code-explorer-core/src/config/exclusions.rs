//! Directories the indexer must not walk into.
//!
//! `.gitignore` covers a well-kept repository. It does not cover the two cases
//! that actually cost an indexing run: a legacy checkout where `target/`
//! was never ignored, and a backup directory (`_archive/`,
//! `backups/`) that git tracks on purpose but that nobody wants in a code
//! graph. Both used to be paid for at full price — the walker descended into
//! them and the parser chewed through them.
//!
//! These rules are applied as a *walk filter*, so an excluded directory is
//! never descended into, and they are shared by the ingester, the CLI and
//! `doctor` so a repository, a budget refusal and a diagnosis all agree on
//! what "the files of this repository" means.

use std::path::Path;

/// Directory names dropped by default, on top of `.gitignore`.
///
/// The first block is the mission list; the second preserves the hard-coded
/// legacy ASP.NET skips that used to live inside the walker.
/// `packages/` is absent on purpose: a pnpm or yarn workspace keeps its
/// source there. [`ExclusionRules::for_repo`] adds that name only when the
/// tree is a NuGet checkout.
pub const DEFAULT_EXCLUDE_DIRS: &[&str] = &[
    // Build output. Third-party source remains searchable when not gitignored.
    "dist",
    "build",
    "target",
    ".next",
    ".venv",
    "venv",
    "__pycache__",
    "coverage",
    ".git",
    // Test quarantines and obvious backup folders.
    "_qa",
    "_archive",
    "archive",
    // Legacy .NET skips, previously hard-coded in `walk_repository`.
    // `packages` is conditional: see `nuget_checkout`.
    "obj",
    "bin",
    ".nuget",
];

/// Glob patterns dropped by default. `*` matches any run of characters.
pub const DEFAULT_EXCLUDE_GLOBS: &[&str] = &["backup*", "*.bak"];

/// Help for `analyze --no-default-excludes`. Every always-on name is written
/// out. `packages` is the NuGet-only case, not an always-on name.
pub const NO_DEFAULT_EXCLUDES_HELP: &str = concat!(
    "Do not apply the built-in exclusions (",
    "dist, build, target, .next, .venv, venv, __pycache__, coverage, ",
    ".git, _qa, _archive, archive, obj, bin, .nuget, backup*, *.bak). ",
    "The directory name packages is excluded only in a NuGet checkout, ",
    "when a packages.config file is present or a .nupkg file sits under packages/. ",
    "--exclude still applies."
);

/// Name of the per-repository, line-based exclusion file.
pub const CONFIG_FILE: &str = "config";

/// A resolved set of exclusion rules.
///
/// Patterns match a **path segment**, case-insensitively — never a substring
/// of one. Explicit exclusions such as `vendor` drop `a/vendor/b.js` but
/// leave `src/vendor_helper.ts` alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExclusionRules {
    /// Patterns that exclude. Literal names and `*` globs both live here.
    patterns: Vec<String>,
    /// Patterns that win over `patterns` — the escape hatch for a repository
    /// whose real source really does live under `build/`.
    includes: Vec<String>,
}

impl ExclusionRules {
    /// The built-in defaults only.
    pub fn with_defaults() -> Self {
        Self {
            patterns: DEFAULT_EXCLUDE_DIRS
                .iter()
                .chain(DEFAULT_EXCLUDE_GLOBS.iter())
                .map(|s| s.to_lowercase())
                .collect(),
            includes: Vec::new(),
        }
    }

    /// No rule at all: everything `.gitignore` keeps is indexed.
    pub fn none() -> Self {
        Self::default()
    }

    /// Assemble the rules a run should use.
    ///
    /// * `use_defaults` — `false` is `--no-default-excludes`; explicit
    ///   `extra` patterns still apply.
    /// * `extra` — `--exclude`, and the patterns read from the repository.
    /// * `includes` — `--include`, applied last and winning over everything.
    pub fn from_parts<S: AsRef<str>>(use_defaults: bool, extra: &[S], includes: &[S]) -> Self {
        let mut rules = if use_defaults {
            Self::with_defaults()
        } else {
            Self::none()
        };
        for p in extra {
            rules.push_pattern(p.as_ref());
        }
        for p in includes {
            let norm = normalize_pattern(p.as_ref());
            if !norm.is_empty() && !rules.includes.contains(&norm) {
                rules.includes.push(norm);
            }
        }
        rules
    }

    /// Defaults plus whatever the repository declares in
    /// `.codeexplorer/config` and `code-explorer.toml`.
    ///
    /// A NuGet checkout also excludes the directory name `packages`. A pnpm
    /// workspace does not: the name alone is not evidence.
    pub fn for_repo(repo_path: &Path) -> Self {
        let (extra, includes) = read_repo_patterns(repo_path);
        let mut rules = Self::from_parts(true, &extra, &includes);
        if nuget_checkout(repo_path) {
            rules.push_pattern("packages");
        }
        rules
    }

    /// Add more patterns to an already-resolved set. `includes` win over
    /// every exclusion, whenever they were added.
    pub fn extend<S: AsRef<str>>(&mut self, extra: &[S], includes: &[S]) {
        for p in extra {
            self.push_pattern(p.as_ref());
        }
        for p in includes {
            let norm = normalize_pattern(p.as_ref());
            if !norm.is_empty() && !self.includes.contains(&norm) {
                self.includes.push(norm);
            }
        }
    }

    fn push_pattern(&mut self, raw: &str) {
        let norm = normalize_pattern(raw);
        if norm.is_empty() {
            return;
        }
        if let Some(rest) = norm.strip_prefix('!') {
            let rest = rest.to_string();
            if !rest.is_empty() && !self.includes.contains(&rest) {
                self.includes.push(rest);
            }
        } else if !self.patterns.contains(&norm) {
            self.patterns.push(norm);
        }
    }

    /// Every exclusion pattern in effect, for display.
    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }

    /// Every re-inclusion pattern in effect, for display.
    pub fn includes(&self) -> &[String] {
        &self.includes
    }

    /// True when no rule at all is in effect.
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// Should `rel_path` (relative to the repository root, `/`-separated) be
    /// dropped? Works for files and for directories: every segment is tested,
    /// so pruning a directory and dropping a file use the same answer.
    pub fn is_excluded(&self, rel_path: &str) -> bool {
        self.excluded_by(rel_path).is_some()
    }

    /// Like [`Self::is_excluded`], but says *which* pattern fired — so a
    /// message can name the rule the user has to override.
    pub fn excluded_by(&self, rel_path: &str) -> Option<&str> {
        if self.patterns.is_empty() {
            return None;
        }
        let mut hit: Option<&str> = None;
        for segment in rel_path.split('/').filter(|s| !s.is_empty() && *s != ".") {
            let lower = segment.to_lowercase();
            if self.includes.iter().any(|p| glob_match(p, &lower)) {
                return None;
            }
            if hit.is_none() {
                hit = self
                    .patterns
                    .iter()
                    .find(|p| glob_match(p, &lower))
                    .map(|p| p.as_str());
            }
        }
        hit
    }
}

/// Lower-case, strip surrounding slashes and whitespace.
fn normalize_pattern(raw: &str) -> String {
    raw.trim().trim_matches('/').trim().to_lowercase()
}

/// Minimal glob: `*` matches any run of characters, everything else is literal.
/// Both sides are expected to be lower-case already.
fn glob_match(pattern: &str, value: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == value;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut pos = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !value[pos..].starts_with(part) {
                return false;
            }
            pos += part.len();
            continue;
        }
        if i == parts.len() - 1 && !pattern.ends_with('*') {
            return value.len() >= pos + part.len() && value[pos..].ends_with(part);
        }
        match value[pos..].find(part) {
            Some(off) => pos += off + part.len(),
            None => return false,
        }
    }
    true
}

/// How far below the repository root NuGet evidence is still noticed.
/// A `packages.config` nine directories down is ignored; one at depth 8 counts.
const NUGET_PROBE_MAX_DEPTH: usize = 8;

/// Directories the probe does not enter. They are either huge or not the
/// project's own tree. `packages/` itself is entered: that is where a
/// restored `.nupkg` lives.
const NUGET_PROBE_SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", "dist"];

/// A checkout is treated as NuGet when a `packages.config` file exists, or
/// when a `*.nupkg` file sits under a path segment named `packages`.
///
/// The walk is bounded, skips symlinks, and returns false when the directory
/// cannot be read. An unreadable path must not panic an `analyze`.
fn nuget_checkout(repo_path: &Path) -> bool {
    if !repo_path.is_dir() {
        return false;
    }
    fn walk(repo: &Path, dir: &Path, depth: usize) -> bool {
        if depth > NUGET_PROBE_MAX_DEPTH {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() {
                if NUGET_PROBE_SKIP_DIRS
                    .iter()
                    .any(|skip| name.eq_ignore_ascii_case(skip))
                {
                    continue;
                }
                if depth == NUGET_PROBE_MAX_DEPTH {
                    continue;
                }
                if walk(repo, &entry.path(), depth + 1) {
                    return true;
                }
            } else if kind.is_file() {
                if name.eq_ignore_ascii_case("packages.config") {
                    return true;
                }
                if name.len() > ".nupkg".len()
                    && name.to_ascii_lowercase().ends_with(".nupkg")
                    && nupkg_under_packages(repo, &entry.path())
                {
                    return true;
                }
            }
        }
        false
    }
    walk(repo_path, repo_path, 0)
}

/// True when a path component below the repository root is `packages`.
/// The repository directory's own name does not count: a temp dir called
/// `packages` must not turn every `.nupkg` at its root into evidence.
fn nupkg_under_packages(repo: &Path, file: &Path) -> bool {
    let Ok(rel) = file.strip_prefix(repo) else {
        return false;
    };
    rel.components().any(|component| {
        matches!(
            component,
            std::path::Component::Normal(part)
                if part.to_string_lossy().eq_ignore_ascii_case("packages")
                    && part != file.file_name().unwrap_or_default()
        )
    })
}

/// Read `.codeexplorer/config` and `code-explorer.toml` for extra patterns.
///
/// The line-based file is deliberately dumb: one pattern per line, `#`
/// comments, `!pattern` to re-include. Nothing to learn, nothing to break.
fn read_repo_patterns(repo_path: &Path) -> (Vec<String>, Vec<String>) {
    let mut extra = Vec::new();
    let mut includes = Vec::new();

    let config = repo_path.join(".codeexplorer").join(CONFIG_FILE);
    if let Ok(text) = std::fs::read_to_string(&config) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line.strip_prefix('!') {
                Some(rest) => includes.push(rest.to_string()),
                None => extra.push(line.to_string()),
            }
        }
    }

    // `[ingestion] ignored_dirs` in code-explorer.toml existed, was tested,
    // and was read by nobody. It is a documented knob: honour it.
    let project = super::project::ProjectConfig::load(repo_path);
    extra.extend(project.ingestion.ignored_dirs.iter().cloned());

    (extra, includes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `bin` must not match inside `binary`. Names keep `.`, `_` and `*`.
    fn help_lists_name(help: &str, name: &str) -> bool {
        help.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '*')))
            .any(|token| token == name)
    }

    #[test]
    fn quarantine_is_excluded_by_default_but_can_be_included_explicitly() {
        let rules = ExclusionRules::with_defaults();
        assert!(rules.is_excluded("_qa/copy/main.rs"));
        assert!(rules.is_excluded("nested/_qa/copy/main.rs"));
        assert!(!rules.is_excluded("src/_qa_helper.rs"));
        let explicit = ExclusionRules::from_parts(true, &[] as &[&str], &["_qa"]);
        assert!(!explicit.is_excluded("_qa/copy/main.rs"));
    }

    #[test]
    fn defaults_drop_the_usual_suspects() {
        let r = ExclusionRules::with_defaults();
        assert!(!r.is_excluded("node_modules/react/index.js"));
        assert!(!r.is_excluded("frontend/node_modules/react/index.js"));
        assert!(r.is_excluded("_archive/old/app.ts"));
        assert!(r.is_excluded("target/debug/build.rs"));
        assert!(r.is_excluded("coverage/lcov-report/index.html"));
        assert!(r.is_excluded("backups/2024/app.ts"));
        assert!(r.is_excluded("src/app.ts.bak"));
    }

    #[test]
    fn defaults_keep_real_source() {
        let r = ExclusionRules::with_defaults();
        assert!(!r.is_excluded("src/app.ts"));
        assert!(!r.is_excluded("src/node_modules_helper.ts"));
        assert!(!r.is_excluded("src/archives.ts"));
        assert!(!r.is_excluded("crates/builder/src/lib.rs"));
    }

    #[test]
    fn no_defaults_means_no_rule() {
        let r = ExclusionRules::from_parts(false, &[] as &[&str], &[] as &[&str]);
        assert!(r.is_empty());
        assert!(!r.is_excluded("node_modules/react/index.js"));
    }

    #[test]
    fn explicit_excludes_survive_no_defaults() {
        let r = ExclusionRules::from_parts(false, &["vendor"], &[] as &[&str]);
        assert!(r.is_excluded("vendor/lib/a.php"));
        assert!(!r.is_excluded("node_modules/react/index.js"));
    }

    #[test]
    fn include_wins_over_exclude() {
        let r = ExclusionRules::from_parts(true, &[] as &[&str], &["build"]);
        assert!(!r.is_excluded("build/generated/app.ts"));
        assert!(!r.is_excluded("node_modules/react/index.js"));
    }

    #[test]
    fn bang_prefix_is_an_include() {
        let r = ExclusionRules::from_parts(true, &["!coverage"], &[] as &[&str]);
        assert!(!r.is_excluded("coverage/report.ts"));
    }

    #[test]
    fn patterns_are_case_and_slash_insensitive() {
        let r = ExclusionRules::from_parts(true, &["/Vendor/"], &[] as &[&str]);
        assert!(r.is_excluded("VENDOR/a.php"));
        assert!(r.is_excluded("vendor/a.php"));
    }

    #[test]
    fn excluded_by_names_the_rule() {
        let r = ExclusionRules::with_defaults();
        assert_eq!(r.excluded_by("web/target/a.js"), Some("target"));
        assert_eq!(r.excluded_by("src/a.ts"), None);
    }

    #[test]
    fn glob_matching_is_anchored() {
        assert!(glob_match("backup*", "backups"));
        assert!(glob_match("backup*", "backup"));
        assert!(!glob_match("backup*", "mybackup"));
        assert!(glob_match("*.bak", "app.ts.bak"));
        assert!(!glob_match("*.bak", "bak"));
        assert!(glob_match("a*c", "abc"));
        assert!(!glob_match("a*c", "abcd"));
    }

    #[test]
    fn repo_config_file_is_read() {
        let dir = std::env::temp_dir().join(format!(
            "ce-exclusions-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join(".codeexplorer")).unwrap();
        std::fs::write(
            dir.join(".codeexplorer").join(CONFIG_FILE),
            "# my rules\nvendor\n!coverage\n\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("code-explorer.toml"),
            "[ingestion]\nignored_dirs = [\"legacy\"]\n",
        )
        .unwrap();

        let r = ExclusionRules::for_repo(&dir);
        assert!(r.is_excluded("vendor/a.php"));
        assert!(r.is_excluded("legacy/a.php"));
        assert!(!r.is_excluded("coverage/a.ts"));
        assert!(!r.is_excluded("node_modules/a.js"));

        std::fs::remove_dir_all(&dir).ok();
    }

    fn temp_tree(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ce-excl-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(path: &std::path::Path, body: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, body).unwrap();
    }

    #[test]
    fn built_in_defaults_do_not_exclude_a_packages_directory() {
        let r = ExclusionRules::with_defaults();
        assert!(
            !r.is_excluded("packages/app/src/index.ts"),
            "packages is not an always-on exclusion: {:?}",
            r.patterns()
        );
    }

    #[test]
    fn a_pnpm_packages_tree_without_nuget_evidence_stays_indexed() {
        let dir = temp_tree("pnpm");
        write_file(
            &dir.join("packages/app/src/index.ts"),
            "export const x = 1;\n",
        );
        let r = ExclusionRules::for_repo(&dir);
        assert!(
            !r.is_excluded("packages/app/src/index.ts"),
            "a monorepo packages/ tree must be walked: {:?}",
            r.patterns()
        );
        assert!(r.is_excluded("bin/Debug/App.dll"));
        assert!(r.is_excluded("obj/Debug/App.cs"));
        assert!(r.is_excluded(".nuget/packages/foo/lib.dll"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_nupkg_outside_packages_does_not_hide_source_packages() {
        let dir = temp_tree("nupkg-elsewhere");
        write_file(&dir.join("artifacts/Foo.1.0.0.nupkg"), "PK");
        write_file(&dir.join("packages/app/src/index.ts"), "export {}\n");
        let r = ExclusionRules::for_repo(&dir);
        assert!(
            !r.is_excluded("packages/app/src/index.ts"),
            "only a .nupkg under packages/ is NuGet evidence: {:?}",
            r.patterns()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn packages_config_anywhere_excludes_the_packages_directory() {
        let dir = temp_tree("nuget-config");
        write_file(
            &dir.join("src/App/packages.config"),
            "<packages></packages>\n",
        );
        write_file(&dir.join("packages/app/src/index.ts"), "export {}\n");
        let r = ExclusionRules::for_repo(&dir);
        assert!(r.is_excluded("packages/app/src/index.ts"));
        assert!(r.is_excluded("packages/Newtonsoft.Json.13.0.1/lib/net45/Newtonsoft.Json.dll"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_nupkg_under_packages_excludes_that_tree() {
        let dir = temp_tree("nuget-nupkg");
        write_file(&dir.join("packages/Foo.1.0.0/Foo.1.0.0.nupkg"), "PK");
        let r = ExclusionRules::for_repo(&dir);
        assert!(r.is_excluded("packages/Foo.1.0.0/lib/net45/Foo.dll"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn include_packages_wins_on_a_nuget_checkout() {
        let dir = temp_tree("nuget-include");
        write_file(&dir.join("packages.config"), "<packages></packages>\n");
        let mut r = ExclusionRules::for_repo(&dir);
        r.extend(&[] as &[&str], &["packages"]);
        assert!(!r.is_excluded("packages/Foo.1.0.0/lib/Foo.dll"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn packages_config_match_is_case_insensitive() {
        let dir = temp_tree("nuget-case");
        write_file(&dir.join("Src/Packages.Config"), "<packages></packages>\n");
        let r = ExclusionRules::for_repo(&dir);
        assert!(r.is_excluded("Packages/Foo.1.0.0/lib/Foo.dll"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_repository_does_not_panic_and_keeps_source_packages() {
        let r = ExclusionRules::for_repo(Path::new("/nonexistent-repo-ce-nuget"));
        assert!(!r.is_excluded("packages/app/src/index.ts"));
        assert!(r.is_excluded("target/debug/lib.rs"));
    }

    #[test]
    fn nuget_evidence_deeper_than_eight_directories_is_ignored() {
        let dir = temp_tree("nuget-deep");
        let mut deep = dir.clone();
        for i in 0..9 {
            deep.push(format!("d{i}"));
        }
        write_file(&deep.join("packages.config"), "<packages></packages>\n");
        write_file(&dir.join("packages/app/src/index.ts"), "export {}\n");
        let r = ExclusionRules::for_repo(&dir);
        assert!(
            !r.is_excluded("packages/app/src/index.ts"),
            "evidence past the walk cap must not hide a source tree"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn nuget_evidence_at_depth_eight_still_counts() {
        let dir = temp_tree("nuget-cap");
        let mut deep = dir.clone();
        for i in 0..8 {
            deep.push(format!("d{i}"));
        }
        write_file(&deep.join("packages.config"), "<packages></packages>\n");
        let r = ExclusionRules::for_repo(&dir);
        assert!(r.is_excluded("packages/Foo.1.0.0/lib/Foo.dll"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_directory_is_not_nuget_evidence() {
        let dir = temp_tree("nuget-link");
        let outside = temp_tree("nuget-link-out");
        write_file(&outside.join("packages.config"), "<packages></packages>\n");
        std::os::unix::fs::symlink(&outside, dir.join("linked")).unwrap();
        write_file(&dir.join("packages/app/src/index.ts"), "export {}\n");
        let r = ExclusionRules::for_repo(&dir);
        assert!(
            !r.is_excluded("packages/app/src/index.ts"),
            "a symlink must not be followed when looking for NuGet evidence"
        );
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&outside).ok();
    }

    #[test]
    fn indexing_exclusions_doc_matches_the_help_always_on_list() {
        let doc = include_str!("../../../../docs/indexing-exclusions.md");
        let section = doc.split_once("## The default list").expect("section").1;
        let block = section.split("```").nth(1).expect("fenced default list");
        let tokens: Vec<&str> = block.split_whitespace().collect();
        let mut problems = Vec::new();
        for name in DEFAULT_EXCLUDE_DIRS {
            if !tokens.contains(name) {
                problems.push(format!("missing `{name}`"));
            }
            if !help_lists_name(NO_DEFAULT_EXCLUDES_HELP, name) {
                problems.push(format!("help is missing `{name}`"));
            }
        }
        for glob in DEFAULT_EXCLUDE_GLOBS {
            if !tokens.contains(glob) {
                problems.push(format!("missing `{glob}`"));
            }
            if !help_lists_name(NO_DEFAULT_EXCLUDES_HELP, glob) {
                problems.push(format!("help is missing `{glob}`"));
            }
        }
        if tokens.contains(&"packages") {
            problems.push(
                "packages is listed as always excluded; the help keeps it for NuGet only"
                    .to_string(),
            );
        }
        if tokens.len() != DEFAULT_EXCLUDE_DIRS.len() + DEFAULT_EXCLUDE_GLOBS.len() {
            problems.push(format!(
                "fenced list has {} names, the always-on list has {}",
                tokens.len(),
                DEFAULT_EXCLUDE_DIRS.len() + DEFAULT_EXCLUDE_GLOBS.len()
            ));
        }
        assert!(
            problems.is_empty(),
            "docs/indexing-exclusions.md vs --help: {problems:?}\n{block}"
        );
    }

    #[test]
    fn help_name_match_rejects_a_longer_word() {
        assert!(!help_lists_name("dist, binary, target", "bin"));
        assert!(help_lists_name("dist, bin, target", "bin"));
        assert!(help_lists_name(NO_DEFAULT_EXCLUDES_HELP, "bin"));
        assert!(help_lists_name(NO_DEFAULT_EXCLUDES_HELP, "*.bak"));
    }
}
