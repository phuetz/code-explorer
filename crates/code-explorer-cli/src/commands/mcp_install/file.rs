use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use serde::Serialize;

#[derive(Serialize)]
pub struct Edit {
    pub path: PathBuf,
    pub content: String,
    pub changed: bool,
    #[serde(skip)]
    previous: Option<String>,
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(err) if err.kind() == ErrorKind::NotFound && fs::symlink_metadata(path).is_err() => {
            Ok(None)
        }
        Err(err) => Err(err.into()),
    }
}

fn atomic_write(path: &Path, contents: &str, permissions: Option<fs::Permissions>) -> Result<()> {
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing parent directory")?)?;
    temp.write_all(contents.as_bytes())?;
    if let Some(mode) = permissions {
        temp.as_file().set_permissions(mode)?;
    }
    temp.persist(path)?;
    Ok(())
}

/// Keep every existing backup, including one created concurrently.
fn backup_without_overwrite(
    path: &Path,
    contents: &str,
    permissions: Option<fs::Permissions>,
) -> Result<()> {
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing parent directory")?)?;
    temp.write_all(contents.as_bytes())?;
    if let Some(mode) = permissions {
        temp.as_file().set_permissions(mode)?;
    }
    let mut suffix = 0usize;
    loop {
        let mut name = path.as_os_str().to_owned();
        name.push(".bak");
        if suffix > 0 {
            name.push(format!(".{suffix}"));
        }
        match temp.persist_noclobber(Path::new(&name)) {
            Ok(_) => return Ok(()),
            Err(err) if err.error.kind() == ErrorKind::AlreadyExists => {
                temp = err.file;
                suffix = suffix.checked_add(1).context("Too many existing backups")?;
            }
            Err(err) => return Err(err.into()),
        }
    }
}

impl Edit {
    pub fn plan(
        path: PathBuf,
        render: impl FnOnce(Option<&str>) -> Result<String>,
    ) -> Result<Self> {
        let previous = read(&path).with_context(|| format!("Reading {}", path.display()))?;
        let content = render(previous.as_deref())
            .with_context(|| format!("Configuring {}", path.display()))?;
        Ok(Self {
            changed: previous.as_ref() != Some(&content),
            path,
            previous,
            content,
        })
    }

    pub fn apply(&self) -> Result<()> {
        if !self.changed {
            return Ok(());
        }
        let path = &self.path;
        let dir = path.parent().context("Missing parent directory")?;
        fs::create_dir_all(dir)?;
        // Serialize installers that plan the same file. Drop removes the lock.
        let mut lock_name = OsString::from(path.file_name().context("Missing file name")?);
        lock_name.push(".code-explorer-lock");
        let _lock = tempfile::Builder::new()
            .prefix(&lock_name)
            .rand_bytes(0)
            .tempfile_in(dir)
            .with_context(|| format!("Acquiring configuration lock for {}", path.display()))?;
        let current = read(path)?;
        if current.as_ref() == Some(&self.content) {
            return Ok(());
        }
        ensure!(
            current == self.previous,
            "{} changed during installation; retry",
            path.display()
        );

        let mut destination = path.clone();
        let mut permissions = None;
        if let Some(original) = &current {
            destination = fs::canonicalize(path)?;
            let mode = fs::metadata(&destination)?.permissions();
            ensure!(!mode.readonly(), "{} is read-only", destination.display());
            permissions = Some(mode);
            backup_without_overwrite(path, original, permissions.clone())?;
        }
        atomic_write(&destination, &self.content, permissions)
    }
}
