use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

/// Only the native folder picker grants a root. IPC-supplied paths never do.
#[derive(Default)]
pub(crate) struct VaultAccess(Mutex<Option<PathBuf>>);
impl VaultAccess {
    pub(crate) fn authorize(&self, path: &Path) -> Result<PathBuf, String> {
        let root = path.canonicalize().map_err(|e| e.to_string())?;
        if !root.is_dir() {
            return Err("Vault must be a directory".into());
        }
        *self.0.lock().map_err(|e| e.to_string())? = Some(root.clone());
        Ok(root)
    }
    pub(crate) fn require(&self, requested: &str) -> Result<PathBuf, String> {
        let selected = self
            .0
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .ok_or("Select a vault with the native folder picker first")?;
        let root = Path::new(requested)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if root != selected {
            return Err("Vault path was not authorized by the folder picker".into());
        }
        Ok(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ipc_cannot_choose_or_replace_the_authorized_root() {
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        let other = here.parent().unwrap();
        let vault = VaultAccess::default();
        assert!(vault.require(here.to_str().unwrap()).is_err());
        vault.authorize(&here).unwrap();
        assert!(vault.require(here.to_str().unwrap()).is_ok());
        assert!(vault.require(other.to_str().unwrap()).is_err());
    }
}
