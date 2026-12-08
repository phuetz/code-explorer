//! Filesystem boundary for desktop commands that expose repository contents.
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const MAX_SOURCE_BYTES: u64 = 1024 * 1024;

/// Paths relative to a repository that must never be returned by a source preview.
pub fn is_private_source_path(path: &Path) -> bool {
    path.components().any(|part| {
        let name = part.as_os_str();
        name.eq_ignore_ascii_case(".git")
            || name.eq_ignore_ascii_case(".codeexplorer")
            || crate::llm::is_sensitive_file(Path::new(name))
            || cfg!(windows) && name.as_encoded_bytes().contains(&b':')
    })
}

#[cfg(windows)]
fn validate_open_file(file: &std::fs::File, root: &Path) -> Result<(), String> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }
    let mut buffer = vec![0u16; 32768];
    // SAFETY: the file owns a live handle and the buffer holds `len` UTF-16 units.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    } as usize;
    if len == 0 || len >= buffer.len() {
        return Err("Cannot verify opened source path".into());
    }
    let actual = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
    let relative = actual
        .strip_prefix(root)
        .map_err(|_| "Opened file escapes repo")?;
    if is_private_source_path(relative) {
        return Err("Sensitive file access refused".into());
    }
    Ok(())
}

pub fn repo_root(path: &Path) -> Result<PathBuf, String> {
    let root = path.canonicalize().map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err("Repository root must be a directory".into());
    }
    Ok(root)
}

/// Reject sensitive names and symlinks in every component, including dangling
/// links. Only the final component may be absent when validating an output.
fn checked_path(root: &Path, path: &Path, output: bool) -> Result<PathBuf, String> {
    let relative = if path.is_absolute() {
        path.strip_prefix(root).map_err(|_| "Path escapes repo")?
    } else {
        path
    };
    let parts: Vec<_> = relative
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    if parts.is_empty() {
        return Err("Missing file path".into());
    }
    let mut candidate = root.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        let Component::Normal(name) = part else {
            return Err("Path escapes repo".into());
        };
        if crate::llm::is_sensitive_file(Path::new(name)) {
            return Err("Sensitive file access refused".into());
        }
        candidate.push(name);
        match std::fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err("Symlink access refused".into())
            }
            Ok(_) => (),
            Err(e)
                if output
                    && index + 1 == parts.len()
                    && e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(candidate)
}

pub fn read_source(
    root: &Path,
    path: &str,
    max_bytes: Option<u64>,
) -> Result<(PathBuf, String), String> {
    let input_root = root;
    let root = repo_root(input_root)?;
    let requested = Path::new(path);
    let requested = if requested.is_absolute() {
        requested
            .strip_prefix(input_root)
            .or_else(|_| requested.strip_prefix(&root))
            .map_err(|_| "Path escapes repo")?
    } else {
        requested
    };
    let path = checked_path(&root, requested, false)?;
    let file = open_checked_source(&root, &path)?;
    let cap = max_bytes.unwrap_or(MAX_SOURCE_BYTES).min(MAX_SOURCE_BYTES);
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > cap {
        return Err("Source must be a regular file of at most 1 MiB".into());
    }
    let mut content = String::new();
    file.take(cap + 1)
        .read_to_string(&mut content)
        .map_err(|e| e.to_string())?;
    if content.len() as u64 > cap {
        return Err("Source exceeds read limit".into());
    }
    Ok((path, content))
}

/// Open an already checked path inside a canonical root. Retain the handle
/// so metadata checks and the read operate on the same file.
pub fn open_checked_source(root: &Path, path: &Path) -> Result<std::fs::File, String> {
    let relative = path.strip_prefix(root).map_err(|_| "Path escapes repo")?;
    #[cfg(unix)]
    {
        let dir = crate::confined_fs::open_directory(root).map_err(|e| e.to_string())?;
        crate::confined_fs::open_beneath(&dir, relative).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    {
        let file = std::fs::File::open(root.join(relative)).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        validate_open_file(&file, root)?;
        Ok(file)
    }
}

/// Validate a documentary destination without following existing or dangling links.
pub fn output_path(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let root = repo_root(root)?;
    checked_path(&root, path, true)
}
