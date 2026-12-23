//! `update_index`: bring the index of a registered repository up to date.
//!
//! The work runs in a child process, the same `code-explorer analyze` a user
//! would type. The memory an analysis needs is given back when it ends, a crash
//! in a parser cannot take the server down, and other requests are answered
//! from the previous graph in the meantime. An update goes on after the session
//! that asked for it. The analysis itself holds the lock that keeps two programs
//! from writing one index together.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::watch;

/// Common clients drop a call after sixty seconds.
pub const DEFAULT_WAIT_SECONDS: u64 = 45;
pub const MAX_WAIT_SECONDS: u64 = 600;
/// What a failing analysis may say in an error message.
const MAX_ERROR_CHARS: usize = 2000;

type Outcome = Result<Report, String>;

/// Runs index updates, at most one at a time for each index.
#[derive(Clone)]
pub struct IndexUpdates {
    /// The `code-explorer` program.
    program: PathBuf,
    /// Root given by `--storage-dir`, when indexes live outside repositories.
    storage_root: Option<PathBuf>,
    indexes: Arc<Mutex<HashMap<PathBuf, State>>>,
}

enum State {
    Running {
        since: Instant,
        outcome: watch::Receiver<Option<Outcome>>,
        waiting: usize,
        /// Asked again since the current run started: files edited after it
        /// read them may be what that request is about.
        again: bool,
    },
    /// Finished after every caller had been told to come back.
    Unclaimed(Report),
}

/// What changed, summed over the runs that served one request.
#[derive(Clone, Default)]
struct Report {
    added: u64,
    modified: u64,
    removed: u64,
    parsed: u64,
    total: u64,
    seconds: f64,
    full_parse_reason: Option<String>,
    annotations_dropped: bool,
}

pub struct Target {
    pub name: String,
    pub repo: PathBuf,
    pub storage: PathBuf,
}

impl Report {
    fn read(storage: &Path, elapsed: Duration) -> Result<Self, String> {
        let raw = std::fs::read(storage.join("analyze.json"))
            .map_err(|error| format!("the analysis left no report: {error}"))?;
        let run: Value = serde_json::from_slice(&raw)
            .map_err(|error| format!("the report of the analysis is unreadable: {error}"))?;
        let count = |value: &Value| value.as_u64().unwrap_or_default();
        let mut report = Self {
            added: count(&run["changes"]["added"]),
            modified: count(&run["changes"]["modified"]),
            removed: count(&run["changes"]["removed"]),
            parsed: count(&run["parsed_files"]),
            total: count(&run["total_files"]),
            seconds: elapsed.as_secs_f64(),
            full_parse_reason: run["fallback_reason"].as_str().map(str::to_string),
            annotations_dropped: run["llm_annotations_dropped"].as_bool() == Some(true),
        };
        if run["changes"].is_null() {
            report.added = report.total;
            report
                .full_parse_reason
                .get_or_insert_with(|| "the index held no file list to compare with".into());
        }
        Ok(report)
    }

    fn after(self, earlier: Option<Self>) -> Self {
        let Some(earlier) = earlier else {
            return self;
        };
        Self {
            added: earlier.added + self.added,
            modified: earlier.modified + self.modified,
            removed: earlier.removed + self.removed,
            parsed: earlier.parsed + self.parsed,
            total: self.total,
            seconds: earlier.seconds + self.seconds,
            full_parse_reason: self.full_parse_reason.or(earlier.full_parse_reason),
            annotations_dropped: self.annotations_dropped || earlier.annotations_dropped,
        }
    }

    fn to_json(&self, repo: &str) -> Value {
        let mut answer = json!({
            "status": "up_to_date",
            "repo": repo,
            "added": self.added,
            "modified": self.modified,
            "removed": self.removed,
            "filesParsed": self.parsed,
            "filesTotal": self.total,
            "seconds": (self.seconds * 10.0).round() / 10.0,
            "fullParseReason": self.full_parse_reason,
        });
        if self.annotations_dropped {
            answer["warning"] = json!(
                "The LLM annotations of the previous index were not kept. `code-explorer analyze --llm-enrich` adds them again."
            );
        }
        answer
    }
}

/// Counts a caller as waiting for one run until it leaves, however it leaves.
struct Waiting<'a> {
    updates: &'a IndexUpdates,
    index: &'a Path,
    run: watch::Receiver<Option<Outcome>>,
    left: bool,
}

impl Waiting<'_> {
    /// Stop waiting. The run publishes its outcome under the same lock: either
    /// it is here already, or the run will see that nobody waits for it.
    fn leave(&mut self) -> Option<Outcome> {
        let mut indexes = self.updates.lock();
        if let Some(State::Running {
            waiting, outcome, ..
        }) = indexes.get_mut(self.index)
        {
            if !self.left && outcome.same_channel(&self.run) {
                *waiting = waiting.saturating_sub(1);
            }
        }
        self.left = true;
        self.run.borrow().clone()
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.leave();
    }
}

