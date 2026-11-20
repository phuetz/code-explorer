//! Descriptor-relative filesystem access. No component is followed through a
//! symlink, including the repository root and its ancestors.
#[cfg(unix)]
use std::{
    ffi::CString,
    fs::File,
    io,
    os::fd::{AsRawFd, FromRawFd},
    os::unix::ffi::OsStrExt,
    path::{Component, Path},
};

#[cfg(unix)]
fn open_at(parent: &File, name: &std::ffi::OsStr, directory: bool) -> io::Result<File> {
    let name = CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"))?;
    let flags = libc::O_RDONLY
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    // SAFETY: CString lives through the call; parent owns a valid descriptor.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: this fresh descriptor has exactly one owner.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Open a directory from `/` or the current directory, component by component.
#[cfg(unix)]
pub fn open_directory(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(if path.is_absolute() { "/" } else { "." })?;
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => dir = open_at(&dir, name, true)?,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "path must not climb",
                ))
            }
        }
    }
    Ok(dir)
}

/// Open a relative file or directory below a retained directory descriptor.
/// The final inode is returned; callers must read and inspect this file itself.
#[cfg(unix)]
pub fn open_beneath(root: &File, path: &Path) -> io::Result<File> {
    let mut dir = root.try_clone()?;
    let parts: Vec<_> = path
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    for (i, component) in parts.iter().enumerate() {
        let Component::Normal(name) = component else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path must be relative",
            ));
        };
        dir = open_at(&dir, name, i + 1 != parts.len())?;
    }
    Ok(dir)
}

/// List names through the open directory, with a fresh directory cursor.
#[cfg(unix)]
pub fn directory_names(dir: &File) -> io::Result<Vec<std::ffi::OsString>> {
    use std::os::{fd::IntoRawFd, unix::ffi::OsStringExt};
    let fd = open_at(dir, std::ffi::OsStr::new("."), true)?.into_raw_fd();
    // SAFETY: fdopendir takes ownership on success.
    let handle = unsafe { libc::fdopendir(fd) };
    if handle.is_null() {
        let err = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(err);
    }
    struct Close(*mut libc::DIR);
    impl Drop for Close {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    let _close = Close(handle);
    let mut names = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(handle) };
        if entry.is_null() {
            break;
        }
        let bytes = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes != b"." && bytes != b".." {
            names.push(std::ffi::OsString::from_vec(bytes.to_vec()));
        }
    }
    Ok(names)
}
