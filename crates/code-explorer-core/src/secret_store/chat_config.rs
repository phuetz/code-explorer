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
fn write_config(path: &Path, json: &[u8], _preserve_key: bool) -> io::Result<()> {
    super::write_private_file(path, json)
}

pub fn write(path: &Path, json: &[u8]) -> io::Result<()> {
    write_config(path, json, false)
}

/// Keep the stored Windows key only for its original provider and base URL.
pub fn write_preserving_key(path: &Path, json: &[u8]) -> io::Result<()> {
    write_config(path, json, true)
}

#[cfg(windows)]
pub use windows::read;
#[cfg(windows)]
use windows::write_config;

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::secret_store::{windows_dpapi, write_private_file};
    use serde_json::Value;
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    // Older readers ignore unknown fields and expect a string for api_key.
    const CIPHERTEXT: &str = "api_key_dpapi";

    fn key_name(config: &Value) -> &'static str {
        if config.get("apiKey").is_some() {
            "apiKey"
        } else {
            "api_key"
        }
    }

    fn plain_key(config: &Value) -> Option<&str> {
        config
            .get(key_name(config))?
            .as_str()
            .filter(|s| !s.is_empty())
    }

    fn ciphertext(config: &Value) -> Option<&Value> {
        config
            .get(CIPHERTEXT)
            .or_else(|| config.get(key_name(config))?.get("dpapi"))
    }

    fn protect_plain_key(config: &mut Value) -> io::Result<()> {
        if let Some(plaintext) = plain_key(config) {
            let bytes = windows_dpapi::protect(plaintext.as_bytes()).map_err(io::Error::other)?;
            let name = key_name(config);
            config[name] = Value::String(String::new());
            config[CIPHERTEXT] = serde_json::to_value(bytes)?;
        }
        Ok(())
    }

    fn decrypt(blob: &Value) -> io::Result<String> {
        let bytes: Vec<u8> = serde_json::from_value(blob.clone())?;
        let plaintext = windows_dpapi::unprotect(&bytes).map_err(io::Error::other)?;
        String::from_utf8(plaintext).map_err(io::Error::other)
    }

    fn decode<T: DeserializeOwned>(mut config: Value) -> io::Result<T> {
        if plain_key(&config).is_none() {
            if let Some(blob) = ciphertext(&config) {
                let key = decrypt(blob).unwrap_or_else(|_| {
                    tracing::warn!("Clé DPAPI indisponible pour ce profil. Les paramètres du chat restent disponibles.");
                    String::new()
                });
                let name = key_name(&config);
                config[name] = Value::String(key);
            }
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
        if plain_key(&config).is_none() {
            return decode(config);
        }
        // Validate the legacy document first. A failed upgrade leaves the bytes
        // untouched and the settings usable, including on read-only media.
        let parsed = decode(config.clone())?;
        let migration = with_write_lock(path, || {
            let mut current: Value = read_json(path)?;
            if current == config {
                protect_plain_key(&mut current)?;
                write_private_file(path, &serde_json::to_vec_pretty(&current)?)?;
            }
            Ok(())
        });
        if migration.is_err() {
            tracing::warn!("Migration DPAPI différée. La clé existante reste en clair dans l’ancien fichier de configuration.");
        }
        Ok(parsed)
    }

    fn base_url(config: &Value) -> Option<&str> {
        let url = config
            .get("base_url")
            .or_else(|| config.get("baseUrl"))?
            .as_str()?;
        Some(url.trim().trim_end_matches('/')).filter(|s| !s.is_empty())
    }

    fn same_endpoint(previous: &Value, next: &Value) -> bool {
        let Some(url) = base_url(previous) else {
            return false;
        };
        base_url(next) == Some(url)
            && previous["provider"]
                .as_str()
                .unwrap_or_default()
                .eq_ignore_ascii_case(next["provider"].as_str().unwrap_or_default())
    }

    fn retain_key(path: &Path, config: &mut Value) -> io::Result<()> {
        let name = key_name(config);
        config[name] = Value::String(String::new());
        let previous = match read_json::<Value>(path) {
            Ok(previous) => previous,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::InvalidData
                        | io::ErrorKind::UnexpectedEof
                ) =>
            {
                return Ok(())
            }
            Err(e) => return Err(e),
        };
        if same_endpoint(&previous, config) {
            if let Some(plaintext) = plain_key(&previous) {
                config[name] = Value::String(plaintext.to_owned());
            } else if let Some(blob) = ciphertext(&previous) {
                // Transport the original ciphertext even when this profile cannot decrypt it.
                config[CIPHERTEXT] = blob.clone();
            }
        }
        Ok(())
    }

    pub(super) fn write_config(path: &Path, json: &[u8], preserve_key: bool) -> io::Result<()> {
        let mut config: Value = serde_json::from_slice(json)?;
        let object = config.as_object_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "expected chat configuration object",
            )
        })?;
        if object.contains_key("api_key") && object.contains_key("apiKey") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "duplicate API key field",
            ));
        }
        if object
            .get("api_key")
            .or_else(|| object.get("apiKey"))
            .is_some_and(|value| !value.is_string())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a string API key",
            ));
        }
        object.remove(CIPHERTEXT);
        with_write_lock(path, || {
            if preserve_key {
                retain_key(path, &mut config)?;
            }
            if let Err(e) = protect_plain_key(&mut config) {
                if preserve_key {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput,
                        "La clé existante ne peut pas être protégée dans cette session. Utilisez un profil avec DPAPI ou choisissez « Effacer la clé enregistrée » pour enregistrer sans clé."));
                }
                return Err(e);
            }
            write_private_file(path, &serde_json::to_vec_pretty(&config)?)
        })
    }
}
