use code_explorer_core::config::languages::SupportedLanguage;

use crate::import_resolvers::rust_lang as rust_resolver;
use crate::import_resolvers::types::{ImportResult, ResolveCtx};
use crate::languages::RustProvider;
use crate::named_bindings::types::NamedBinding;
use crate::provider::{ImportSemantics, LanguageProvider, MroStrategy};

pub struct RattleProvider;

impl LanguageProvider for RattleProvider {
    fn id(&self) -> SupportedLanguage {
        SupportedLanguage::Rattle
    }

    fn extensions(&self) -> &'static [&'static str] {
        &[".rt"]
    }

    fn tree_sitter_queries(&self) -> &'static str {
        RustProvider.tree_sitter_queries()
    }

    fn check_export(&self, node_text: &str, node_type: &str, ancestors: &[&str]) -> bool {
        RustProvider.check_export(node_text, node_type, ancestors)
    }

    fn resolve_import<'a>(
        &self,
        raw_path: &str,
        file_path: &str,
        ctx: &ResolveCtx<'a>,
    ) -> ImportResult {
        rust_resolver::resolve_with_extensions(raw_path, file_path, ctx, &[".rt", ".rs"])
    }

    fn import_semantics(&self) -> ImportSemantics {
        RustProvider.import_semantics()
    }

    fn extract_named_bindings(&self, import_text: &str) -> Option<Vec<NamedBinding>> {
        RustProvider.extract_named_bindings(import_text)
    }

    fn mro_strategy(&self) -> MroStrategy {
        RustProvider.mro_strategy()
    }
}
