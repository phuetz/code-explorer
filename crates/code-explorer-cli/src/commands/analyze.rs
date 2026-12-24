//! The `analyze` command: indexes a repository into a knowledge graph.

use std::path::Path;

use anyhow::Context;
use indicatif::{ProgressBar, ProgressStyle};

use code_explorer_core::config::exclusions::ExclusionRules;
use code_explorer_core::storage::{
    git,
    repo_manager::{self, IndexStorage},
};

/// What the caller asked to keep out of (or back into) the walk.
#[derive(Debug, Default, Clone)]
pub struct WalkOptions {
    pub include_generated: bool,
    /// `--exclude` patterns.
    pub exclude: Vec<String>,
    /// `--include` patterns; they win over every exclusion.
    pub include: Vec<String>,
    /// `--no-default-excludes`: drop the built-in list.
    pub no_default_excludes: bool,
    /// `--max-files`: refuse a repository bigger than this. 0 disables, absent
    /// leaves the choice to the index being updated, then to the default.
    pub max_files: Option<usize>,
    /// `--include-third-party` / `--include-file` / `--exclude-file`: what the
    /// dead-code analysis does with third-party files (those a lexical hint marks).
    pub third_party: super::third_party::ThirdPartyArgs,
}

/// Candidate files `analyze` accepts unless it is told otherwise.
const DEFAULT_MAX_FILES: usize = 50_000;

/// Everything `analyze` can be asked, besides the repository and the index.
#[derive(Debug, Default)]
pub struct AnalyzeOptions {
    pub force: bool,
    pub embeddings: bool,
    pub verbose: bool,
    pub skip_git: bool,
    pub incremental: bool,
    /// Replay the options of the existing index instead of the ones below.
    pub saved_options: bool,
    pub llm_enrich: bool,
    pub llm_token_budget: Option<u64>,
    pub llm_max_symbols: Option<usize>,
    pub include_docs: Option<bool>,
    pub walk: WalkOptions,
    /// Print the outcome only, for callers that run this over and over.
    pub quiet: bool,
    /// Also write the content of `analyze.json` here, for the program that
    /// started this run: the shared file may already be the next run's.
    pub report_file: Option<std::path::PathBuf>,
}

/// The options an index was built with, read back from its `analyze.json`.
struct SavedOptions {
    walk: WalkOptions,
    include_docs: Option<bool>,
}

impl SavedOptions {
    fn load(storage: &Path) -> Option<Self> {
        let raw = std::fs::read(storage.join("analyze.json")).ok()?;
        let saved: serde_json::Value = serde_json::from_slice(&raw).ok()?;
        let options = saved.get("source_options").filter(|o| o.is_object())?;
        let arguments = &options["arguments"];
        let strings = |value: &serde_json::Value| -> Vec<String> {
            serde_json::from_value(value.clone()).unwrap_or_default()
        };
        let flag = |name: &str| arguments[name].as_bool().unwrap_or(false);
        // Version 0.2.3 did not record the command line, only the rules it led
        // to. Ask for exactly those: they then hold for every later update.
        let rules_only = arguments.is_null() && options["exclude_patterns"].is_array();
        let (exclude, include) = if rules_only {
            (&options["exclude_patterns"], &options["include_patterns"])
        } else {
            (&arguments["exclude"], &arguments["include"])
        };
        let include_third_party = flag("include_third_party")
            || options["third_party"]
                .as_str()
                .is_some_and(|args| args.contains("include_third_party: true"));
        Some(Self {
            walk: WalkOptions {
                include_generated: options["include_generated"].as_bool().unwrap_or(false),
                exclude: strings(exclude),
                include: strings(include),
                no_default_excludes: rules_only || flag("no_default_excludes"),
                // The size of an index that recorded no limit was accepted.
                max_files: Some(saved["max_files"].as_u64().unwrap_or(0) as usize),
                third_party: super::third_party::ThirdPartyArgs {
                    include_third_party,
                    include_file: strings(&options["include_file"]),
                    exclude_file: strings(&options["exclude_file"]),
                },
            },
            include_docs: options["include_docs"].as_bool(),
        })
    }
}

