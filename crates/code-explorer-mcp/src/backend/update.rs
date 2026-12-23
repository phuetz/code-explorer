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
    /// Finished after every caller had been told to come back. The outcome
    /// answers the next one, unless a file changed since `inputs` was taken.
    Unclaimed {
        outcome: Outcome,
        inputs: Option<String>,
    },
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
    fn read(path: &Path, elapsed: Duration) -> Result<Self, String> {
        let raw =
            std::fs::read(path).map_err(|error| format!("the analysis left no report: {error}"))?;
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
        let unread = {
            let mut indexes = self.lock();
            match indexes.remove(&storage) {
                Some(State::Unclaimed { outcome, inputs }) => Some((outcome, inputs)),
                Some(running) => {
                    indexes.insert(storage.clone(), running);
                    None
                }
                None => None,
            }
        };
        let mut earlier = None;
        if let Some((outcome, inputs)) = unread {
            if inputs.is_some() && inputs_stamp(&repo, &storage).await == inputs {
                return outcome.map(|report| report.to_json(&name));
            }
            earlier = outcome.ok();
        }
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
        let mut outcome = earlier.map_or_else(|| Err(String::new()), Ok);
        let mut inputs = inputs_stamp(&repo, &storage).await;
        loop {
            outcome = match self.analyze(&repo, &storage).await {
                Ok(run) => Ok(run.after(outcome.ok())),
                Err(error) => Err(error),
            };
            // Files changed while the analysis ran only matter to a request
            // that came in the meantime; without one, the next will see them.
            loop {
                let asked_again = match self.lock().get_mut(&storage) {
                    Some(State::Running { again, .. }) => std::mem::take(again),
                    _ => false,
                };
                if !asked_again {
                    if self.finish(&storage, &outcome, &inputs, &publish) {
                        return;
                    }
                    continue;
                }
                let now = inputs_stamp(&repo, &storage).await;
                if now.is_none() || now != inputs {
                    inputs = now;
                    break;
                }
            }
        }
    }

    /// Give the outcome to those who wait, or keep it for the next request.
    /// False when a request arrived since the caller last looked.
    fn finish(
        &self,
        storage: &Path,
        outcome: &Outcome,
        inputs: &Option<String>,
        publish: &watch::Sender<Option<Outcome>>,
    ) -> bool {
        let mut indexes = self.lock();
        let unread = match indexes.get(storage) {
            Some(State::Running { again: true, .. }) => return false,
            Some(State::Running { waiting, .. }) => *waiting == 0,
            _ => false,
        };
        indexes.remove(storage);
        if unread {
            indexes.insert(
                storage.to_path_buf(),
                State::Unclaimed {
                    outcome: outcome.clone(),
                    inputs: inputs.clone(),
                },
            );
        }
        publish.send_replace(Some(outcome.clone()));
        true
    }

    async fn analyze(&self, repo: &Path, storage: &Path) -> Outcome {
        let start = Instant::now();
        let files = RunFiles::new(storage);
        let mut command = tokio::process::Command::new(&self.program);
        command
            .arg("analyze")
            .arg(repo)
            .args(["--incremental", "--saved-options", "--report-file"])
            .arg(&files.report)
            .env_remove("CODE_EXPLORER_STORAGE_DIR")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(files.log()?);
        if let Some(root) = &self.storage_root {
            command.arg("--storage-dir").arg(root);
        }
        // A server started by an editor has no console: do not open one.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let status = command
            .status()
            .await
            .map_err(|error| format!("cannot start the analysis: {error}"))?;
        if !status.success() {
            let said = std::fs::read(&files.log).unwrap_or_default();
            let said = String::from_utf8_lossy(&said);
            let said = said.trim();
            let skipped = said.chars().count().saturating_sub(MAX_ERROR_CHARS);
            return Err(format!(
                "the analysis failed ({}): {}",
                status,
                said.chars().skip(skipped).collect::<String>()
            ));
        }
        Report::read(&files.report, start.elapsed())
    }
}

/// Where one analysis reports and complains. Files rather than pipes: it goes on
/// after this server ended, and a write to a closed pipe would stop it.
struct RunFiles {
    report: PathBuf,
    log: PathBuf,
}

impl RunFiles {
    fn new(storage: &Path) -> Self {
        static RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let run = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let base = format!("update.tmp.{}.{run}", std::process::id());
        Self {
            report: storage.join(format!("{base}.json")),
            log: storage.join(format!("{base}.log")),
        }
    }

