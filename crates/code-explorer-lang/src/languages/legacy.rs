//! Legacy extraction and indexed resolution live together in ingest::phases::parsing.
use crate::import_resolvers::types::{ImportResult, ResolveCtx};
use crate::provider::LanguageProvider;
use code_explorer_core::config::languages::SupportedLanguage;

pub struct LegacyProvider(SupportedLanguage);
pub static VB6: LegacyProvider = LegacyProvider(SupportedLanguage::Vb6);
pub static FORTRAN: LegacyProvider = LegacyProvider(SupportedLanguage::Fortran);

impl LanguageProvider for LegacyProvider {
    fn id(&self) -> SupportedLanguage {
        self.0
    }
    fn extensions(&self) -> &'static [&'static str] {
        self.0.extensions()
    }
    fn tree_sitter_queries(&self) -> &'static str {
        ""
    }
    fn check_export(&self, _: &str, _: &str, _: &[&str]) -> bool {
        false
    }
    fn resolve_import<'a>(&self, _: &str, _: &str, _: &ResolveCtx<'a>) -> ImportResult {
        ImportResult::Unresolved
    }
}
