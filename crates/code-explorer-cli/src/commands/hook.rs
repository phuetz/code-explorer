//! Install and remove the post-commit hook without changing Git configuration.
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, ensure, Context, Result};
use clap::Subcommand;
use serde::{Deserialize, Serialize};

#[derive(Subcommand)]
pub enum Action {
    /// Conserver le hook post-commit et lancer l’analyse après chaque commit
    Install,
    /// Restaurer le contenu et le mode du hook précédent
    Uninstall,
    #[command(hide = true)]
    Run,
}

#[derive(Serialize, Deserialize)]
struct Installed {
    executable: String,
    previous: bool,
    created_dirs: usize,
    /// `CODE_EXPLORER_STORAGE_DIR` at installation. The program that commits,
    /// often an editor, does not always have it in its own environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    storage_dir: Option<String>,
}

const STORAGE_DIR: &str = "CODE_EXPLORER_STORAGE_DIR";

fn storage_dir() -> Result<Option<String>> {
    std::env::var_os(STORAGE_DIR)
        .filter(|value| !value.is_empty())
        .map(|value| {
            std::path::absolute(&value)?
                .into_os_string()
                .into_string()
                .map_err(|_| anyhow::anyhow!("{STORAGE_DIR} requires a UTF-8 path"))
        })
        .transpose()
}

impl Installed {
    fn script(&self) -> String {
        let quoted = format!("'{}'", self.executable.replace('\'', "'\\''"));
        include_str!("post-commit.sh").replace("__CODE_EXPLORER_EXE__", &quoted)
    }
}

