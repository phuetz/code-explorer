use code_explorer_core::config::languages::SupportedLanguage;
use tree_sitter::Language;

/// Get the tree-sitter Language for a supported language.
pub fn get_language(lang: SupportedLanguage) -> Language {
    match lang {
        SupportedLanguage::Vb6 => tree_sitter_vb6::LANGUAGE.into(),
        SupportedLanguage::Fortran => tree_sitter_fortran::LANGUAGE.into(),
        SupportedLanguage::Cobol => tree_sitter_cobol::LANGUAGE.into(),
        SupportedLanguage::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        SupportedLanguage::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        SupportedLanguage::Python => tree_sitter_python::LANGUAGE.into(),
        SupportedLanguage::Java => tree_sitter_java::LANGUAGE.into(),
        SupportedLanguage::C => tree_sitter_c::LANGUAGE.into(),
        SupportedLanguage::CPlusPlus => tree_sitter_cpp::LANGUAGE.into(),
        SupportedLanguage::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
        SupportedLanguage::Go => tree_sitter_go::LANGUAGE.into(),
        SupportedLanguage::Rust | SupportedLanguage::Rattle => tree_sitter_rust::LANGUAGE.into(),
        SupportedLanguage::Php => tree_sitter_php::LANGUAGE_PHP.into(),
        SupportedLanguage::Ruby => tree_sitter_ruby::LANGUAGE.into(),

        #[cfg(feature = "kotlin")]
        SupportedLanguage::Kotlin => tree_sitter_kotlin_ng::LANGUAGE.into(),
        #[cfg(not(feature = "kotlin"))]
        SupportedLanguage::Kotlin => tree_sitter_c::LANGUAGE.into(),

        #[cfg(feature = "swift")]
        SupportedLanguage::Swift => tree_sitter_swift::LANGUAGE.into(),
        #[cfg(not(feature = "swift"))]
        SupportedLanguage::Swift => tree_sitter_c::LANGUAGE.into(),

        #[cfg(feature = "bash")]
        SupportedLanguage::Bash => tree_sitter_bash::LANGUAGE.into(),
        #[cfg(not(feature = "bash"))]
        SupportedLanguage::Bash => tree_sitter_c::LANGUAGE.into(),

        #[cfg(feature = "scala")]
        SupportedLanguage::Scala => tree_sitter_scala::LANGUAGE.into(),
        #[cfg(not(feature = "scala"))]
        SupportedLanguage::Scala => tree_sitter_c::LANGUAGE.into(),

        #[cfg(feature = "sql")]
        SupportedLanguage::Sql => tree_sitter_sequel::LANGUAGE.into(),
        #[cfg(not(feature = "sql"))]
        SupportedLanguage::Sql => tree_sitter_c::LANGUAGE.into(),

        #[cfg(feature = "hcl")]
        SupportedLanguage::Hcl => tree_sitter_hcl::LANGUAGE.into(),
        #[cfg(not(feature = "hcl"))]
        SupportedLanguage::Hcl => tree_sitter_c::LANGUAGE.into(),

        // Razor files (.cshtml / .razor) reuse the C# grammar.
        // Razor-specific directives are extracted via regex preprocessing.
        SupportedLanguage::Razor => tree_sitter_c_sharp::LANGUAGE.into(),
    }
}

/// Get the tree-sitter language for a specific file.
///
/// TypeScript and TSX share the same project language in Code Explorer, but
/// tree-sitter exposes separate grammars. Use the TSX grammar only for `.tsx`
/// files so ordinary `.ts` parsing and all other languages keep their current
/// behavior.
pub fn get_language_for_file(lang: SupportedLanguage, file_path: &str) -> Language {
    if lang == SupportedLanguage::TypeScript && file_path.to_lowercase().ends_with(".tsx") {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    } else {
        get_language(lang)
    }
}

/// Check if a language has a real grammar available (not a fallback).
pub fn is_language_available(lang: SupportedLanguage) -> bool {
    match lang {
        #[cfg(not(feature = "kotlin"))]
        SupportedLanguage::Kotlin => false,
        #[cfg(not(feature = "swift"))]
        SupportedLanguage::Swift => false,
        SupportedLanguage::Bash => cfg!(feature = "bash"),
        SupportedLanguage::Scala => cfg!(feature = "scala"),
        SupportedLanguage::Sql => cfg!(feature = "sql"),
        SupportedLanguage::Hcl => cfg!(feature = "hcl"),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_language_all_available() {
        for lang in SupportedLanguage::all() {
            let ts_lang = get_language(*lang);
            // All languages should have at least some node kinds
            assert!(
                ts_lang.node_kind_count() > 0,
                "Language {:?} has no node kinds",
                lang
            );
        }
    }

    #[test]
    fn test_is_language_available() {
        assert!(is_language_available(SupportedLanguage::JavaScript));
        assert!(is_language_available(SupportedLanguage::TypeScript));
        assert!(is_language_available(SupportedLanguage::Python));
        assert!(is_language_available(SupportedLanguage::Java));
        assert!(is_language_available(SupportedLanguage::Rust));
        assert!(is_language_available(SupportedLanguage::Rattle));

        #[cfg(feature = "kotlin")]
        assert!(is_language_available(SupportedLanguage::Kotlin));
        #[cfg(not(feature = "kotlin"))]
        assert!(!is_language_available(SupportedLanguage::Kotlin));

        #[cfg(feature = "swift")]
        assert!(is_language_available(SupportedLanguage::Swift));
        #[cfg(not(feature = "swift"))]
        assert!(!is_language_available(SupportedLanguage::Swift));
    }

    /// Every grammar compiled into the binary must match the tree-sitter ABI
    /// of the core library and accept its symbol queries. A grammar built for a
    /// newer ABI is refused at `set_language`, and indexing then silently
    /// yields zero symbols for that language (seen with tree-sitter-swift 0.7).
    #[test]
    fn test_every_available_grammar_loads_and_compiles_its_queries() {
        for lang in SupportedLanguage::all() {
            if !is_language_available(*lang) {
                continue;
            }
            let ts_lang = get_language(*lang);
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&ts_lang)
                .unwrap_or_else(|e| panic!("grammar {lang:?} refused by tree-sitter: {e}"));
            let queries = code_explorer_lang::registry::get_provider(*lang).tree_sitter_queries();
            tree_sitter::Query::new(&ts_lang, queries)
                .unwrap_or_else(|e| panic!("queries of {lang:?} do not compile: {e}"));
        }
    }

    #[test]
    fn test_parser_can_use_language() {
        let lang = get_language(SupportedLanguage::JavaScript);
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&lang)
            .expect("Failed to set JavaScript language");

        let tree = parser.parse("function hello() {}", None).unwrap();
        assert!(!tree.root_node().has_error());
    }

    #[test]
    fn test_typescript_uses_tsx_grammar_for_tsx_files() {
        let lang = get_language_for_file(SupportedLanguage::TypeScript, "src/App.tsx");
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();

        let tree = parser
            .parse("export function App() { return <main>Hello</main>; }", None)
            .unwrap();
        assert!(!tree.root_node().has_error());
    }

    #[test]
    fn test_typescript_uses_plain_grammar_for_ts_files() {
        let lang = get_language_for_file(SupportedLanguage::TypeScript, "src/app.ts");
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&lang).unwrap();

        let tree = parser
            .parse("export function app() { return 1; }", None)
            .unwrap();
        assert!(!tree.root_node().has_error());
    }
}
