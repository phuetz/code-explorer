use code_explorer_core::config::languages::SupportedLanguage;

use crate::import_resolvers::types::{ImportResult, ResolveCtx};
use crate::provider::LanguageProvider;

pub(crate) struct QueryProvider {
    language: SupportedLanguage,
    queries: &'static str,
}

pub(crate) static BASH: QueryProvider = QueryProvider {
    language: SupportedLanguage::Bash,
    queries: r#"
        (function_definition name: (word) @name) @definition.function
        (command name: (command_name (word) @call.name)) @call
    "#,
};

pub(crate) static SCALA: QueryProvider = QueryProvider {
    language: SupportedLanguage::Scala,
    queries: r#"
        (package_clause name: (package_identifier) @name) @definition
        (object_definition name: (_) @name) @definition
        (package_object name: (_) @name) @definition
        (class_definition name: (_) @name) @definition
        (trait_definition name: (_) @name) @definition
        (enum_definition name: (_) @name) @definition
        (function_definition name: (_) @name) @definition
        (function_declaration name: (_) @name) @definition
        (call_expression function: [(identifier) (operator_identifier)] @name) @call
    "#,
    // Parameters, patterns and local values are collected by the ingestion
    // walk, which needs every identifier of a pattern.
};

pub(crate) static SQL: QueryProvider = QueryProvider {
    language: SupportedLanguage::Sql,
    // Tables and columns are already indexed by the ingestion schema phase.
    queries: r#"
        (create_schema (identifier) @name) @definition
        (create_function (object_reference) @name . (function_arguments)) @definition
        (invocation (object_reference) @name) @call
    "#,
};

pub(crate) static HCL: QueryProvider = QueryProvider {
    language: SupportedLanguage::Hcl,
    queries: r#"
        (block (identifier) @name) @definition
    "#,
};

impl LanguageProvider for QueryProvider {
    fn id(&self) -> SupportedLanguage {
        self.language
    }

    fn extensions(&self) -> &'static [&'static str] {
        self.language.extensions()
    }

    fn tree_sitter_queries(&self) -> &'static str {
        self.queries
    }

    fn check_export(&self, _: &str, _: &str, _: &[&str]) -> bool {
        false
    }

    fn resolve_import(&self, _: &str, _: &str, _: &ResolveCtx<'_>) -> ImportResult {
        ImportResult::Unresolved
    }
}
