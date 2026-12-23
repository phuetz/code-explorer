//! On-disk store of per-file parse results, read and written a batch at a time.
//!
//! `parse-cache.bin` is a checksum-protected index: source path, content key,
//! and where the encoded result lies. The results themselves live in
//! `parse-cache.<nonce>.pack` files, each written once and never modified. An
//! update writes one small pack holding the changed files only, then publishes
//! the index with an atomic rename. Entries are deflated, for they repeat the
//! same paths and field names many times over, and carry their own digest: a
//! missing, truncated or foreign pack costs a new parse of the files it held,
//! never a wrong graph.
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::FileParsed;
use crate::manifest::{compute_hash_from_bytes, compute_hash_from_content};

const INDEX_NAME: &str = "parse-cache.bin";
const PACK_PREFIX: &str = "parse-cache.";
const PACK_SUFFIX: &str = ".pack";
/// Rewrite every live entry into one pack beyond this many packs, or as soon
/// as superseded entries outweigh the live ones.
const MAX_PACKS: usize = 24;

#[derive(Serialize, Deserialize)]
struct Index {
    executable: String,
    packs: Vec<String>,
    files: HashMap<String, Entry>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    /// Language and digest of the source this result was computed from.
    key: String,
    pack: usize,
    offset: u64,
    len: usize,
    digest: String,
}

pub(super) enum Lookup {
    Hit(Box<FileParsed>),
    /// Not in the cache, or computed from another content.
    Miss,
    /// Listed for this very content, but its bytes are gone or damaged.
    Damaged,
}

pub(super) struct Encoded {
    bytes: Vec<u8>,
    digest: String,
}

pub(super) struct ParseCache {
    storage: PathBuf,
    executable: String,
    packs: Vec<String>,
    handles: Vec<Option<File>>,
    /// Entries of the previous index; empty for a full analysis.
    known: HashMap<String, Entry>,
    next: HashMap<String, Entry>,
    /// Pack being written, with its position in `packs` and its length.
    writer: Option<(BufWriter<File>, usize, u64)>,
    /// The pack this run created, which nothing names if it cannot publish.
    created: Option<String>,
    /// The first write error; the run goes on without a cache.
    failure: Option<io::Error>,
}

/// Length and modification time of the running program: another build may
/// parse differently. On Linux the proc link follows the running inode even
/// after an upgrade unlinked its name. Empty when it cannot be known.
pub(crate) fn executable_identity() -> String {
    #[cfg(target_os = "linux")]
    let metadata = std::fs::metadata("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    let metadata = std::env::current_exe().and_then(std::fs::metadata);
    metadata
        .and_then(|m| Ok(format!("{}:{:?}", m.len(), m.modified()?)))
        .unwrap_or_default()
}

fn read_index(path: &Path, executable: &str) -> Option<Index> {
    let text = std::fs::read_to_string(path).ok()?;
    let (digest, payload) = text.split_once('\n')?;
    if compute_hash_from_content(payload) != digest {
        return None;
    }
    let index: Index = serde_json::from_str(payload).ok()?;
    let sound = !executable.is_empty()
        && index.executable == executable
        && index.packs.iter().all(|name| is_pack_name(name))
        && index.files.values().all(|e| e.pack < index.packs.len());
    sound.then_some(index)
}

/// A name this module generates; never a path leading elsewhere.
fn is_pack_name(name: &str) -> bool {
    name.strip_prefix(PACK_PREFIX)
        .and_then(|rest| rest.strip_suffix(PACK_SUFFIX))
        .is_some_and(|nonce| {
            !nonce.is_empty() && nonce.bytes().all(|b| b.is_ascii_digit() || b == b'-')
        })
}

fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_exact_at(file, buffer, offset);
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buffer.len() {
            match file.seek_read(&mut buffer[done..], offset + done as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                read => done += read,
            }
        }
        Ok(())
    }
}