fn git_path(args: &[&str]) -> Result<PathBuf> {
    let output = Command::new("git")
        .arg("rev-parse")
        .arg("--path-format=absolute")
        .args(args)
        .output()?;
    ensure!(
        output.status.success(),
        "git rev-parse: {}",
        String::from_utf8_lossy(&output.stderr).trim_end()
    );
    let path = String::from_utf8(output.stdout)?;
    Ok(PathBuf::from(path.trim_end_matches(['\r', '\n'])))
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

struct Hooks {
    dir: PathBuf,
    hook: PathBuf,
    original: PathBuf,
    state: PathBuf,
}

impl Hooks {
    fn discover() -> Result<Self> {
        let root = git_path(&["--show-toplevel"])?.canonicalize()?;
        let git_dir = git_path(&["--git-common-dir"])?.canonicalize()?;
        let dir = git_path(&["--git-path", "hooks"])?;
        // A shared system or user-wide core.hooksPath belongs to other repos too.
        let ancestor = dir
            .ancestors()
            .find(|p| p.exists())
            .context("No hooks directory ancestor")?;
        let resolved = ancestor.canonicalize()?.join(dir.strip_prefix(ancestor)?);
        ensure!(
            resolved.starts_with(&root) || resolved.starts_with(&git_dir),
            "The configured hooks directory is outside this repository: {}",
            dir.display()
        );
        Ok(Self {
            hook: dir.join("post-commit"),
            original: dir.join("post-commit.code-explorer-original"),
            state: dir.join("post-commit.code-explorer"),
            dir,
        })
    }

    fn installed(&self) -> Result<Installed> {
        let info: Installed = serde_json::from_slice(&fs::read(self.state.join("install.json"))?)?;
        ensure!(
            fs::read(&self.hook)? == info.script().as_bytes(),
            "The installed hook has been edited. Preserve your changes before uninstalling."
        );
        ensure!(
            exists(&self.original)? == info.previous,
            "Saved post-commit hook state has changed"
        );
        Ok(info)
    }

    fn install(&self, created_dirs: usize) -> Result<()> {
        if exists(&self.state)? {
            let mut info = self.installed()?;
            let storage_dir = storage_dir()?;
            if info.storage_dir != storage_dir {
                info.storage_dir = storage_dir;
                // A hook running now may be reading the record.
                let mut record = tempfile::NamedTempFile::new_in(&self.state)?;
                record.write_all(&serde_json::to_vec(&info)?)?;
                record.persist(self.state.join("install.json"))?;
            }
            return Ok(());
        }
        ensure!(
            !exists(&self.original)?,
            "Reserved hook backup already exists"
        );
        let previous = exists(&self.hook)?;
        if previous {
            let kind = fs::symlink_metadata(&self.hook)?.file_type();
            ensure!(
                kind.is_file() || kind.is_symlink(),
                "Expected an ordinary hook or a symlink"
            );
        }
        let exe = std::env::current_exe()?;
        let mut executable = exe
            .to_str()
            .context("Git hook requires a UTF-8 executable path")?
            .to_owned();
        if cfg!(windows) {
            executable = executable.trim_start_matches(r"\\?\").replace('\\', "/");
            if let Some(unc) = executable.strip_prefix("UNC/") {
                executable = format!("//{unc}");
            }
        }
        let info = Installed {
            executable,
            previous,
            created_dirs,
            storage_dir: storage_dir()?,
        };
        let mut script = tempfile::NamedTempFile::new_in(&self.dir)?;
        script.write_all(info.script().as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            script
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))?;
        }

        let state = tempfile::tempdir_in(&self.dir)?;
        fs::write(
            state.path().join("install.json"),
            serde_json::to_vec(&info)?,
        )?;
        fs::File::create(state.path().join("worker.lock"))?;
        fs::rename(state.path(), &self.state)?;
        let result = (|| -> Result<()> {
            if previous {
                fs::rename(&self.hook, &self.original)?;
            }
            if let Err(e) = script.persist_noclobber(&self.hook) {
                if previous {
                    fs::rename(&self.original, &self.hook)?;
                }
                return Err(e.into());
            }
            Ok(())
        })();
        if result.is_err() {
            fs::remove_dir_all(&self.state)?;
        }
        result
    }

    fn worker_lock(&self) -> Result<fd_lock::RwLock<fs::File>> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.state.join("worker.lock"))?;
        Ok(fd_lock::RwLock::new(file))
    }

    fn analyze(&self) -> Result<()> {
        // Concurrent commits serialize only their background workers.
        let mut worker = self.worker_lock()?;
        let _guard = worker.write()?;
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args(["analyze", "--incremental", "--saved-options"])
            .stdout(Stdio::null());
        let info: Installed = serde_json::from_slice(&fs::read(self.state.join("install.json"))?)?;
        if let Some(dir) = storage_dir()?.or(info.storage_dir) {
            command.env(STORAGE_DIR, dir);
        }
        let status = command.status()?;
        ensure!(
            status.success(),
            "code-explorer analyze --incremental returned {status}"
        );
        Ok(())
    }

    fn uninstall(&self) -> Result<usize> {
        if !exists(&self.state)? {
            return Ok(0);
        }
        let info = self.installed()?;
        let mut worker = self.worker_lock()?;
        let guard = worker.write()?;
        if info.previous {
            fs::rename(&self.original, &self.hook)?;
        } else {
            fs::remove_file(&self.hook)?;
        }
        drop(guard);
        drop(worker);
        // Only remove files created by this installation.
        for name in ["analysis.log", "worker.lock", "install.json"] {
            let file = self.state.join(name);
            if exists(&file)? {
                fs::remove_file(file)?;
            }
        }
        fs::remove_dir(&self.state)?;
        Ok(info.created_dirs)
    }
}

pub fn run(action: Action) -> Result<()> {
    let hooks = Hooks::discover()?;
    if matches!(action, Action::Run) {
        return hooks.analyze();
    }
    code_explorer_core::storage::repo_manager::check_deletion_path(&hooks.state)?;
    let missing = hooks.dir.ancestors().take_while(|p| !p.exists()).count();
    if missing > 0 && matches!(action, Action::Uninstall) {
        return Ok(());
    }
    fs::create_dir_all(&hooks.dir)?;
    let lock = tempfile::Builder::new()
        .prefix("post-commit.code-explorer-lock")
        .rand_bytes(0)
        .tempfile_in(&hooks.dir)
        .context("Another hook installation is in progress or its lock remains")?;
    let cleanup = match action {
        Action::Install => {
            hooks.install(missing)?;
            println!(
                "Installed {}. Background diagnostics: {}",
                hooks.hook.display(),
                hooks.state.join("analysis.log").display()
            );
            0
        }
        Action::Uninstall => {
            let created = hooks.uninstall()?;
            println!("Restored post-commit hook state.");
            created
        }
        Action::Run => unreachable!(),
    };
    drop(lock);
    for dir in hooks.dir.ancestors().take(cleanup) {
        match fs::remove_dir(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty => break,
            Err(e) => bail!(e),
        }
    }
    Ok(())
}
