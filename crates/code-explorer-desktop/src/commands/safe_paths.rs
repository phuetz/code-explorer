//! Shared filesystem boundary for desktop exports and source reads.
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

/// Resolve a destination without creating anything. Reject links at every
/// existing component, including the destination, and all parent traversal.
pub(crate) fn confined_path(root: &Path, requested: &Path) -> Result<PathBuf, String> {
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    let relative = if requested.is_absolute() {
        requested
            .strip_prefix(&canonical_root)
            .or_else(|_| requested.strip_prefix(root))
            .map_err(|_| "Output must be inside the storage directory".to_string())?
    } else {
        requested
    };
    let mut result = canonical_root;
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err("Invalid output path component".into());
        };
        result.push(name);
        match fs::symlink_metadata(&result) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err("Linked output paths are not allowed".into())
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(result)
}

pub(crate) fn prepare_file(root: &Path, requested: &Path) -> Result<PathBuf, String> {
    let path = confined_path(root, requested)?;
    let parent = path.parent().ok_or("Output has no parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    confined_path(root, &path)
}

pub(crate) fn read_source(root: &Path, requested: &Path) -> Result<String, String> {
    use code_explorer_core::llm::is_sensitive_file;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let path = root
        .join(requested)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !path.starts_with(&root) || is_sensitive_file(requested) || is_sensitive_file(&path) {
        return Err("Access denied: sensitive file or path outside repository".into());
    }
    const LIMIT: u64 = 1_048_576;
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Source must be a regular file".into());
    }
    let mut data = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > LIMIT {
        return Err("Source exceeds 1 MiB read limit".into());
    }
    String::from_utf8(data).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_traversal_without_side_effects() {
        let root = tempfile::tempdir().unwrap();
        assert!(prepare_file(root.path(), Path::new("new/../../escape/file")).is_err());
        assert!(!root.path().join("new").exists());
        assert!(prepare_file(root.path(), Path::new("nested/file.json")).is_ok());
    }
    #[cfg(unix)]
    #[test]
    fn rejects_linked_directory_and_file_and_sensitive_alias() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), root.path().join("linked")).unwrap();
        assert!(prepare_file(root.path(), Path::new("linked/new/file")).is_err());
        assert!(!outside.path().join("new").exists());
        std::fs::write(root.path().join(".env"), "synthetic").unwrap();
        symlink(root.path().join(".env"), root.path().join("alias.rs")).unwrap();
        assert!(read_source(root.path(), Path::new("alias.rs")).is_err());
        assert!(prepare_file(root.path(), Path::new("alias.rs")).is_err());
    }
}