fn nonce() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{nanos}", std::process::id())
}

/// Never write through a link planted in place of a cache file.
fn create(path: &Path) -> io::Result<File> {
    File::options().write(true).create_new(true).open(path)
}

impl ParseCache {
    /// Open the cache. A full analysis never reads it, so that it stays a
    /// reference no earlier result can influence. The second value tells why
    /// an incremental run has to parse everything again.
    pub(super) fn open(storage: &Path, incremental: bool) -> (Self, Option<String>) {
        let executable = executable_identity();
        let index = incremental
            .then(|| read_index(&storage.join(INDEX_NAME), &executable))
            .flatten();
        let fallback = (incremental && index.is_none())
            .then(|| "parse cache missing, incompatible or unreadable; full refresh".to_string());
        let (packs, known) = index.map(|i| (i.packs, i.files)).unwrap_or_default();
        let handles = packs
            .iter()
            .map(|name| File::open(storage.join(name)).ok())
            .collect();
        let cache = Self {
            storage: storage.to_path_buf(),
            failure: executable
                .is_empty()
                .then(|| io::Error::other("the running program cannot be identified")),
            executable,
            packs,
            handles,
            known,
            next: HashMap::new(),
            writer: None,
            created: None,
        };
        (cache, fallback)
    }

    /// The stored bytes of `entry`, when they are still the ones written.
    fn bytes(&self, entry: &Entry) -> Option<Vec<u8>> {
        let file = self.handles.get(entry.pack)?.as_ref()?;
        // A damaged index must not make this allocate more than the file holds.
        let end = entry.offset.checked_add(entry.len as u64)?;
        if end > file.metadata().ok()?.len() {
            return None;
        }
        let mut buffer = vec![0; entry.len];
        read_at(file, &mut buffer, entry.offset).ok()?;
        (compute_hash_from_bytes(&buffer) == entry.digest).then_some(buffer)
    }

    /// Safe to call from several threads at once.
    pub(super) fn load(&self, path: &str, key: &str) -> Lookup {
        let Some(entry) = self.known.get(path).filter(|entry| entry.key == key) else {
            return Lookup::Miss;
        };
        let decode = || {
            let mut text = String::new();
            flate2::read::DeflateDecoder::new(self.bytes(entry)?.as_slice())
                .read_to_string(&mut text)
                .ok()?;
            serde_json::from_str(&text).ok()
        };
        match decode() {
            Some(parsed) => Lookup::Hit(Box::new(parsed)),
            None => Lookup::Damaged,
        }
    }

    pub(super) fn encode(parsed: &FileParsed) -> Option<Encoded> {
        let mut out = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        serde_json::to_writer(&mut out, parsed).ok()?;
        let bytes = out.finish().ok()?;
        let digest = compute_hash_from_bytes(&bytes);
        Some(Encoded { bytes, digest })
    }

    /// Keep the stored result of a file whose content did not change.
    pub(super) fn keep(&mut self, path: &str) {
        if let Some(entry) = self.known.get(path) {
            self.next.insert(path.to_string(), entry.clone());
        }
    }

