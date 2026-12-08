use crate::import_resolvers::types::{ImportResult, ResolveCtx};
use crate::provider::LanguageProvider;
use code_explorer_core::config::languages::SupportedLanguage;

pub struct CobolProvider;

impl LanguageProvider for CobolProvider {
    fn id(&self) -> SupportedLanguage {
        SupportedLanguage::Cobol
    }
    fn extensions(&self) -> &'static [&'static str] {
        self.id().extensions()
    }
    // COBOL has program/section/paragraph scopes, extracted in ingest::parsing::cobol.
    fn tree_sitter_queries(&self) -> &'static str {
        ""
    }
    fn check_export(&self, _: &str, node_type: &str, _: &[&str]) -> bool {
        node_type == "program_definition"
    }
    fn resolve_import<'a>(&self, raw_path: &str, _: &str, ctx: &ResolveCtx<'a>) -> ImportResult {
        // No invented search order: a duplicate copybook basename is ambiguous.
        // COPY OF/IN and REPLACING are deliberately not emitted by the prototype.
        let matches: Vec<_> = ctx
            .all_file_list
            .iter()
            .filter(|path| {
                let path = std::path::Path::new(path);
                path.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cpy"))
                    && path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(raw_path))
            })
            .cloned()
            .collect();
        if matches.len() == 1 {
            ImportResult::Files(matches)
        } else {
            ImportResult::Unresolved
        }
    }
}
