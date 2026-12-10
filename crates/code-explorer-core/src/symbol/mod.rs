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

/// Renaming rewrites every whole-word occurrence of the target name. That
/// is wrong for a dotted Terraform/HCL address (`aws_vpc.main` is declared
/// as `resource "aws_vpc" "main"` and only its last label can change) and
/// for a dotted file or folder name (the edits would not move the file).
/// Returns what such a target is; any other name keeps whole-word renaming,
/// including shell functions such as `deploy-prod` or `deploy.prod`.
pub fn unsupported_rename_target(node: &crate::graph::types::GraphNode) -> Option<&'static str> {
    use crate::config::languages::SupportedLanguage;
    use crate::graph::types::NodeLabel;

    if !node.properties.name.contains('.') {
        return None;
    }
    if matches!(node.label, NodeLabel::File | NodeLabel::Folder) {
        return Some("a file or folder name");
    }
    (SupportedLanguage::from_filename(&node.properties.file_path) == Some(SupportedLanguage::Hcl))
        .then_some("a Terraform/HCL address")
}

#[cfg(test)]
mod replacement_tests {
    use crate::graph::types::{GraphNode, NodeLabel, NodeProperties};

    fn node(label: NodeLabel, name: &str, file_path: &str) -> GraphNode {
        GraphNode {
            id: format!("{}:{file_path}:{name}", label.as_str()),
            label,
            properties: NodeProperties {
                name: name.into(),
                file_path: file_path.into(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn rename_refuses_only_hcl_addresses_and_dotted_files() {
        for (label, name, path) in [
            (NodeLabel::CodeElement, "aws_vpc.main", "infra/main.tf"),
            (NodeLabel::Variable, "var.region", "vars.tfvars"),
            (NodeLabel::Module, "module.vpc", "stack.hcl"),
            (NodeLabel::File, "outputs.tf", "outputs.tf"),
            (NodeLabel::Folder, "app.v2", "app.v2"),
        ] {
            assert!(
                super::unsupported_rename_target(&node(label, name, path)).is_some(),
                "{name}"
            );
        }
        for (label, name, path) in [
            (NodeLabel::Function, "deploy.prod", "scripts/deploy.sh"),
            (NodeLabel::Function, "deploy-prod", "scripts/deploy.sh"),
            (NodeLabel::Method, "valid?", "lib/user.rb"),
            (NodeLabel::Function, "trace", "db/schema.sql"),
            (NodeLabel::File, "Makefile", "Makefile"),
            (NodeLabel::CodeElement, "terraform", "infra/main.tf"),
        ] {
            assert_eq!(
                super::unsupported_rename_target(&node(label, name, path)),
                None,
                "{name}"
            );
        }
    }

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
