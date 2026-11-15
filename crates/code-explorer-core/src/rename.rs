//! Byte-position edits shared by the MCP and desktop rename adapters.
use std::collections::BTreeMap;
use std::io::{self, Read, Seek, Write};
use std::path::PathBuf;

pub struct Edit {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub old: String,
    pub new: String,
}

/// Validate every edit and open every destination before the first write.
/// An I/O failure during the write phase reports the files already completed;
/// this is deliberately not a promise of a multi-file filesystem transaction.
pub fn apply(
    edits: &[Edit],
    read: impl Fn(&str) -> io::Result<(PathBuf, String)>,
) -> io::Result<Vec<(String, usize)>> {
    let mut grouped: BTreeMap<&str, Vec<&Edit>> = BTreeMap::new();
    for edit in edits {
        grouped.entry(&edit.file).or_default().push(edit);
    }
    let invalid = |file: &str| io::Error::new(io::ErrorKind::InvalidData, format!("Invalid or stale rename edit in {file}"));
    let mut prepared = Vec::new();
    for (file, mut edits) in grouped {
        let (path, content) = read(file)?;
        let mut offsets = Vec::new();
        let mut offset = 0;
        for line in content.split_inclusive('\n') {
            offsets.push((offset, line.trim_end_matches('\n').trim_end_matches('\r').len()));
            offset += line.len();
        }
        edits.sort_by_key(|e| (e.line, e.col));
        let mut ranges = Vec::new();
        let mut previous_end = 0;
        for edit in &edits {
            let line = edit.line.checked_sub(1).ok_or_else(|| invalid(file))? as usize;
            let col = edit.col.checked_sub(1).ok_or_else(|| invalid(file))? as usize;
            let &(offset, len) = offsets.get(line).ok_or_else(|| invalid(file))?;
            let end = col.checked_add(edit.old.len()).ok_or_else(|| invalid(file))?;
            let start = offset + col;
            let end_offset = offset + end;
            if end > len || start < previous_end || edit.old.is_empty()
                || content.get(start..end_offset) != Some(edit.old.as_str()) {
                return Err(invalid(file));
            }
            previous_end = end_offset;
            ranges.push((start, end_offset, edit.new.as_str()));
        }
        let mut patched = content.clone();
        for (start, end, new) in ranges.into_iter().rev() {
            patched.replace_range(start..end, new);
        }
        let mut handle = std::fs::OpenOptions::new().read(true).write(true).open(&path)?;
        // Check the actual writable handle too, without an unbounded read.
        let mut current = String::new();
        (&mut handle).take(content.len() as u64 + 1).read_to_string(&mut current)?;
        if current != content { return Err(invalid(file)); }
        prepared.push((file.to_string(), handle, patched, edits.len()));
    }
    let mut completed = Vec::new();
    for (file, mut handle, patched, count) in prepared {
        let result = (|| -> io::Result<()> {
            handle.rewind()?;
            handle.write_all(patched.as_bytes())?;
            handle.set_len(patched.len() as u64)?;
            handle.flush()
        })();
        if let Err(error) = result {
            return Err(io::Error::new(error.kind(), format!("Rename failed in {file} (may be partially written); completed files: {completed:?}: {error}")));
        }
        completed.push((file, count));
    }
    Ok(completed)
}