/// One analysis at a time per index, whatever program asks for it: two runs
/// interleaving their files could pair one graph with the other's manifest.
struct IndexLock(Option<fd_lock::RwLock<std::fs::File>>);

impl IndexLock {
    fn open(storage: &Path) -> Self {
        let path = storage.join("index.lock");
        let file = std::fs::create_dir_all(storage)
            .and_then(|()| repo_manager::ensure_external_output_not_linked(&path))
            .and_then(|()| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(&path)
            });
        // An index that cannot be written is reported by the first real write.
        Self(file.ok().map(fd_lock::RwLock::new))
    }

    /// Wait for the other analyses of this index. Without a lock, as on a file
    /// system that has none, the analysis runs as it always did.
    fn wait(&mut self) -> Option<fd_lock::RwLockWriteGuard<'_, std::fs::File>> {
        let lock = self.0.as_mut()?;
        let busy = lock
            .try_write()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::WouldBlock);
        if busy {
            eprintln!("Another analysis of this index is running; waiting for it to finish.");
        }
        lock.write().ok()
    }
}

/// Files added, modified and removed since the previous index.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
struct Changes {
    added: usize,
    modified: usize,
    removed: usize,
}

impl Changes {
    fn between(
        old: &code_explorer_ingest::manifest::FileManifest,
        new: &code_explorer_ingest::manifest::FileManifest,
    ) -> Self {
        use code_explorer_ingest::manifest::FileChange;
        let mut changes = Self::default();
        for change in code_explorer_ingest::manifest::diff_manifests(old, new) {
            match change {
                FileChange::Added(_) => changes.added += 1,
                FileChange::Modified(_) => changes.modified += 1,
                FileChange::Removed(_) => changes.removed += 1,
            }
        }
        changes
    }
}

impl WalkOptions {
    /// Merge the flags with what the repository itself declares.
    pub fn resolve(&self, repo_path: &Path) -> ExclusionRules {
        let mut rules = if self.no_default_excludes {
            ExclusionRules::none()
        } else {
            ExclusionRules::for_repo(repo_path)
        };
        rules.extend(&self.exclude, &self.include);
        rules
    }
}

