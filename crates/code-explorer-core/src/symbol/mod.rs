pub mod definition;
pub mod selection;
pub mod table;

pub use definition::SymbolDefinition;
pub use table::SymbolTable;
/// Renaming replaces one identifier, never a source fragment.
pub fn is_valid_replacement_name(name: &str) -> bool {
    static IDENT: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"^(?:@|r#)?[_$\p{XID_Start}][_$\p{XID_Continue}]*$").unwrap()
    });
    IDENT.is_match(name)
}

#[cfg(test)]
mod replacement_tests {
    #[test]
    fn rename_only_accepts_identifiers() {
        for name in [
            "Bar",
            "_bar2",
            "$value",
            "@class",
            "r#type",
            "Élément",
            "变量",
        ] {
            assert!(super::is_valid_replacement_name(name), "{name}");
        }
        for name in [
            "",
            " Bar",
            "Bar ",
            "Bar();\nmalicious()",
            "Foo.Bar",
            "123Bar",
            "Bar/*x*/",
        ] {
            assert!(!super::is_valid_replacement_name(name), "{name}");
        }
    }
}
