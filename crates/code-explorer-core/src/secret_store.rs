//! Small cross-platform helper for secrets persisted by Code Explorer.
//!
//! On Windows, payloads are protected with DPAPI so the cached ChatGPT OAuth
//! tokens are bound to the current Windows user. On other platforms this module
//! deliberately leaves bytes unchanged; callers should still set restrictive
//! file permissions.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum SecretStoreError {
    #[cfg(windows)]
    #[error("Windows DPAPI failed: {0}")]
    WindowsDpapi(#[from] std::io::Error),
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
    rand::random::<[u8; 32]>().iter().map(|byte| format!("{byte:02x}")).collect()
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

/// Write a file that holds a secret (API key, token) so that other local
/// accounts can neither read it nor replace it, whatever the process umask is.
///
/// On Unix:
/// - the file is created `0600`; an older, looser file is tightened *before* the
///   new contents are written, so the secret is never exposed under a
///   permissive mode;
/// - the parent directory must not be writable by group or others (that would
///   let them rename a file of their own over this one): when we own it the
///   write bits are removed, otherwise the write is refused;
/// - a symbolic link in place of the file is refused (`O_NOFOLLOW`), unless the
///   operator opts in with `CODE_EXPLORER_ALLOW_SYMLINKED_CONFIG=1` (dotfile
///   managers that link the file on purpose).
///
/// On Windows the user-profile ACLs apply (see [`encode_secret_for_storage`]).
pub fn write_private_file(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    let allow_symlink =
        std::env::var("CODE_EXPLORER_ALLOW_SYMLINKED_CONFIG").is_ok_and(|v| v == "1");
    write_private_file_with(path, contents, allow_symlink)
}

fn write_private_file_with(
    path: &std::path::Path,
    contents: &[u8],
    allow_symlink: bool,
) -> std::io::Result<()> {
    use std::io::Write;

    #[cfg(unix)]
    close_open_parent_dir(path)?;

    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        if !allow_symlink {
            options.custom_flags(libc::O_NOFOLLOW);
        }
    }
    #[cfg(not(unix))]
    let _ = allow_symlink;
    let mut file = options.open(path).map_err(|err| {
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "refusing to write a secret through the symbolic link {} \
                     (set CODE_EXPLORER_ALLOW_SYMLINKED_CONFIG=1 if the link is deliberate)",
                    path.display()
                ),
            );
        }
        err
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.set_len(0)?;
    file.write_all(contents)?;
    file.flush()
}

/// Remove the group/other write bits of the directory that will hold a secret
/// file. A sticky directory (like `/tmp`) is left alone; a directory of
/// another user that others can write to is refused.
#[cfg(unix)]
fn close_open_parent_dir(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(());
    };
    let meta = match std::fs::metadata(parent) {
        Ok(meta) => meta,
        Err(_) => return Ok(()), // missing parent: the open below reports it
    };
    let mode = meta.mode();
    if mode & 0o022 == 0 || mode & 0o1000 != 0 {
        return Ok(());
    }
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing to store a secret in {}: it is writable by other users and not owned by this user",
                parent.display()
            ),
        ));
    }
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(mode & 0o7755))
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

    #[cfg(unix)]
    #[test]
    fn symlinked_secret_file_is_followed_only_on_explicit_opt_in() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir = std::env::temp_dir().join(format!("ce-core-symlink-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.json");
        std::fs::write(&target, "OLD").unwrap();
        let link = dir.join("chat-config.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(write_private_file_with(&link, b"NEW", false).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "OLD");
        write_private_file_with(&link, b"NEW", true).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "NEW");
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
        let stored = encode_secret_for_storage(payload).unwrap();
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
        let stored = encode_secret_for_storage(payload).unwrap();
        assert_ne!(stored, payload);
        assert!(stored.starts_with(DPAPI_MAGIC));
    }
}