    fn log(&self) -> Result<Stdio, String> {
        // A leftover of an earlier server with this process number, at most.
        let _ = std::fs::remove_file(&self.report);
        let _ = std::fs::remove_file(&self.log);
        std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&self.log)
            .map(Stdio::from)
            .map_err(|error| format!("cannot write in the index folder: {error}"))
    }
}

impl Drop for RunFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.report);
        let _ = std::fs::remove_file(&self.log);
    }
}

async fn inputs_stamp(repo: &Path, storage: &Path) -> Option<String> {
    let (repo, storage) = (repo.to_path_buf(), storage.to_path_buf());
    tokio::task::spawn_blocking(move || {
        code_explorer_ingest::freshness::inputs_stamp(&repo, &storage)
    })
    .await
    .ok()
    .flatten()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A repository, its index folder, and a program that stands for the
    /// analysis: it notes that it ran, then obeys `script`.
    struct Bench {
        temp: tempfile::TempDir,
        updates: IndexUpdates,
    }

    impl Bench {
        fn new(script: &str) -> Self {
            let temp = tempfile::tempdir().unwrap();
            for folder in ["repo", "index"] {
                std::fs::create_dir(temp.path().join(folder)).unwrap();
            }
            std::fs::write(temp.path().join("repo/a.ts"), "export const a = 1;\n").unwrap();
            // What another program's analysis left there is not our result.
            std::fs::write(
                temp.path().join("index/analyze.json"),
                r#"{"changes": {"added": 99, "modified": 99, "removed": 99}}"#,
            )
            .unwrap();
            let program = temp.path().join("program");
            let text = format!("#!/bin/sh\necho run >> \"$2/../runs\"\n{script}\n");
            // Written by a child: this process then never holds a program open
            // for writing while another test starts one.
            let written = std::process::Command::new("sh")
                .args(["-c", "printf '%s' \"$1\" > \"$0\" && chmod +x \"$0\""])
                .arg(&program)
                .arg(text)
                .status()
                .unwrap();
            assert!(written.success());
            Self {
                updates: IndexUpdates::new(program, None),
                temp,
            }
        }

        async fn ask(&self, wait: Duration) -> Result<Value, String> {
            let target = Target {
                name: "repo".into(),
                repo: self.temp.path().join("repo"),
                storage: self.temp.path().join("index"),
            };
            self.updates.request(target, wait).await
        }

        /// Ask without waiting, then let the run end with nobody there.
        async fn ask_and_leave(&self) {
            let answer = self.ask(Duration::ZERO).await.unwrap();
            assert_eq!(answer["status"], "running");
            while !self
                .updates
                .lock()
                .values()
                .any(|state| matches!(state, State::Unclaimed { .. }))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }

        fn runs(&self) -> usize {
            std::fs::read_to_string(self.temp.path().join("runs"))
                .unwrap()
                .lines()
                .count()
        }
    }

    const ONE_ADDED: &str = r#"printf '{"changes": {"added": 1, "modified": 0, "removed": 0}, "parsed_files": 1, "total_files": 1}' > "$6""#;
    const LONG: Duration = Duration::from_secs(30);

    #[tokio::test]
    async fn an_unread_result_answers_until_a_file_changes() {
        let bench = Bench::new(ONE_ADDED);
        bench.ask_and_leave().await;
        let answer = bench.ask(Duration::ZERO).await.unwrap();
        assert_eq!(answer["status"], "up_to_date", "{answer}");
        assert_eq!(answer["added"], 1, "{answer}");
        assert_eq!(bench.runs(), 1);

        bench.ask_and_leave().await;
        std::fs::write(bench.temp.path().join("repo/tsconfig.json"), "{}").unwrap();
        let answer = bench.ask(LONG).await.unwrap();
        assert_eq!(answer["added"], 2, "{answer}");
        assert_eq!(bench.runs(), 3);
        let left: Vec<_> = std::fs::read_dir(bench.temp.path().join("index"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["analyze.json"]);
    }

    #[tokio::test]
    async fn an_unread_failure_is_told_once() {
        let bench = Bench::new("echo 'the disk is full' >&2; exit 3");
        bench.ask_and_leave().await;
        let error = bench.ask(Duration::ZERO).await.unwrap_err();
        assert!(error.contains("the disk is full"), "{error}");
        assert_eq!(bench.runs(), 1);
        bench.ask(LONG).await.unwrap_err();
        assert_eq!(bench.runs(), 2);
    }
}