pub async fn run(
    path: &str,
    index_storage: &IndexStorage,
    options: AnalyzeOptions,
) -> anyhow::Result<()> {
    let AnalyzeOptions {
        force,
        embeddings,
        verbose,
        skip_git,
        incremental,
        saved_options,
        llm_enrich,
        llm_token_budget,
        llm_max_symbols,
        mut include_docs,
        mut walk,
        quiet,
        report_file,
    } = options;
    macro_rules! say {
        ($($text:tt)*) => { if !quiet { println!($($text)*); } };
    }
    let run_start = std::time::Instant::now();
    let repo_path = Path::new(path)
        .canonicalize()
        .map_err(|error| {
            anyhow::anyhow!(
                "Cannot open repository directory '{path}': {error}. Check that the path exists and is accessible, then run `code-explorer analyze <directory>`."
            )
        })?;
    if !repo_path.is_dir() {
        anyhow::bail!(
            "Repository path '{}' is not a directory. Choose the folder containing your source files, for example: code-explorer analyze .",
            repo_path.display()
        );
    }

    say!("Indexing repository: {}", repo_path.display());
    // Refuse a `.codeexplorer` that is a link before the pipeline reads the
    // manifest or writes anything next to it.
    let storage_paths = index_storage.paths(&repo_path)?;
    repo_manager::ensure_storage_not_linked(&storage_paths.storage_path)?;
    index_storage.check_registry()?;
    if index_storage.is_external() {
        let storage = &storage_paths.storage_path;
        let csv = storage.join("csv");
        for path in [
            storage.join("analyze.json"),
            storage_paths.lbug_path.clone(),
            csv.clone(),
        ] {
            repo_manager::ensure_external_output_not_linked(&path)?;
        }
        match std::fs::read_dir(csv) {
            Ok(entries) => {
                for entry in entries {
                    let path = entry?.path();
                    if path.extension().is_some_and(|ext| ext == "csv") {
                        repo_manager::ensure_external_output_not_linked(&path)?;
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }

    // The options to replay are those of the index once other analyses are
    // done with it. Otherwise wait only when there is something to write: a
    // refused repository gets no index folder.
    let mut lock = saved_options.then(|| IndexLock::open(&storage_paths.storage_path));
    let _saved_guard = lock.as_mut().and_then(IndexLock::wait);
    if saved_options {
        if let Some(saved) = SavedOptions::load(&storage_paths.storage_path) {
            let asked = walk.max_files;
            walk = saved.walk;
            walk.max_files = asked.or(walk.max_files);
            include_docs = saved.include_docs;
        }
    }
    let max_files = walk.max_files.unwrap_or(DEFAULT_MAX_FILES);
    let exclusions = walk.resolve(&repo_path);
    let include_generated = walk.include_generated || walk.third_party.include_third_party;
    let source_options = serde_json::json!({
        "include_generated": include_generated,
        "third_party": format!("{:?}", walk.third_party),
        "include_file": walk.third_party.include_file,
        "exclude_file": walk.third_party.exclude_file,
        "exclusions": format!("{exclusions:?}"),
        "exclude_patterns": exclusions.patterns(),
        "include_patterns": exclusions.includes(),
        "include_docs": include_docs,
        "arguments": {
            "exclude": walk.exclude,
            "include": walk.include,
            "no_default_excludes": walk.no_default_excludes,
            "include_third_party": walk.third_party.include_third_party,
        },
    });
    if exclusions.is_empty() {
        say!("Exclusions:  none (--no-default-excludes)");
    } else {
        say!("Exclusions:  {}", describe(&exclusions));
    }

    // Say how big the job is *before* starting it, and refuse a job that has
    // no business running: an unbounded `analyze` that never returns teaches
    // the user nothing, and costs them an afternoon.
    let scan_start = std::time::Instant::now();
    let scan = code_explorer_ingest::phases::structure::scan_candidates(&repo_path, &exclusions)?;
    say!(
        "Candidates:  {} parseable of {} files walked ({:.2}s)",
        scan.candidates,
        scan.walked,
        scan_start.elapsed().as_secs_f64()
    );
    if max_files > 0 && scan.candidates > max_files {
        eprint!("{}", over_budget_message(&repo_path, &scan, max_files));
        anyhow::bail!(
            "{} candidate files exceeds --max-files {}",
            scan.candidates,
            max_files
        );
    }

    let mut lock = (!saved_options).then(|| IndexLock::open(&storage_paths.storage_path));
    let _guard = lock.as_mut().and_then(IndexLock::wait);
    remove_abandoned_files(&storage_paths.storage_path);
    let previous_manifest = code_explorer_ingest::manifest::load_manifest(
        &code_explorer_ingest::manifest::manifest_path(&storage_paths.storage_path),
    )
    .ok()
    .flatten();
    let previous_run: serde_json::Value =
        std::fs::read(storage_paths.storage_path.join("analyze.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();

    // Reuse an index only when both its revision and source contents still match.
    // A dirty tree, an older HEAD or an interrupted run must be refreshable
    // without requiring the caller to know about --force.
    if !force && !incremental && storage_paths.has_index() {
        let storage = &storage_paths.storage_path;
        let meta = repo_manager::load_meta(storage)?;
        let head = git::current_commit(&repo_path);
        let same_revision = meta
            .as_ref()
            .zip(head.as_ref())
            .is_some_and(|(meta, head)| meta.last_commit == *head);
        let entries =
            code_explorer_ingest::phases::structure::walk_repository_with(&repo_path, &exclusions)?;
        let mut current_manifest =
            code_explorer_ingest::manifest::build_manifest_from_entries(&entries);
        let docs =
            code_explorer_ingest::phases::docs::walk_documents_with(&repo_path, &exclusions)?;
        if include_docs.unwrap_or_else(|| {
            code_explorer_ingest::phases::docs::should_index_docs(entries.len(), docs.len())
        }) {
            code_explorer_ingest::manifest::add_documents(&mut current_manifest, &repo_path, &docs);
        }
        let same_sources = previous_manifest.as_ref().is_some_and(|old| {
            code_explorer_ingest::manifest::diff_manifests(old, &current_manifest).is_empty()
        });
        let same_options = previous_run["source_options"] == source_options;
        if same_revision && same_sources && same_options {
            say!("Repository already indexed and up-to-date.");
            return Ok(());
        }
        say!("Refreshing the existing index (revision or working tree changed).");
    }

    if incremental && !force {
        say!("Incremental parsing; repository-wide resolution and enrichment.");
    }

    // Create progress bar
    let style = ProgressStyle::default_bar()
        .template("{spinner:.green} [{elapsed_precise}] {msg}")
        .unwrap();
    let pb = ProgressBar::new_spinner();
    pb.set_style(style);
    pb.enable_steady_tick(std::time::Duration::from_millis(100));

    // Create progress channel
    let (tx, mut rx) =
        tokio::sync::mpsc::unbounded_channel::<code_explorer_core::pipeline::PipelineProgress>();

    // Spawn progress handler
    let pb_clone = pb.clone();
    let progress_handle = tokio::spawn(async move {
        while let Some(progress) = rx.recv().await {
            pb_clone.set_message(format!(
                "[{:>12}] {:.0}% {}",
                progress.phase.as_str(),
                progress.percent,
                progress.message
            ));
        }
    });

    // Build LLM enrichment config if requested
    let llm_config = if llm_enrich {
        match super::generate::load_llm_config() {
            Some(cfg) => {
                let mut enrich_cfg =
                    code_explorer_ingest::phases::llm_enrichment::LlmEnrichmentConfig {
                        base_url: cfg.base_url,
                        api_key: cfg.api_key,
                        model: cfg.model,
                        max_tokens: cfg.max_tokens,
                        reasoning_effort: cfg.reasoning_effort,
                        temperature: cfg.temperature,
                        ..Default::default()
                    };
                if let Some(budget) = llm_token_budget {
                    enrich_cfg.token_budget = budget;
                }
                if let Some(max) = llm_max_symbols {
                    enrich_cfg.max_symbols = max;
                }
                Some(enrich_cfg)
            }
            None => {
                println!("Warning: --llm-enrich requires ~/.codeexplorer/chat-config.json");
                println!("  Skipping LLM enrichment phase.");
                None
            }
        }
    } else {
        None
    };

    let llm_annotated = llm_config.is_some();
    // Run pipeline
    let options = code_explorer_ingest::pipeline::PipelineOptions {
        force,
        embeddings,
        verbose,
        skip_git,
        incremental,
        storage_path: index_storage
            .is_external()
            .then(|| storage_paths.storage_path.clone()),
        llm_enrich: llm_config,
        include_docs,
        exclusions: Some(exclusions.clone()),
        third_party: walk.third_party.policy(&repo_path)?,
        include_generated,
    };

    let result = code_explorer_ingest::pipeline::run_pipeline(&repo_path, Some(tx), options).await;

    // Wait for progress handler to finish
    let _ = progress_handle.await;
    pb.finish_and_clear();

    match result {
        Ok(result) => {
            // Prepare metadata; publish it after persistence succeeds.
            let commit = git::current_commit(&repo_path).unwrap_or_else(|| "unknown".to_string());
            let meta = repo_manager::RepoMeta {
                repo_path: repo_path.display().to_string(),
                last_commit: commit,
                indexed_at: chrono_now(),
                schema_version: None,
                stats: Some(repo_manager::RepoStats {
                    excluded_sources: result.excluded_sources.clone(),
                    files: Some(result.total_file_count),
                    nodes: Some(result.graph.node_count()),
                    edges: Some(result.graph.relationship_count()),
                    communities: Some(result.community_count),
                    processes: Some(result.process_count),
                    embeddings: None,
                    documents: Some(result.doc_stats.documents),
                    index_duration_ms: Some(result.total_duration_ms),
                }),
            };

            // Persist the detailed performance metrics (per-phase breakdown + throughput).
            {
                let secs = result.total_duration_ms as f64 / 1000.0;
                let nodes = result.graph.node_count();
                let edges = result.graph.relationship_count();
                let metrics = code_explorer_core::pipeline::types::IndexMetrics {
                    schema_version: 1,
                    tool_version: env!("CARGO_PKG_VERSION").to_string(),
                    indexed_at: meta.indexed_at.clone(),
                    total_duration_ms: result.total_duration_ms,
                    phases: result.phase_timings.clone(),
                    files: result.total_file_count,
                    nodes,
                    edges,
                    communities: result.community_count,
                    processes: result.process_count,
                    files_per_sec: if secs > 0.0 {
                        result.total_file_count as f64 / secs
                    } else {
                        0.0
                    },
                    nodes_per_sec: if secs > 0.0 { nodes as f64 / secs } else { 0.0 },
                };
                let storage = &storage_paths.storage_path;
                repo_manager::save_metrics(storage, &metrics).with_context(|| {
                    format!(
                        "Cannot write index metrics in '{}'. Restore write access or pass --storage-dir with a writable path outside the source directory.",
                        storage.display()
                    )
                })?;
            }

            // The snapshot serves the REPL, MCP and CLI queries; the CSVs serve
            // exports. Both only read the finished graph, so write them together.
            let snap_path = code_explorer_db::snapshot::snapshot_path(&storage_paths.storage_path);
            let csv_dir = storage_paths.storage_path.join("csv");
            std::fs::create_dir_all(&csv_dir)?;
            let (snapshot, csvs) = std::thread::scope(|scope| {
                let snapshot = scope.spawn(|| {
                    let start = std::time::Instant::now();
                    code_explorer_db::snapshot::save_snapshot(&result.graph, &snap_path)
                        .map(|()| start.elapsed())
                });
                let start = std::time::Instant::now();
                let csvs = code_explorer_db::csv_generator::generate_all_csvs(
                    &result.graph,
                    &repo_path,
                    &csv_dir,
                )
                .map(|_| start.elapsed());
                let snapshot = snapshot
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                (snapshot, csvs)
            });
            let snapshot = snapshot?;
            say!(
                "  Graph snapshot saved ({} bytes, {} ms)",
                std::fs::metadata(&snap_path).map(|m| m.len()).unwrap_or(0),
                snapshot.as_millis()
            );

            // Only now: a manifest newer than the graph would hide changes the
            // graph does not hold.
            code_explorer_ingest::manifest::save_manifest(
                &result.manifest,
                &code_explorer_ingest::manifest::manifest_path(&storage_paths.storage_path),
            )?;
            say!(
                "  File manifest saved ({} files)",
                result.manifest.files.len()
            );
            say!("  CSVs saved ({} ms)", csvs?.as_millis());

            // Load CSVs into KuzuDB (when the kuzu-backend feature is enabled)
            #[cfg(feature = "kuzu-backend")]
            {
                say!("  Loading into KuzuDB...");
                let mut db = code_explorer_db::adapter::DbAdapter::new_kuzu();
                db.open(&storage_paths.lbug_path)?;
                db.create_schema()?;
                db.bulk_load_csv(&csv_dir)?;
                db.close()?;
                say!("  KuzuDB loaded successfully.");
            }

            let changes = previous_manifest
                .as_ref()
                .map(|old| Changes::between(old, &result.manifest));
            let annotations_dropped =
                previous_run["llm_annotated"].as_bool() == Some(true) && !llm_annotated;
            let report = serde_json::to_vec_pretty(&serde_json::json!({
                    "parsed_files": result.parsed_files,
                    "parse_diagnostics": result.parse_diagnostics,
                    "total_files": result.total_file_count,
                    "changes": changes,
                    "max_files": max_files,
                    "llm_annotated": llm_annotated,
                    "llm_annotations_dropped": annotations_dropped,
                    "duration_ms": result.total_duration_ms,
                    "fallback_reason": result.incremental_fallback,
                    "resolution_scope": "repository",
                    "local_enrichments": result.local_enrichments,
                    "source_options": source_options
            }))?;
            write_report(&storage_paths.storage_path, &report)?;
            index_storage.register_repo(&repo_path, &meta)?;
            // Publish freshness only after all required persistence succeeds.
            repo_manager::save_meta(&storage_paths.storage_path, &meta)?;
            if let Some(path) = &report_file {
                std::fs::write(path, &report)?;
            }

            if annotations_dropped {
                eprintln!(
                    "Warning: the LLM annotations of the previous index were not kept; run `code-explorer analyze --llm-enrich` to add them again."
                );
            }
            if quiet {
                let Changes {
                    added,
                    modified,
                    removed,
                } = changes.unwrap_or_default();
                println!(
                    "Index updated in {:.1}s: {added} added, {modified} modified, {removed} removed; {} of {} files parsed.",
                    run_start.elapsed().as_secs_f64(),
                    result.parsed_files,
                    result.total_file_count
                );
                return Ok(());
            }

            // Print summary
            println!("\nIndexing complete!");
            println!("  Files:       {}", result.total_file_count);
            println!(
                "  Parsed:      {} of {} files",
                result.parsed_files, result.total_file_count
            );
            if let Some(reason) = &result.incremental_fallback {
                println!("               not only the changed files: {reason}");
            }
            if let Some(changes) = changes {
                println!(
                    "  Changes:     {} added, {} modified, {} removed since the previous index",
                    changes.added, changes.modified, changes.removed
                );
            }
            if !result.parse_diagnostics.is_empty() {
                let report_path = if index_storage.is_external() {
                    storage_paths.storage_path.join("analyze.json")
                } else {
                    std::path::PathBuf::from(".codeexplorer/analyze.json")
                };
                println!(
                    "  Parse diagnostics: {} (details in {})",
                    result.parse_diagnostics.len(),
                    report_path.display(),
                );
                for (file, reason) in result.parse_diagnostics.iter().take(10) {
                    println!("    {file}: {reason}");
                }
            }
            println!("  Nodes:       {}", result.graph.node_count());
            super::utils::warn_if_no_symbols(&result.graph);
            println!("  Edges:       {}", result.graph.relationship_count());
            if result.doc_stats.documents > 0 {
                println!(
                    "  Documents:   {} ({} headings, {} internal links)",
                    result.doc_stats.documents,
                    result.doc_stats.headings,
                    result.doc_stats.links_resolved
                );
            }
            println!("  Communities: {}", result.community_count);
            println!("  Processes:   {}", result.process_count);
            println!(
                "  Duration:    {:.2}s ({} ms)",
                result.total_duration_ms as f64 / 1000.0,
                result.total_duration_ms
            );
            if !result.phase_timings.is_empty() {
                println!("  Phase breakdown:");
                for pt in &result.phase_timings {
                    println!("    {:<18} {:>7} ms", pt.name, pt.duration_ms);
                }
            }

            println!("  Done! Run 'code-explorer mcp' to start the MCP server.");
            Ok(())
        }
        Err(e) => {
            eprintln!("Pipeline failed: {e}");
            Err(e.into())
        }
    }
}

/// Replace `analyze.json` at once: other programs read it at any time.
fn write_report(storage: &Path, report: &[u8]) -> std::io::Result<()> {
    let temporary = storage.join(format!("analyze.json.tmp.{}", std::process::id()));
    std::fs::write(&temporary, report)?;
    std::fs::rename(&temporary, storage.join("analyze.json")).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Drop the temporary files of runs that were killed. They are renamed within
/// moments when all goes well, and one of them can weigh as much as the graph.
fn remove_abandoned_files(storage: &Path) {
    const OLD: std::time::Duration = std::time::Duration::from_secs(3600);
    const OURS: [&str; 8] = [
        "graph.tmp.",
        "manifest.json.tmp.",
        "meta.json.tmp.",
        "metrics.json.tmp.",
        "analyze.json.tmp.",
        "local-enrichment.tmp.",
        "parse-cache.tmp.",
        "update.tmp.",
    ];
    for entry in std::fs::read_dir(storage).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let ours = name
            .to_str()
            .is_some_and(|name| OURS.iter().any(|prefix| name.starts_with(prefix)));
        let old = || {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some(modified.elapsed().ok()? > OLD)
        };
        if ours && old() == Some(true) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn chrono_now() -> String {
    // Produce a proper RFC 3339 / ISO 8601 timestamp like "2026-04-06T08:30:00Z".
    // The previous "Unix epoch + Z" output is not a valid date string and
    // breaks consumers (desktop registry display, JSON-driven tooling).
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The refusal: what was counted, which directories carry it, and the exact
/// command that makes the job small enough. Pure, so a test can read it.
fn over_budget_message(
    repo_path: &Path,
    scan: &code_explorer_ingest::phases::structure::CandidateScan,
    max_files: usize,
) -> String {
    use std::fmt::Write;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "\nRefusing to index {} candidate files: --max-files is {}.",
        scan.candidates, max_files
    );
    let largest = scan.largest(5);
    if !largest.is_empty() {
        let _ = writeln!(out, "\nLargest directories after exclusions:");
        for dir in largest {
            let _ = writeln!(
                out,
                "  {:<28} {:>7} parseable  {:>7} files  {:>9}",
                dir.path,
                dir.candidates,
                dir.walked,
                dir.human_bytes()
            );
        }
    }
    // A directory holding most of the repository is the repository. Telling
    // someone to exclude their own `src/` is worse than saying nothing: the
    // honest answer there is that the ceiling, not the tree, is what is wrong.
    let dominant = largest
        .first()
        .filter(|d| d.path != "." && d.candidates * 2 > scan.candidates);
    if let Some(dir) = dominant {
        let _ = writeln!(
            out,
            "\n'{}' alone holds {} of the {} candidates: that is this repository's own\nsource, not something to exclude.",
            dir.path, dir.candidates, scan.candidates
        );
    }

    let suggestion: Vec<String> = largest
        .iter()
        .filter(|d| {
            d.path != "." && d.candidates > 0 && dominant.is_none_or(|dom| dom.path != d.path)
        })
        .take(3)
        .map(|d| format!("--exclude {}", d.path))
        .collect();
    if !suggestion.is_empty() {
        let _ = writeln!(out, "\nDrop what you do not need indexed:");
        let _ = writeln!(
            out,
            "  code-explorer analyze {} {}",
            repo_path.display(),
            suggestion.join(" ")
        );
    } else if dominant.is_none() {
        let _ = writeln!(out, "\nDrop what you do not need indexed:");
        let _ = writeln!(
            out,
            "  code-explorer analyze {} --exclude <directory>",
            repo_path.display()
        );
    }
    let _ = writeln!(
        out,
        "\n{}:\n  code-explorer analyze {} --max-files {}",
        if dominant.is_some() {
            "Raise the ceiling — this repository really is that big"
        } else {
            "Or raise the ceiling deliberately"
        },
        repo_path.display(),
        scan.candidates.next_multiple_of(1000)
    );
    let _ = writeln!(out, "  (--max-files 0 removes the guard entirely.)");
    out
}

/// One line naming the rules in effect, truncated so it stays readable.
fn describe(rules: &ExclusionRules) -> String {
    const SHOWN: usize = 8;
    let mut parts: Vec<String> = rules.patterns().iter().take(SHOWN).cloned().collect();
    if rules.patterns().len() > SHOWN {
        parts.push(format!("+{} more", rules.patterns().len() - SHOWN));
    }
    let mut line = parts.join(", ");
    if !rules.includes().is_empty() {
        line.push_str(&format!(" (kept: {})", rules.includes().join(", ")));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_on_without_flags() {
        let rules = WalkOptions::default().resolve(Path::new("/nonexistent-repo"));
        assert!(rules.is_excluded("target/debug/build.rs"));
        assert!(rules.is_excluded("_archive/old.ts"));
        assert!(!rules.is_excluded("src/app.ts"));
    }

    #[test]
    fn no_default_excludes_keeps_everything_but_explicit_flags() {
        let opts = WalkOptions {
            exclude: vec!["vendor".into()],
            no_default_excludes: true,
            ..Default::default()
        };
        let rules = opts.resolve(Path::new("/nonexistent-repo"));
        assert!(!rules.is_excluded("node_modules/react/index.js"));
        assert!(rules.is_excluded("vendor/lib.php"));
    }

    #[test]
    fn extra_excludes_stack_on_the_defaults() {
        let opts = WalkOptions {
            exclude: vec!["vendor".into(), "fixtures".into()],
            ..Default::default()
        };
        let rules = opts.resolve(Path::new("/nonexistent-repo"));
        assert!(rules.is_excluded("target/debug/build.rs"));
        assert!(rules.is_excluded("vendor/lib.php"));
        assert!(rules.is_excluded("tests/fixtures/big.ts"));
    }

    #[test]
    fn include_reopens_a_default_exclusion() {
        let opts = WalkOptions {
            include: vec!["build".into()],
            ..Default::default()
        };
        let rules = opts.resolve(Path::new("/nonexistent-repo"));
        assert!(!rules.is_excluded("build/generated/app.ts"));
        assert!(rules.is_excluded("target/debug/build.rs"));
    }

    #[test]
    fn over_budget_message_names_the_cost_and_the_cure() {
        use code_explorer_ingest::phases::structure::{CandidateScan, DirTally};
        let scan = CandidateScan {
            candidates: 61_234,
            walked: 70_000,
            dirs: vec![
                DirTally {
                    path: "node_modules".into(),
                    candidates: 41_200,
                    walked: 48_000,
                    bytes: 2_200_000_000,
                },
                DirTally {
                    path: "_archive".into(),
                    candidates: 15_000,
                    walked: 15_500,
                    bytes: 14_000_000,
                },
                DirTally {
                    path: "src".into(),
                    candidates: 5_000,
                    walked: 6_000,
                    bytes: 30_000_000,
                },
                DirTally {
                    path: ".".into(),
                    candidates: 34,
                    walked: 500,
                    bytes: 900_000,
                },
            ],
        };
        let msg = over_budget_message(Path::new("/repo"), &scan, 50_000);

        assert!(msg.contains("Refusing to index 61234 candidate files"));
        assert!(msg.contains("--max-files is 50000"));
        // The five biggest directories, with their weight.
        assert!(msg.contains("node_modules"));
        assert!(msg.contains("2.0 GB"));
        assert!(msg.contains("_archive"));
        // A command that can be pasted, not advice.
        assert!(msg.contains("code-explorer analyze /repo --exclude _archive --exclude src"));
        assert!(msg.contains("--max-files 62000"));
        assert!(msg.contains("--max-files 0"));
    }

    #[test]
    fn a_dominant_directory_is_not_offered_as_a_thing_to_exclude() {
        // The real WorkflowBuilder shape: the weight is the repository's own
        // `src/`. Suggesting `--exclude src` would be worse than useless.
        use code_explorer_ingest::phases::structure::{CandidateScan, DirTally};
        let scan = CandidateScan {
            candidates: 5_525,
            walked: 7_003,
            dirs: vec![
                DirTally {
                    path: "src".into(),
                    candidates: 5_342,
                    walked: 5_394,
                    bytes: 64_000_000,
                },
                DirTally {
                    path: "e2e".into(),
                    candidates: 82,
                    walked: 106,
                    bytes: 664_000,
                },
                DirTally {
                    path: "scripts".into(),
                    candidates: 38,
                    walked: 103,
                    bytes: 621_000,
                },
            ],
        };
        let msg = over_budget_message(Path::new("/repo"), &scan, 1);

        assert!(
            msg.contains("'src' alone holds 5342 of the 5525 candidates"),
            "the message must name the dominant directory:\n{msg}"
        );
        assert!(
            !msg.contains("--exclude src"),
            "never suggest excluding it:\n{msg}"
        );
        assert!(msg.contains("--exclude e2e --exclude scripts"));
        assert!(
            msg.contains("Raise the ceiling — this repository really is that big"),
            "the honest cure here is the ceiling:\n{msg}"
        );
        assert!(msg.contains("--max-files 6000"));
    }

    #[test]
    fn over_budget_message_survives_a_repository_with_no_subdirectory() {
        use code_explorer_ingest::phases::structure::CandidateScan;
        let scan = CandidateScan {
            candidates: 10,
            walked: 10,
            dirs: Vec::new(),
        };
        let msg = over_budget_message(Path::new("/repo"), &scan, 5);
        assert!(msg.contains("--exclude <directory>"));
        assert!(!msg.contains("Largest directories"));
    }

    #[test]
    fn describe_truncates_the_long_default_list() {
        let line = describe(&ExclusionRules::with_defaults());
        assert!(line.contains("target"));
        assert!(line.contains("more"));
    }
}
