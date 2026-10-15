//! Language of the generated documents (`generate --lang fr|en`).
//!
//! Every fixed text a generator writes into a deliverable (headings, table
//! headers, labels, sentences, PDF cover, DOCX title page) goes through
//! [`tr`] or [`trf!`], so a document is entirely in one language. The language
//! is per thread: `generate::run` sets it for the whole command with
//! [`set`], and tests can switch it without affecting each other.

use std::cell::Cell;

use anyhow::{bail, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DocLang {
    #[default]
    Fr,
    En,
}

impl DocLang {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "fr" | "french" | "francais" | "français" => Ok(Self::Fr),
            "en" | "english" => Ok(Self::En),
            other => bail!("Unsupported document language '{other}': use fr or en"),
        }
    }

    /// ISO 639-1 code, as used by `<html lang>` and the enrichment prompts.
    pub fn code(self) -> &'static str {
        match self {
            Self::Fr => "fr",
            Self::En => "en",
        }
    }
}

thread_local! {
    static CURRENT: Cell<DocLang> = const { Cell::new(DocLang::Fr) };
}

/// Language of the document being generated on this thread.
pub fn current() -> DocLang {
    CURRENT.with(Cell::get)
}

/// Pick the fixed text for the current document language.
pub fn tr(fr: &'static str, en: &'static str) -> &'static str {
    match current() {
        DocLang::Fr => fr,
        DocLang::En => en,
    }
}

/// `format!` in the current document language:
/// `trf!("{} fichiers", "{} files", count)`. Only the selected branch is
/// evaluated, so the arguments are evaluated once.
#[macro_export]
macro_rules! trf {
    ($fr:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        match $crate::commands::doc_lang::current() {
            $crate::commands::doc_lang::DocLang::Fr => format!($fr $(, $arg)*),
            $crate::commands::doc_lang::DocLang::En => format!($en $(, $arg)*),
        }
    };
}

/// Restores the previous language when dropped.
#[must_use = "the language is reset as soon as the guard is dropped"]
pub struct DocLangGuard {
    previous: DocLang,
}

/// Set the document language for this thread until the guard is dropped.
pub fn set(lang: DocLang) -> DocLangGuard {
    let previous = CURRENT.with(|cell| cell.replace(lang));
    DocLangGuard { previous }
}

impl Drop for DocLangGuard {
    fn drop(&mut self) {
        CURRENT.with(|cell| cell.set(self.previous));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn french_is_the_default_and_guards_restore_it() {
        assert_eq!(current(), DocLang::Fr);
        assert_eq!(tr("Fichiers", "Files"), "Fichiers");
        {
            let _en = set(DocLang::En);
            assert_eq!(tr("Fichiers", "Files"), "Files");
            assert_eq!(trf!("{} fichiers", "{} files", 3), "3 files");
        }
        assert_eq!(current(), DocLang::Fr);
        assert_eq!(trf!("{} fichiers", "{} files", 3), "3 fichiers");
    }

    #[test]
    fn parse_accepts_fr_and_en_only() {
        assert_eq!(DocLang::parse("FR").unwrap(), DocLang::Fr);
        assert_eq!(DocLang::parse("en").unwrap(), DocLang::En);
        assert!(DocLang::parse("auto").is_err());
        assert!(DocLang::parse("de").is_err());
    }
}
