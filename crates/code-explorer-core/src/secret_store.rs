//! Small cross-platform helper for secrets persisted by Code Explorer.
//!
//! On Windows, payloads are protected with DPAPI so the cached ChatGPT OAuth
//! tokens are bound to the current Windows user. On other platforms this module
//! deliberately leaves bytes unchanged; callers should still set restrictive
//! file permissions.

use thiserror::Error;
pub mod chat_config;

#[derive(Debug, Error)]
pub enum SecretStoreError {
    #[cfg(windows)]
    #[error("Windows DPAPI failed: {0}")]
    WindowsDpapi(#[source] std::io::Error),
    #[cfg(windows)]
    #[error("Windows DPAPI : accès refusé (code 5). Le stockage protégé est indisponible dans cette session (notamment SSH ou service non interactif). Relancez Code Explorer dans une session Windows interactive du même utilisateur, avec son profil chargé, puis exécutez `code-explorer doctor --secrets`. Si le refus persiste, faites vérifier les droits du profil par l'administrateur. Aucun secret n'a été enregistré en clair ; la protection DPAPI reste obligatoire. Détail : {0}")]
    WindowsDpapiAccessDenied(#[source] std::io::Error),
}

#[cfg(windows)]
impl From<std::io::Error> for SecretStoreError {
    fn from(error: std::io::Error) -> Self {
        if error.raw_os_error() == Some(5) {
            Self::WindowsDpapiAccessDenied(error)
        } else {
            Self::WindowsDpapi(error)
        }
    }
}

#[cfg(windows)]
const DPAPI_MAGIC: &[u8] = b"CODE-EXPLORER-DPAPI-V1\n";

/// Encode a secret payload for disk storage.
pub fn encode_secret_for_storage(plaintext: &[u8]) -> Result<Vec<u8>, SecretStoreError> {
    #[cfg(windows)]
    {
        let encrypted = windows_dpapi::protect(plaintext)?;
        let mut stored = Vec::with_capacity(DPAPI_MAGIC.len() + encrypted.len());
        stored.extend_from_slice(DPAPI_MAGIC);
        stored.extend_from_slice(&encrypted);
        Ok(stored)
    }

    #[cfg(not(windows))]
    {
        Ok(plaintext.to_vec())
    }
}

/// Decode a secret payload read from disk.
///
/// Windows keeps backward compatibility with the old plaintext JSON file:
/// payloads without the DPAPI magic prefix are returned unchanged so callers can
/// parse and immediately re-save them encrypted.
pub fn decode_secret_from_storage(stored: &[u8]) -> Result<Vec<u8>, SecretStoreError> {
    #[cfg(windows)]
    {
        if let Some(encrypted) = stored.strip_prefix(DPAPI_MAGIC) {
            return windows_dpapi::unprotect(encrypted);
        }
        Ok(stored.to_vec())
    }

    #[cfg(not(windows))]
    {
        Ok(stored.to_vec())
    }
}

/// Whether a loaded payload should be rewritten through
/// [`encode_secret_for_storage`] after successful parsing.
pub fn secret_payload_needs_migration(stored: &[u8]) -> bool {
    #[cfg(windows)]
    {
        !stored.starts_with(DPAPI_MAGIC)
    }

    #[cfg(not(windows))]
    {
        let _ = stored;
        false
    }
}

/// Compare two secrets (HTTP auth tokens) without stopping at the first
/// differing byte, so response time does not reveal how much of a guess matched.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

/// A fresh 256-bit HTTP session secret, encoded for a Bearer header.
pub fn generate_http_token() -> String {
    rand::random::<[u8; 32]>()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Create `path` and any missing parents, restricting the directories this
/// call creates to the owner (`0700` on Unix). Directories that already exist
/// keep their current mode.
pub fn create_private_dir_all(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
    }

    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

fn prepare_private_directory(path: &std::path::Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let created = create_private_dir_all(path);
    if path.is_symlink() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Le dossier de configuration est un lien symbolique. Remplacez ce lien par un dossier réel et privé, puis réessayez.",
        ));
    }
    created?;
    if !std::fs::symlink_metadata(path)?.is_dir() {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "Le stockage des secrets nécessite un dossier réel et privé.",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        let directory = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        let metadata = directory.metadata()?;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o1000 != 0 {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "a secret requires a private directory owned by this user",
            ));
        }
        directory.set_permissions(std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The OAuth cache lives one level below the application storage root. Secure
/// that root before creating or replacing anything under its auth directory.
pub fn write_private_auth_file(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    let root = path
        .parent()
        .and_then(std::path::Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "missing auth storage root",
            )
        })?;
    prepare_private_directory(root)?;
    write_private_file(path, contents)
}

/// Atomically replace a secret file without following a target symlink.
/// The parent is owner-only (0700), the new inode is 0600, and failed writes
/// remove their temporary file. Existing hard links keep the previous bytes.
pub fn write_private_file(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "secret path needs a file name"))?;
    prepare_private_directory(parent)?;
    let check_target = || -> std::io::Result<()> {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if !meta.file_type().is_file() => Err(Error::new(
                ErrorKind::PermissionDenied,
                "refusing a symlink or non-regular secret target",
            )),
            Ok(_) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    };
    check_target()?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&temporary)?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let cleanup = Cleanup(temporary);
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    check_target()?;
    std::fs::rename(&cleanup.0, path)?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(windows)]
