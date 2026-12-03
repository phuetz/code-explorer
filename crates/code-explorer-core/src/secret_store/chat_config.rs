//! Shared on-disk representation for the CLI, MCP and desktop chat settings.
use serde::de::DeserializeOwned;
use std::{fs, io, path::Path};

fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    let bytes = fs::read(path)?;
    Ok(serde_json::from_slice(
        bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes),
    )?)
}

#[cfg(not(windows))]
pub fn read<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    read_json(path)
}

#[cfg(not(windows))]
pub fn write(path: &Path, json: &[u8]) -> io::Result<()> {
    super::write_private_file(path, json)
}

#[cfg(windows)]
pub use windows::{read, write};

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::secret_store::{windows_dpapi, write_private_file};
    use serde::{Deserialize, Serialize};
    use serde_json::Value;
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    #[derive(Serialize, Deserialize)]
    struct ProtectedKey {
        dpapi: Vec<u8>,
    }

    fn key(config: &mut Value) -> Option<&mut Value> {
        let name = if config.get("api_key").is_some() {
            "api_key"
        } else {
            "apiKey"
        };
        config.get_mut(name)
    }

    fn has_plain_key(config: &Value) -> bool {
        config
            .get("api_key")
            .or_else(|| config.get("apiKey"))
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    }

    fn protect_key(config: &mut Value) -> io::Result<()> {
        if let Some(value) = key(config) {
            if let Some(plaintext) = value.as_str().filter(|s| !s.is_empty()) {
                let dpapi =
                    windows_dpapi::protect(plaintext.as_bytes()).map_err(io::Error::other)?;
                *value = serde_json::to_value(ProtectedKey { dpapi })?;
            }
        }
        Ok(())
    }

    fn decode<T: DeserializeOwned>(mut config: Value) -> io::Result<T> {
        if let Some(value) = key(&mut config).filter(|v| v.is_object()) {
            let protected: ProtectedKey = serde_json::from_value(value.take())?;
            let bytes = windows_dpapi::unprotect(&protected.dpapi).map_err(io::Error::other)?;
            *value = Value::String(String::from_utf8(bytes).map_err(io::Error::other)?);
        }
        Ok(serde_json::from_value(config)?)
    }

    // Both saves and legacy upgrades take this lock. Windows releases the handle
    // and removes the lock on process exit, including after a crash.
    fn with_write_lock<T>(path: &Path, op: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            super::super::prepare_private_directory(parent)?;
        }
        let mut lock = path.as_os_str().to_owned();
        lock.push(".lock");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(&lock)
            {
                Ok(_guard) => return op(),
                Err(e)
                    if (e.kind() == io::ErrorKind::AlreadyExists
                        || e.raw_os_error() == Some(32))
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub fn read<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
        let config: Value = read_json(path)?;
        if !has_plain_key(&config) {
            return decode(config);
        }
        with_write_lock(path, || {
            // A concurrent save may have replaced the legacy document.
            let mut current: Value = read_json(path)?;
            let parsed = decode(current.clone())?;
            if has_plain_key(&current) {
                protect_key(&mut current)?;
                write_private_file(path, &serde_json::to_vec_pretty(&current)?)?;
            }
            Ok(parsed)
        })
    }

    pub fn write(path: &Path, json: &[u8]) -> io::Result<()> {
        let mut config: Value = serde_json::from_slice(json)?;
        if config.get("api_key").is_some() && config.get("apiKey").is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "duplicate API key field",
            ));
        }
        protect_key(&mut config)?;
        let encoded = serde_json::to_vec_pretty(&config)?;
        with_write_lock(path, || write_private_file(path, &encoded))
    }
}
