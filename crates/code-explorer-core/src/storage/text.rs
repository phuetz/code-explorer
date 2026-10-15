//! Local decoding for legacy source and declaration files.
use std::path::Path;

/// Legacy .NET declarations may use UTF-16 or a Western single-byte encoding.
/// Keep decoding local: an encoding mismatch must not abort documentation.
pub fn read_text(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let utf16 = if bytes.starts_with(b"\xff\xfe") {
        Some((&bytes[2..], true))
    } else if bytes.starts_with(b"\xfe\xff") {
        Some((&bytes[2..], false))
    } else if bytes.starts_with(b"<\0") {
        Some((bytes.as_slice(), true))
    } else if bytes.starts_with(b"\0<") {
        Some((bytes.as_slice(), false))
    } else {
        None
    };
    if let Some((data, little_endian)) = utf16 {
        let mut units: Vec<_> = data
            .chunks_exact(2)
            .map(|pair| {
                let pair = [pair[0], pair[1]];
                if little_endian {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            })
            .collect();
        if data.len() % 2 != 0 {
            units.push(0xfffd);
        }
        return Ok(String::from_utf16_lossy(&units));
    }
    if let Ok(text) = std::str::from_utf8(&bytes) {
        return Ok(text.trim_start_matches('\u{feff}').to_owned());
    }
    // Latin-1 and Windows-1252 agree outside 0x80..0x9f. Respect an explicit
    // Latin-1 declaration; otherwise preserve Windows punctuation as well.
    let latin1 = String::from_utf8_lossy(&bytes[..bytes.len().min(256)])
        .to_ascii_lowercase()
        .contains("iso-8859-1");
    let windows = [
        '€', '\u{fffd}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{fffd}', 'Ž',
        '\u{fffd}', '\u{fffd}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ',
        '\u{fffd}', 'ž', 'Ÿ',
    ];
    Ok(bytes
        .into_iter()
        .map(|b| {
            if !latin1 && (0x80..=0x9f).contains(&b) {
                windows[(b - 0x80) as usize]
            } else {
                char::from(b)
            }
        })
        .collect())
}