mod windows_dpapi {
    use super::SecretStoreError;
    use std::ffi::c_void;
    use std::ptr;
    use std::slice;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    #[link(name = "Crypt32")]
    extern "system" {
        fn CryptProtectData(
            p_data_in: *mut DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *mut DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            p_data_in: *mut DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *mut DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "Kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    pub fn protect(plaintext: &[u8]) -> Result<Vec<u8>, SecretStoreError> {
        let mut input = blob_from_slice(plaintext);
        let mut output = empty_blob();
        let ok = unsafe {
            CryptProtectData(
                &mut input,
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        blob_result(ok, output)
    }

    pub fn unprotect(encrypted: &[u8]) -> Result<Vec<u8>, SecretStoreError> {
        let mut input = blob_from_slice(encrypted);
        let mut output = empty_blob();
        let ok = unsafe {
            CryptUnprotectData(
                &mut input,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        blob_result(ok, output)
    }

    fn blob_from_slice(bytes: &[u8]) -> DataBlob {
        DataBlob {
            cb_data: bytes.len().try_into().unwrap_or(u32::MAX),
            pb_data: if bytes.is_empty() {
                ptr::null_mut()
            } else {
                bytes.as_ptr() as *mut u8
            },
        }
    }

    fn empty_blob() -> DataBlob {
        DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        }
    }

    fn blob_result(ok: i32, output: DataBlob) -> Result<Vec<u8>, SecretStoreError> {
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let bytes = if output.pb_data.is_null() || output.cb_data == 0 {
            Vec::new()
        } else {
            unsafe { slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec() }
        };
        if !output.pb_data.is_null() {
            unsafe {
                LocalFree(output.pb_data as *mut c_void);
            }
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_for_storage_test(payload: &[u8]) -> Option<Vec<u8>> {
        let encoded = encode_secret_for_storage(payload);
        // The Windows test runner can opt in after independently confirming
        // that CurrentUser DPAPI denies access in its logon session.
        #[cfg(windows)]
        if std::env::var("CODE_EXPLORER_TEST_EXPECT_DPAPI_ACCESS_DENIED").as_deref() == Ok("1") {
            let error = encoded.expect_err("expected DPAPI to deny access in this test session");
            assert!(
                matches!(&error, SecretStoreError::WindowsDpapiAccessDenied(source)
                    if source.raw_os_error() == Some(5)),
                "expected DPAPI access denied (OS code 5), got {error:?}"
            );
            return None;
        }
        Some(encoded.expect("secret encoding failed"))
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_access_denied_is_actionable_and_keeps_the_os_error() {
        let error = SecretStoreError::from(std::io::Error::from_raw_os_error(5));
        assert!(matches!(
            error,
            SecretStoreError::WindowsDpapiAccessDenied(_)
        ));
        let message = error.to_string();
        assert!(message.contains("code 5"));
        assert!(message.contains("session Windows interactive"));
        assert!(message.contains("doctor --secrets"));
        assert!(message.contains("protection DPAPI reste obligatoire"));
        assert!(std::error::Error::source(&error).is_some());
        assert!(matches!(
            SecretStoreError::from(std::io::Error::from_raw_os_error(13)),
            SecretStoreError::WindowsDpapi(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_secret_file_is_always_refused() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir =
            std::env::temp_dir().join(format!("ce-core-symlink-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.json");
        std::fs::write(&target, "OLD").unwrap();
        let link = dir.join("chat-config.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(write_private_file(&link, b"NEW").is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "OLD");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn constant_time_eq_matches_only_identical_secrets() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(constant_time_eq("", ""));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "abcd"));
        assert!(!constant_time_eq("abcd", "abc"));
        assert!(!constant_time_eq("abc", "abc\0"));
        assert!(!constant_time_eq("", "abc"));
    }

    #[test]
    fn storage_roundtrip_preserves_payload() {
        let payload = br#"{"access_token":"secret-token"}"#;
        let Some(stored) = encode_for_storage_test(payload) else {
            return;
        };
        let decoded = decode_secret_from_storage(&stored).unwrap();
        assert_eq!(decoded, payload);
    }

    #[test]
    fn plaintext_payloads_are_read_for_migration() {
        let payload = br#"{"legacy":"plaintext"}"#;
        let decoded = decode_secret_from_storage(payload).unwrap();
        assert_eq!(decoded, payload);
    }

    #[test]
    fn only_windows_plaintext_payloads_need_migration() {
        let payload = br#"{"legacy":"plaintext"}"#;
        assert_eq!(secret_payload_needs_migration(payload), cfg!(windows));
    }

    #[cfg(windows)]
    #[test]
    fn windows_storage_is_not_plaintext() {
        let payload = br#"{"access_token":"secret-token"}"#;
        let Some(stored) = encode_for_storage_test(payload) else {
            return;
        };
        assert_ne!(stored, payload);
        assert!(stored.starts_with(DPAPI_MAGIC));
    }
}
