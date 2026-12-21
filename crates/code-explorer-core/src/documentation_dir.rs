//! Read documentation from a retained root, including untrusted index paths.
//! Unix accesses are descriptor-relative: no canonicalize-then-open race.

use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    path::{Component, Path},
};

pub struct DocumentationDir {
    #[cfg(unix)]
    root: File,
    #[cfg(not(unix))]
    root: std::path::PathBuf,
}

fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        && !path.to_string_lossy().contains(':')
        // On Windows, backslashes are native separators and components()
        // already rejects roots, prefixes and parent traversal. On Unix they
        // are ordinary characters, so keep rejecting foreign-style paths.
        && (cfg!(windows) || !path.to_string_lossy().contains('\\'))
}

fn absent_or_unsafe(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) {
        return true;
    }
    false
}

impl DocumentationDir {
    fn child_directory(&self, path: &Path, create: bool) -> io::Result<Self> {
        if !relative(path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid directory",
            ));
        }
        #[cfg(unix)]
        {
            use std::{
                ffi::CString,
                os::{fd::AsRawFd, unix::ffi::OsStrExt},
            };
            let mut dir = self.root.try_clone()?;
            for part in path.components() {
                let Component::Normal(name) = part else {
                    continue;
                };
                if create {
                    let name = CString::new(name.as_bytes())
                        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL"))?;
                    if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o777) } < 0 {
                        let err = io::Error::last_os_error();
                        if err.kind() != io::ErrorKind::AlreadyExists {
                            return Err(err);
                        }
                    }
                }
                dir = crate::confined_fs::open_beneath(&dir, Path::new(name))?;
                if !dir.metadata()?.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "not a directory",
                    ));
                }
            }
            Ok(Self { root: dir })
        }
        #[cfg(not(unix))]
        {
            let mut root = self.root.clone();
            for part in path.components() {
                let Component::Normal(name) = part else {
                    continue;
                };
                root.push(name);
                if create {
                    match std::fs::create_dir(&root) {
                        Ok(()) => {}
                        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(err) => return Err(err),
                    }
                }
                let metadata = std::fs::symlink_metadata(&root)?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "linked or invalid directory",
                    ));
                }
            }
            Ok(Self { root })
        }
    }

    pub fn write_file(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if !relative(path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid output path",
            ));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid output filename")
        })?;
        self.child_directory(parent, true)?.write_asset(name, bytes)
    }

    /// Remove one name below the root. A link is removed, never followed.
    pub fn remove_file(&self, path: &Path) -> io::Result<()> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid path"));
        };
        if !relative(path) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid path"));
        }
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let dir = self.child_directory(parent, false)?;
        #[cfg(unix)]
        {
            use std::{
                ffi::CString,
                os::{fd::AsRawFd, unix::ffi::OsStrExt},
            };
            let name = CString::new(name.as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL"))?;
            // SAFETY: the descriptor and the C string outlive the call.
            if unsafe { libc::unlinkat(dir.root.as_raw_fd(), name.as_ptr(), 0) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            std::fs::remove_file(dir.root.join(name))
        }
    }

    /// Replace the directory `name` below the root with a copy of `source`, a
    /// private tree this process built. The copy is written under a fresh
    /// name, swapped in with `renameat`, and the previous tree is removed
    /// beneath the descriptor: a link at any level is unlinked, not followed.
    pub fn replace_tree(&self, name: &str, source: &Path) -> io::Result<()> {
        if Path::new(name).components().count() != 1 || !relative(Path::new(name)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid tree name",
            ));
        }
        let id = uuid::Uuid::new_v4();
        let fresh = format!(".{name}.new-{id}");
        let stale = format!(".{name}.old-{id}");
        let copied = self
            .child_directory(Path::new(&fresh), true)
            .and_then(|tree| tree.copy_tree_from(source, Path::new(""), 0));
        if let Err(err) = copied {
            let _ = self.remove_tree(&fresh);
            return Err(err);
        }
        let had_previous = match self.rename(name, &stale) {
            Ok(()) => true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => {
                let _ = self.remove_tree(&fresh);
                return Err(err);
            }
        };
        if let Err(err) = self.rename(&fresh, name) {
            if had_previous {
                let _ = self.rename(&stale, name);
            }
            let _ = self.remove_tree(&fresh);
            return Err(err);
        }
        if had_previous {
            self.remove_tree(&stale)?;
        }
        Ok(())
    }

    /// Add the files of `source`, a private tree, to the directory `name`
    /// (created if missing), without following a link at any level.
    pub fn merge_tree(&self, name: &str, source: &Path) -> io::Result<()> {
        if Path::new(name).components().count() != 1 || !relative(Path::new(name)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid tree name",
            ));
        }
        self.child_directory(Path::new(name), true)?
            .merge_into(source)
    }

    /// Add the files of `source`, a private tree, below the root itself.
    pub fn merge_into(&self, source: &Path) -> io::Result<()> {
        self.copy_tree_from(source, Path::new(""), 0)
    }

    /// Copy a trusted private tree (only regular files and directories).
    fn copy_tree_from(&self, base: &Path, rel: &Path, depth: usize) -> io::Result<()> {
        if depth > 32 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "tree too deep"));
        }
        for entry in std::fs::read_dir(base.join(rel))? {
            let entry = entry?;
            let child = rel.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                self.child_directory(&child, true)?;
                self.copy_tree_from(base, &child, depth + 1)?;
            } else if kind.is_file() {
                self.write_file(&child, &std::fs::read(entry.path())?)?;
            }
        }
        Ok(())
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::{ffi::CString, os::fd::AsRawFd};
            let from = CString::new(from)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL"))?;
            let to =
                CString::new(to).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL"))?;
            let root = self.root.as_raw_fd();
            // SAFETY: the descriptor and both C strings outlive the call.
            if unsafe { libc::renameat(root, from.as_ptr(), root, to.as_ptr()) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            std::fs::rename(self.root.join(from), self.root.join(to))
        }
    }

    /// Remove `name` below the root, recursively, without following links.
    fn remove_tree(&self, name: &str) -> io::Result<()> {
        #[cfg(unix)]
        {
            remove_entry(&self.root, std::ffi::OsStr::new(name), 0)
        }
        #[cfg(not(unix))]
        {
            let path = self.root.join(name);
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    std::fs::remove_dir(&path).or_else(|_| std::fs::remove_file(&path))
                }
                Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path),
                Ok(_) => std::fs::remove_file(&path),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(err),
            }
        }
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            Ok(Self {
                root: crate::confined_fs::open_directory(path)?,
            })
        }
        #[cfg(not(unix))]
        {
            // Portable fallback rejects stable links and traversal. It cannot
            // provide Unix's descriptor-relative protection against swaps.
            if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "linked documentation root",
                ));
            }
            Ok(Self {
                root: path.canonicalize()?,
            })
        }
    }

    fn open_member(&self, path: &Path) -> io::Result<Option<File>> {
        if !relative(path) {
            return Ok(None);
        }
        #[cfg(unix)]
        let result = crate::confined_fs::open_beneath(&self.root, path);
        #[cfg(not(unix))]
        let result = (|| {
            let mut full = self.root.clone();
            for part in path.components() {
                if let Component::Normal(name) = part {
                    full.push(name);
                    if std::fs::symlink_metadata(&full)?.file_type().is_symlink() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "linked documentation path",
                        ));
                    }
                }
            }
            File::open(full)
        })();
        match result {
            Ok(file) => Ok(Some(file)),
            Err(err) if absent_or_unsafe(&err) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Refuse links, devices, FIFOs, directories and multiply-linked files.
    /// Check and read the same open inode; a later pathname swap is harmless.
    pub fn read_bytes(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        let Some(mut file) = self.open_member(path)? else {
            return Ok(None);
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Ok(None);
            }
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    pub fn read_text(&self, path: &Path) -> io::Result<Option<String>> {
        self.read_bytes(path)?
            .map(|bytes| {
                String::from_utf8(bytes)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
            })
            .transpose()
    }

    /// Sorted directory names, never recursively following a directory link.
    pub fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        #[cfg(unix)]
        let result = if path == Path::new(".") {
            crate::confined_fs::directory_names(&self.root)
        } else {
            let Some(dir) = self.open_member(path)? else {
                return Ok(Vec::new());
            };
            if !dir.metadata()?.is_dir() {
                return Ok(Vec::new());
            }
            crate::confined_fs::directory_names(&dir)
        };
        #[cfg(not(unix))]
        let result = {
            let dir = match self.child_directory(path, false) {
                Ok(dir) => dir,
                Err(err) if absent_or_unsafe(&err) => return Ok(Vec::new()),
                Err(err) => return Err(err),
            };
            std::fs::read_dir(&dir.root)
                .and_then(|entries| entries.map(|entry| entry.map(|e| e.file_name())).collect())
        };
        let mut names: Vec<OsString> = match result {
            Ok(names) => names,
            Err(err) if absent_or_unsafe(&err) => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        names.sort();
        Ok(names)
    }

    /// Replace a top-level generated asset atomically, without opening any
    /// existing destination (which could be a link to an unrelated file).
    pub fn write_asset(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if Path::new(name).components().count() != 1 || !relative(Path::new(name)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid asset name",
            ));
        }
        #[cfg(unix)]
        {
            use std::{
                ffi::CString,
                io::Write,
                os::fd::{AsRawFd, FromRawFd},
            };
            let temp = CString::new(format!(".asset-{}", uuid::Uuid::new_v4())).unwrap();
            let target = CString::new(name)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL"))?;
            let root = self.root.as_raw_fd();
            // SAFETY: root and the two C strings remain valid throughout.
            let fd = unsafe {
                libc::openat(
                    root,
                    temp.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o666,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut file = unsafe { File::from_raw_fd(fd) };
            let result = file.write_all(bytes).and_then(|_| {
                if unsafe { libc::renameat(root, temp.as_ptr(), root, target.as_ptr()) } < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
            if result.is_err() {
                unsafe {
                    libc::unlinkat(root, temp.as_ptr(), 0);
                }
            }
            result
        }
        #[cfg(not(unix))]
        {
            let target = self.root.join(name);
            if std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "linked asset"));
            }
            std::fs::write(target, bytes)
        }
    }
}

