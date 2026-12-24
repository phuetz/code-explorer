use code_explorer_core::config::languages::SupportedLanguage;

use crate::import_resolvers::rust_lang as rust_resolver;
use crate::import_resolvers::types::{ImportResult, ResolveCtx};
use crate::languages::RustProvider;
use crate::named_bindings::types::NamedBinding;
use crate::provider::{ImportSemantics, LanguageProvider, MroStrategy};

/// Resolve libraries under crates/ from a member or the workspace root. A suffix
/// search can pick an unrelated workspace or a translated Rust module.
pub fn package_root<'a>(
    files: &'a std::collections::HashSet<String>,
    from: &str,
    name: &str,
) -> Option<&'a str> {
    let stem = from.strip_suffix(".rt")?;
    let tree = if stem.starts_with("src/") {
        "crates"
    } else {
        let (package, _) = stem.rsplit_once("/src/")?;
        match package.rsplit_once('/') {
            Some((tree, _)) if tree.rsplit('/').next() == Some("crates") => tree,
            None => "crates",
            _ => return None,
        }
    };
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    files
        .get(&format!("{tree}/{name}/src/lib.rt"))
        .map(String::as_str)
}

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
        let first = raw_path
            .trim_start_matches("::")
            .split("::")
            .next()
            .unwrap_or_default();
        if !matches!(first, "self" | "super" | "crate") {
            if let Some(root) = package_root(ctx.all_file_paths, file_path, first) {
                return ImportResult::Files(vec![root.to_owned()]);
            }
        }
        rust_resolver::resolve_with_extensions(raw_path, file_path, ctx, &[".rt"])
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
