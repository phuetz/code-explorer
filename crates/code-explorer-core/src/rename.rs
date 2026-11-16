//! Shared, byte-positioned rename application for the desktop and MCP interfaces.
use std::collections::BTreeMap;
use std::io::{self, Seek, Write};
use std::path::PathBuf;

pub struct Edit {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub old_text: String,
    pub new_text: String,
}

/// Validate every edit and open every destination before changing any file.
/// An I/O error during the subsequent writes reports which files were written.
pub fn apply<F>(edits: &[Edit], mut read: F) -> io::Result<Vec<(String, usize)>>
where
    F: FnMut(&str) -> io::Result<(PathBuf, String)>,
{
    let mut groups: BTreeMap<&str, Vec<&Edit>> = BTreeMap::new();
    for edit in edits {
        groups.entry(&edit.file).or_default().push(edit);
    }
    let mut prepared = Vec::new();
    for (name, group) in groups {
        let (path, content) = read(name)?;
        let starts: Vec<usize> = std::iter::once(0)
            .chain(content.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let mut patches = Vec::new();
        for edit in group {
            let line = edit.line.checked_sub(1).map(|n| n as usize);
            let col = edit.col.checked_sub(1).map(|n| n as usize);
            let start = line
                .and_then(|n| starts.get(n).copied())
                .zip(col)
                .and_then(|(a, b)| a.checked_add(b))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid position in {name}"),
                    )
                })?;
            let end = start
                .checked_add(edit.old_text.len())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "position overflow"))?;
            let line_end = content[starts[line.unwrap()]..]
                .find('\n')
                .map(|i| starts[line.unwrap()] + i)
                .unwrap_or(content.len());
            if end > line_end || content.get(start..end) != Some(edit.old_text.as_str()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("stale edit in {name} at {}:{}", edit.line, edit.col),
                ));
            }
            patches.push((start, end, edit.new_text.as_str()));
        }
        patches.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
        let mut output = content;
        let mut previous = output.len();
        for (start, end, replacement) in &patches {
            if *end > previous {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("overlapping edits in {name}"),
                ));
            }
            output.replace_range(*start..*end, replacement);
            previous = *start;
        }
        let handle = std::fs::OpenOptions::new().write(true).open(path)?;
        prepared.push((name.to_string(), handle, output, patches.len()));
    }
    let mut done = Vec::new();
    for (name, mut handle, output, count) in prepared {
        let result = (|| {
            handle.rewind()?;
            handle.write_all(output.as_bytes())?;
            handle.set_len(output.len() as u64)
        })();
        if let Err(error) = result {
            return Err(io::Error::other(format!(
                "failed writing {name} after writing {:?}: {error}",
                done
            )));
        }
        done.push((name, count));
    }
    Ok(done)
}