/// Unlink `name` in `dir`; a real directory is first emptied through its own
/// descriptor. `unlinkat` removes a link itself, never what it points to.
#[cfg(unix)]
fn remove_entry(dir: &File, name: &std::ffi::OsStr, depth: usize) -> io::Result<()> {
    use std::{
        ffi::CString,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };
    let c_name = CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL"))?;
    // SAFETY: the descriptor and the C string outlive the call.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), c_name.as_ptr(), 0) } == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::ENOENT) => return Ok(()),
        Some(libc::EISDIR | libc::EPERM) => {}
        _ => return Err(err),
    }
    if depth > 64 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "tree too deep"));
    }
    let sub = crate::confined_fs::open_beneath(dir, Path::new(name))?;
    if !sub.metadata()?.is_dir() {
        return Err(err);
    }
    for child in crate::confined_fs::directory_names(&sub)? {
        remove_entry(&sub, &child, depth + 1)?;
    }
    // SAFETY: as above.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), c_name.as_ptr(), libc::AT_REMOVEDIR) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
fn canonical_temp_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir();
    dir.canonicalize().unwrap_or(dir)
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[test]
    fn nested_document_paths_work_without_allowing_escape() {
        let root = canonical_temp_dir().join(format!("ce-doc-nested-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let docs = DocumentationDir::open(&root).unwrap();
        let nested = Path::new("modules").join("page.md");
        docs.write_file(&nested, b"synthetic page").unwrap();
        assert_eq!(
            docs.read_text(&nested).unwrap().as_deref(),
            Some("synthetic page")
        );
        for unsafe_path in [
            "../outside.md",
            "modules/../../outside.md",
            "modules\\..\\..\\outside.md",
            "C:\\outside.md",
            "\\\\server\\share\\outside.md",
            "file:stream",
        ] {
            assert!(docs.write_file(Path::new(unsafe_path), b"unsafe").is_err());
        }
        drop(docs);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_are_sorted_for_root_and_nested_directories() {
        let root = canonical_temp_dir().join(format!("ce-doc-names-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("z.md"), b"z").unwrap();
        std::fs::write(root.join("a.md"), b"a").unwrap();
        std::fs::write(root.join("nested/z.md"), b"z").unwrap();
        std::fs::write(root.join("nested/a.md"), b"a").unwrap();
        let docs = DocumentationDir::open(&root).unwrap();
        assert_eq!(
            docs.names(Path::new(".")).unwrap(),
            ["a.md", "nested", "z.md"].map(OsString::from)
        );
        assert_eq!(
            docs.names(Path::new("nested")).unwrap(),
            ["a.md", "z.md"].map(OsString::from)
        );
        drop(docs);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = canonical_temp_dir().join(format!("ce-doc-reader-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(root.join("docs/modules")).unwrap();
            fs::create_dir(root.join("outside")).unwrap();
            fs::write(root.join("docs/control.md"), "CONTROL").unwrap();
            fs::write(root.join("docs/modules/control.md"), "MODULE-CONTROL").unwrap();
            fs::write(root.join("outside/control.md"), "OUTSIDE-CANARY").unwrap();
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn retained_docs_root_survives_root_and_module_swaps() {
        let fixture = Fixture::new();
        let docs = fixture.0.join("docs");
        let opened = DocumentationDir::open(&docs).unwrap();
        fs::rename(&docs, fixture.0.join("retained")).unwrap();
        symlink(fixture.0.join("outside"), &docs).unwrap();
        assert_eq!(
            opened
                .read_text(Path::new("control.md"))
                .unwrap()
                .as_deref(),
            Some("CONTROL")
        );
        assert!(DocumentationDir::open(&docs).is_err());
        let retained = fixture.0.join("retained");
        fs::rename(retained.join("modules"), retained.join("old-modules")).unwrap();
        symlink(fixture.0.join("outside"), retained.join("modules")).unwrap();
        assert!(opened
            .read_text(Path::new("modules/control.md"))
            .unwrap()
            .is_none());
        assert!(opened.names(Path::new("modules")).unwrap().is_empty());
        opened
            .write_asset("index.html", b"GENERATED-CONTROL")
            .unwrap();
        assert!(!fixture.0.join("outside/index.html").exists());
        assert_eq!(
            fs::read(retained.join("index.html")).unwrap(),
            b"GENERATED-CONTROL"
        );
    }

    #[test]
    fn docs_reader_file_swap_never_reads_outside_body() {
        use std::{
            sync::{
                atomic::{AtomicBool, Ordering},
                Arc,
            },
            time::{Duration, Instant},
        };
        let fixture = Fixture::new();
        let root = fixture.0.join("docs");
        let docs = DocumentationDir::open(&root).unwrap();
        let race = root.join("race.md");
        let outside = fixture.0.join("outside/control.md");
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = std::thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                let _ = fs::remove_file(&race);
                let _ = symlink(&outside, &race);
                let _ = fs::remove_file(&race);
                let _ = fs::write(&race, "CONTROL");
            }
        });
        let until = Instant::now() + Duration::from_millis(400);
        let mut attempts = 0;
        let mut outside = false;
        while Instant::now() < until {
            if let Some(text) = docs.read_text(Path::new("race.md")).unwrap() {
                outside |= text.contains("OUTSIDE-CANARY");
            }
            attempts += 1;
        }
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        eprintln!("DOC-READ-RACE attempts={attempts} outside={outside}");
        assert!(attempts > 0);
        assert!(!outside);
    }

    #[test]
    fn docs_reader_refuses_special_files_and_foreign_paths() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let fixture = Fixture::new();
        let root = fixture.0.join("docs");
        let docs = DocumentationDir::open(&root).unwrap();
        let fifo = CString::new(root.join("pipe.md").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        fs::hard_link(fixture.0.join("outside/control.md"), root.join("hard.md")).unwrap();
        for path in [
            "../outside/control.md",
            "/etc/passwd",
            "modules/../../outside/control.md",
            "C:\\secret.md",
            "pipe.md",
            "hard.md",
            "modules",
        ] {
            assert!(
                docs.read_text(Path::new(path)).unwrap().is_none(),
                "allowed {path}"
            );
        }
    }

    fn private_source(fixture: &Fixture) -> std::path::PathBuf {
        let source = fixture.0.join("private/docs");
        fs::create_dir_all(source.join("modules")).unwrap();
        fs::create_dir_all(source.join("empty")).unwrap();
        fs::write(source.join("new.md"), "NEW-PAGE").unwrap();
        fs::write(source.join("modules/new.md"), "NEW-MODULE").unwrap();
        source
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".docs."))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn replace_tree_removes_the_old_tree_without_following_its_links() {
        let fixture = Fixture::new();
        let source = private_source(&fixture);
        symlink(fixture.0.join("outside"), fixture.0.join("docs/linked-dir")).unwrap();
        symlink(
            fixture.0.join("outside/control.md"),
            fixture.0.join("docs/linked.md"),
        )
        .unwrap();
        symlink(
            fixture.0.join("outside"),
            fixture.0.join("docs/modules/linked"),
        )
        .unwrap();
        fs::hard_link(
            fixture.0.join("outside/control.md"),
            fixture.0.join("docs/hard.md"),
        )
        .unwrap();

        DocumentationDir::open(&fixture.0)
            .unwrap()
            .replace_tree("docs", &source)
            .unwrap();

        assert_eq!(
            fs::read_to_string(fixture.0.join("docs/new.md")).unwrap(),
            "NEW-PAGE"
        );
        assert_eq!(
            fs::read_to_string(fixture.0.join("docs/modules/new.md")).unwrap(),
            "NEW-MODULE"
        );
        assert!(fixture.0.join("docs/empty").is_dir());
        assert!(!fixture.0.join("docs/control.md").exists());
        assert_eq!(
            fs::read_to_string(fixture.0.join("outside/control.md")).unwrap(),
            "OUTSIDE-CANARY"
        );
        assert!(
            leftovers(&fixture.0).is_empty(),
            "{:?}",
            leftovers(&fixture.0)
        );
    }

    #[test]
    fn replace_tree_replaces_a_linked_tree_without_touching_its_target() {
        let fixture = Fixture::new();
        let source = private_source(&fixture);
        fs::remove_dir_all(fixture.0.join("docs")).unwrap();
        symlink(fixture.0.join("outside"), fixture.0.join("docs")).unwrap();

        DocumentationDir::open(&fixture.0)
            .unwrap()
            .replace_tree("docs", &source)
            .unwrap();

        let meta = fs::symlink_metadata(fixture.0.join("docs")).unwrap();
        assert!(meta.is_dir() && !meta.file_type().is_symlink());
        assert_eq!(
            fs::read_to_string(fixture.0.join("outside/control.md")).unwrap(),
            "OUTSIDE-CANARY"
        );
        assert!(!fixture.0.join("outside/new.md").exists());
    }

    #[test]
    fn replace_tree_stays_in_the_retained_parent_after_a_swap() {
        let fixture = Fixture::new();
        let source = private_source(&fixture);
        let store = fixture.0.join("store");
        fs::create_dir_all(store.join("docs")).unwrap();
        fs::write(store.join("docs/old.md"), "OLD").unwrap();
        fs::create_dir_all(fixture.0.join("outside/docs")).unwrap();
        fs::write(fixture.0.join("outside/docs/secret.md"), "OUTSIDE-SECRET").unwrap();
        let parent = DocumentationDir::open(&store).unwrap();
        // The parent is swapped for a link after it was opened.
        fs::rename(&store, fixture.0.join("store.real")).unwrap();
        symlink(fixture.0.join("outside"), &store).unwrap();

        parent.replace_tree("docs", &source).unwrap();

        assert_eq!(
            fs::read_to_string(fixture.0.join("outside/docs/secret.md")).unwrap(),
            "OUTSIDE-SECRET"
        );
        assert!(!fixture.0.join("outside/docs/new.md").exists());
        assert_eq!(
            fs::read_to_string(fixture.0.join("store.real/docs/new.md")).unwrap(),
            "NEW-PAGE"
        );
        assert!(!fixture.0.join("store.real/docs/old.md").exists());
        // Control: removal by pathname, as `generate_docs` did, goes through.
        fs::remove_dir_all(store.join("docs")).unwrap();
        assert!(!fixture.0.join("outside/docs/secret.md").exists());
    }
}