    pub(super) fn store(&mut self, path: &str, key: String, encoded: Encoded) {
        if self.failure.is_some() {
            return;
        }
        let Encoded { bytes, digest } = encoded;
        match self.append(&bytes) {
            Ok((pack, offset)) => {
                self.next.insert(
                    path.to_string(),
                    Entry {
                        key,
                        pack,
                        offset,
                        len: bytes.len(),
                        digest,
                    },
                );
            }
            Err(error) => self.failure = Some(error),
        }
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<(usize, u64)> {
        if self.writer.is_none() {
            std::fs::create_dir_all(&self.storage)?;
            let name = format!("{PACK_PREFIX}{}{PACK_SUFFIX}", nonce());
            let file = create(&self.storage.join(&name))?;
            self.created = Some(name.clone());
            self.packs.push(name);
            self.handles.push(None);
            self.writer = Some((BufWriter::new(file), self.packs.len() - 1, 0));
        }
        let (out, pack, offset) = self.writer.as_mut().expect("opened above");
        out.write_all(bytes)?;
        let start = *offset;
        *offset += bytes.len() as u64;
        Ok((*pack, start))
    }

    /// Publish the index, then drop the packs it no longer names. Failing here
    /// only costs time: the next run parses again what it cannot find.
    pub(super) fn finish(mut self) {
        let outcome = match self.failure.take() {
            Some(error) => Err(error),
            None => self.publish(),
        };
        if let Err(error) = outcome {
            tracing::warn!(%error, "Could not save parse cache; next run may need full parsing");
            // Windows refuses to delete an open file.
            self.writer = None;
            if let Some(name) = self.created {
                let _ = std::fs::remove_file(self.storage.join(name));
            }
        }
    }

    fn publish(&mut self) -> io::Result<()> {
        if self.should_compact() {
            self.compact()?;
        }
        if let Some((mut out, _, _)) = self.writer.take() {
            out.flush()?;
        }
        std::fs::create_dir_all(&self.storage)?;
        // Renumber the packs still in use.
        let mut position = HashMap::new();
        let mut packs = Vec::new();
        for entry in self.next.values_mut() {
            entry.pack = *position.entry(entry.pack).or_insert_with(|| {
                packs.push(self.packs[entry.pack].clone());
                packs.len() - 1
            });
        }
        let index = Index {
            executable: self.executable.clone(),
            packs,
            files: std::mem::take(&mut self.next),
        };
        let payload = serde_json::to_string(&index)?;
        let path = self.storage.join(INDEX_NAME);
        let temporary = self.storage.join(format!("{PACK_PREFIX}tmp.{}", nonce()));
        let write = || -> io::Result<()> {
            let mut out = BufWriter::new(create(&temporary)?);
            writeln!(out, "{}", compute_hash_from_content(&payload))?;
            out.write_all(payload.as_bytes())?;
            out.flush()?;
            drop(out);
            std::fs::rename(&temporary, &path)
        };
        if let Err(error) = write() {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        // Windows refuses to delete a file this process still has open.
        self.handles.clear();
        for entry in std::fs::read_dir(&self.storage)?.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .is_some_and(|name| is_pack_name(name) && !index.packs.iter().any(|p| p == name))
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    fn should_compact(&self) -> bool {
        let used: std::collections::HashSet<usize> =
            self.next.values().map(|entry| entry.pack).collect();
        let live: u64 = self.next.values().map(|entry| entry.len as u64).sum();
        let held: u64 = used
            .iter()
            .map(|&pack| match (&self.writer, self.handles.get(pack)) {
                (Some((_, open, length)), _) if *open == pack => *length,
                (_, Some(Some(file))) => file.metadata().map_or(0, |m| m.len()),
                _ => 0,
            })
            .sum();
        used.len() > MAX_PACKS || held > live.saturating_mul(2)
    }

    /// Copy the entries of older packs into the one being written.
    fn compact(&mut self) -> io::Result<()> {
        let open = self.writer.as_ref().map(|(_, pack, _)| *pack);
        let mut moved: Vec<(String, Entry)> = self
            .next
            .iter()
            .filter(|(_, entry)| Some(entry.pack) != open)
            .map(|(path, entry)| (path.clone(), entry.clone()))
            .collect();
        moved.sort_by_key(|(_, entry)| (entry.pack, entry.offset));
        for (path, entry) in moved {
            let Some(bytes) = self.bytes(&entry) else {
                self.next.remove(&path);
                continue;
            };
            let (pack, offset) = self.append(&bytes)?;
            self.next.insert(
                path,
                Entry {
                    pack,
                    offset,
                    ..entry
                },
            );
        }
        Ok(())
    }
}