impl IndexUpdates {
    pub fn new(program: PathBuf, storage_root: Option<PathBuf>) -> Self {
        Self {
            program,
            storage_root,
            indexes: Arc::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<PathBuf, State>> {
        self.indexes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Update `target`, or join the update already running for it, and answer
    /// within `wait` whether it has finished or not.
    pub async fn request(&self, target: Target, wait: Duration) -> Result<Value, String> {
        let Target {
            name,
            repo,
            storage,
        } = target;
        let (since, mut outcome) = {
            let mut indexes = self.lock();
            if let Some(State::Running {
                since,
                outcome,
                waiting,
                again,
            }) = indexes.get_mut(&storage)
            {
                *again = true;
                *waiting += 1;
                (*since, outcome.clone())
            } else {
                let earlier = match indexes.remove(&storage) {
                    Some(State::Unclaimed(report)) => Some(report),
                    _ => None,
                };
                let (publish, outcome) = watch::channel(None);
                let since = Instant::now();
                indexes.insert(
                    storage.clone(),
                    State::Running {
                        since,
                        outcome: outcome.clone(),
                        waiting: 1,
                        again: false,
                    },
                );
                let worker = self.clone();
                let (repo, storage) = (repo.clone(), storage.clone());
                tokio::spawn(async move { worker.run(repo, storage, earlier, publish).await });
                (since, outcome)
            }
        };
        let mut waiting = Waiting {
            updates: self,
            index: &storage,
            run: outcome.clone(),
            left: false,
        };
        let finished = match tokio::time::timeout(wait, outcome.wait_for(Option::is_some)).await {
            Ok(Ok(outcome)) => outcome.clone(),
            Ok(Err(_)) => {
                // Its task died: do not let later requests wait for it.
                let mut indexes = self.lock();
                if matches!(indexes.get(&storage), Some(State::Running { outcome, .. })
                    if outcome.same_channel(&waiting.run))
                {
                    indexes.remove(&storage);
                }
                Some(Err("the update stopped before giving its result".into()))
            }
            Err(_) => waiting.leave(),
        };
        drop(waiting);
        match finished {
            Some(Ok(report)) => Ok(report.to_json(&name)),
            Some(Err(error)) => Err(error),
            None => Ok(json!({
                "status": "running",
                "repo": name,
                "seconds": since.elapsed().as_secs(),
                "next": "The update goes on. Call update_index again to get its result; until then the other tools answer from the previous index.",
            })),
        }
    }

    async fn run(
        self,
        repo: PathBuf,
        storage: PathBuf,
        earlier: Option<Report>,
        publish: watch::Sender<Option<Outcome>>,
    ) {
        let mut report = earlier;
        // A result nobody has read yet still answers when no file moved since.
        let mut due = report.is_none() || sources_changed(&repo, &storage).await;
        loop {
            if due {
                match self.analyze(&repo, &storage).await {
                    Ok(run) => report = Some(run.after(report.take())),
                    Err(error) => {
                        let mut indexes = self.lock();
                        indexes.remove(&storage);
                        publish.send_replace(Some(Err(error)));
                        return;
                    }
                }
            }
            {
                let mut indexes = self.lock();
                match indexes.get_mut(&storage) {
                    Some(State::Running { again, .. }) if *again => *again = false,
                    state => {
                        let unread = matches!(state, Some(State::Running { waiting: 0, .. }));
                        indexes.remove(&storage);
                        let report = report.unwrap_or_default();
                        if unread {
                            indexes.insert(storage, State::Unclaimed(report.clone()));
                        }
                        publish.send_replace(Some(Ok(report)));
                        return;
                    }
                }
            }
            due = sources_changed(&repo, &storage).await;
        }
    }

    async fn analyze(&self, repo: &Path, storage: &Path) -> Outcome {
        let start = Instant::now();
        let mut command = tokio::process::Command::new(&self.program);
        command
            .arg("analyze")
            .arg(repo)
            .args(["--incremental", "--saved-options"])
            .env_remove("CODE_EXPLORER_STORAGE_DIR")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(root) = &self.storage_root {
            command.arg("--storage-dir").arg(root);
        }
        // A server started by an editor has no console: do not open one.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let output = command
            .output()
            .await
            .map_err(|error| format!("cannot start the analysis: {error}"))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = said.trim();
            let skipped = said.chars().count().saturating_sub(MAX_ERROR_CHARS);
            return Err(format!(
                "the analysis failed ({}): {}",
                output.status,
                said.chars().skip(skipped).collect::<String>()
            ));
        }
        Report::read(storage, start.elapsed())
    }
}

/// Unknown counts as changed: one analysis too many costs only time.
async fn sources_changed(repo: &Path, storage: &Path) -> bool {
    let (repo, storage) = (repo.to_path_buf(), storage.to_path_buf());
    tokio::task::spawn_blocking(move || {
        code_explorer_ingest::freshness::indexed_sources_changed_in(
            &repo,
            &storage,
            &mut Default::default(),
        )
    })
    .await
    .unwrap_or(true)
}
