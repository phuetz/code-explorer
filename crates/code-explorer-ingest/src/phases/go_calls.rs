//! Go calls are scoped by package and receiver, never by an unqualified global name.
use super::{parsing::ExtractedCall, structure::FileEntry};
use code_explorer_core::{
    graph::{types::NodeLabel, KnowledgeGraph},
    symbol::{SymbolDefinition, SymbolTable},
};
use std::{collections::HashMap, path::Path, sync::Arc};
use tree_sitter::{Node, Parser};

mod returns;

#[derive(Default)]
struct GoFile {
    package: String,
    // None means an external import: it still reserves its qualifier.
    imports: HashMap<String, Option<String>>,
    receivers: Vec<(usize, usize, String, String)>,
    locals: Vec<(usize, usize, String)>,
    implicit_imports: Vec<String>,
}

pub(super) struct GoIndex {
    files: HashMap<String, GoFile>,
    returns: returns::GoReturns,
}

fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}
fn text<'a>(node: Node, src: &'a [u8]) -> &'a str {
    node.utf8_text(src).unwrap_or("")
}

impl GoIndex {
    pub fn build(files: &[FileEntry], root: &Path) -> Self {
        let module = std::fs::read_to_string(root.join("go.mod"))
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.trim()
                        .strip_prefix("module ")
                        .map(|p| p.trim().trim_matches('"').to_string())
                })
            });
        let mut index = Self {
            files: HashMap::new(),
            returns: returns::GoReturns::default(),
        };
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_go::LANGUAGE.into())
            .expect("Go grammar");
        let mut trees = Vec::new();
        for file in files.iter().filter(|f| f.path.ends_with(".go")) {
            let Some(tree) = parser.parse(&file.content, None) else {
                continue;
            };
            let src = file.content.as_bytes();
            let mut info = GoFile::default();
            let mut stack = vec![tree.root_node()];
            while let Some(node) = stack.pop() {
                match node.kind() {
                    "package_clause" => {
                        if let Some(name) = node.named_child(0) {
                            info.package = text(name, src).to_string();
                        }
                    }
                    "import_spec" => {
                        if let Some(path) = node.child_by_field_name("path") {
                            let raw = text(path, src).trim_matches(['"', '`']);
                            let alias = node
                                .child_by_field_name("name")
                                .map(|n| text(n, src))
                                .unwrap_or_else(|| raw.rsplit('/').next().unwrap_or(raw));
                            let local = module.as_ref().and_then(|m| {
                                if raw == m {
                                    Some(String::new())
                                } else {
                                    raw.strip_prefix(&format!("{m}/")).map(str::to_string)
                                }
                            });
                            if node.child_by_field_name("name").is_none() {
                                info.implicit_imports.push(alias.to_string());
                            }
                            info.imports.insert(alias.to_string(), local);
                        }
                    }
                    "range_clause" => {
                        let mut cursor = node.walk();
                        let declares = node.children(&mut cursor).any(|child| child.kind() == ":=");
                        if declares {
                            if let (Some(left), Some(body)) = (
                                node.child_by_field_name("left"),
                                node.parent()
                                    .and_then(|parent| parent.child_by_field_name("body")),
                            ) {
                                // Range variables are in scope only in the loop body:
                                // the import still applies in the range expression and
                                // after the loop, including when a block follows it.
                                let mut cursor = left.walk();
                                for name in left.named_children(&mut cursor).filter(|name| {
                                    name.kind() == "identifier" && text(*name, src) != "_"
                                }) {
                                    info.locals.push((
                                        body.start_byte(),
                                        body.end_byte(),
                                        text(name, src).to_string(),
                                    ));
                                }
                            }
                        }
                    }
                    "parameter_declaration" | "var_spec" | "short_var_declaration" => {
                        let mut scope = node.parent();
                        while let Some(parent) = scope {
                            if matches!(
                                parent.kind(),
                                "function_declaration" | "method_declaration" | "func_literal"
                            ) || (node.kind() != "parameter_declaration"
                                && parent.kind() == "block")
                            {
                                break;
                            }
                            scope = parent.parent();
                        }
                        if let Some(scope) = scope {
                            // The declared method receiver is handled with its concrete type.
                            let is_receiver =
                                scope.child_by_field_name("receiver").is_some_and(|r| {
                                    r.start_byte() <= node.start_byte()
                                        && node.end_byte() <= r.end_byte()
                                });
                            if !is_receiver {
                                let mut cursor = node.walk();
                                let names: Vec<_> = if node.kind() == "short_var_declaration" {
                                    node.child_by_field_name("left")
                                        .map(|left| {
                                            let mut c = left.walk();
                                            left.named_children(&mut c)
                                                .filter(|n| n.kind() == "identifier")
                                                .map(|n| text(n, src).to_string())
                                                .collect()
                                        })
                                        .unwrap_or_default()
                                } else {
                                    node.children_by_field_name("name", &mut cursor)
                                        .map(|n| text(n, src).to_string())
                                        .collect()
                                };
                                let start = if node.kind() == "parameter_declaration" {
                                    scope.start_byte()
                                } else {
                                    node.end_byte()
                                };
                                for name in names {
                                    info.locals.push((start, scope.end_byte(), name));
                                }
                            }
                        }
                    }
                    "method_declaration" => {
                        if let Some(recv) = node.child_by_field_name("receiver") {
                            if let Some(param) = recv.named_child(0) {
                                if let (Some(name), Some(ty)) = (
                                    param.child_by_field_name("name"),
                                    param.child_by_field_name("type"),
                                ) {
                                    let mut base = ty;
                                    while matches!(base.kind(), "pointer_type" | "generic_type") {
                                        let Some(child) = base
                                            .child_by_field_name("type")
                                            .or_else(|| base.named_child(0))
                                        else {
                                            break;
                                        };
                                        base = child;
                                    }
                                    if base.kind() == "type_identifier" {
                                        info.receivers.push((
                                            node.start_byte(),
                                            node.end_byte(),
                                            text(name, src).into(),
                                            text(base, src).into(),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
                let mut cursor = node.walk();
                stack.extend(node.named_children(&mut cursor));
            }
            index.files.insert(file.path.clone(), info);
            trees.push((file, tree));
        }
        // An import's default name is the declared package name, which can
        // differ from its directory (including semantic-version suffixes).
        let packages: HashMap<String, String> = index
            .files
            .iter()
            .filter(|(path, _)| !path.ends_with("_test.go"))
            .map(|(path, f)| (dir(path).to_string(), f.package.clone()))
            .collect();
        for file in index.files.values_mut() {
            for alias in &file.implicit_imports {
                if let Some(Some(package_dir)) = file.imports.get(alias) {
                    if let Some(name) = packages.get(package_dir) {
                        if name != alias {
                            let target = file.imports.remove(alias).unwrap();
                            file.imports.insert(name.clone(), target);
                        }
                    }
                }
            }
        }
        index.returns = returns::GoReturns::build(&trees, &index.files);
        index
    }

    pub fn resolve(
        &self,
        call: &ExtractedCall,
        symbols: &SymbolTable,
        graph: &KnowledgeGraph,
    ) -> (Vec<Arc<SymbolDefinition>>, f64, &'static str) {
        let Some(file) = self.files.get(&call.file_path) else {
            return (vec![], 0.0, "go-unresolved-file");
        };
        let defs = symbols.lookup_global(&call.called_name).unwrap_or(&[]);
        let same_package = |d: &&Arc<SymbolDefinition>| {
            dir(&d.file_path) == dir(&call.file_path)
                && self
                    .files
                    .get(&d.file_path)
                    .is_some_and(|f| f.package == file.package)
        };
        let free = |d: &&Arc<SymbolDefinition>| {
            matches!(
                d.symbol_type,
                NodeLabel::Function | NodeLabel::Struct | NodeLabel::Interface | NodeLabel::Class
            )
        };
        let resolve_method_owner = |receiver: &returns::TypeRef| {
            let Some((package, owner_name)) =
                self.returns.method_owner(receiver, &call.called_name)
            else {
                return Vec::new();
            };
            let same_caller_package =
                self.returns.package_of(&call.file_path) == Some(package.as_str());
            defs.iter()
                .filter(|definition| {
                    definition.symbol_type == NodeLabel::Method
                        && (same_caller_package || definition.is_exported)
                        && self.returns.package_of(&definition.file_path) == Some(package.as_str())
                        && definition
                            .owner_id
                            .as_deref()
                            .and_then(|id| graph.get_node(id))
                            .is_some_and(|node| node.properties.name == owner_name)
                })
                .cloned()
                .collect()
        };
        if let Some(receiver) = call.receiver_name.as_deref() {
            let shadowed = file.locals.iter().any(|(start, end, name)| {
                name == receiver && call.start_byte.is_some_and(|p| *start <= p && p < *end)
            });
            // A declared method receiver takes precedence over a package alias.
            if let Some((_, _, _, ty)) = file.receivers.iter().find(|(start, end, name, _)| {
                !shadowed
                    && name == receiver
                    && call.start_byte.is_some_and(|p| *start <= p && p < *end)
            }) {
                let mut candidates: Vec<_> = defs
                    .iter()
                    .filter(same_package)
                    .filter(|d| {
                        d.symbol_type == NodeLabel::Method
                            && d.owner_id
                                .as_ref()
                                .and_then(|id| graph.get_node(id))
                                .is_some_and(|n| &n.properties.name == ty)
                    })
                    .cloned()
                    .collect();
                if candidates.is_empty() {
                    if let Some(package) = self.returns.package_of(&call.file_path) {
                        candidates = resolve_method_owner(&(package.to_owned(), ty.clone()));
                    }
                }
                return (candidates, 0.9, "go-declared-receiver");
            }
            if let Some(package_dir) = file.imports.get(receiver).filter(|_| !shadowed) {
                let Some(package_dir) = package_dir else {
                    return (vec![], 0.0, "go-external-package");
                };
                let candidates = defs
                    .iter()
                    .filter(free)
                    .filter(|d| {
                        dir(&d.file_path) == package_dir
                            && d.is_exported
                            && !d.file_path.ends_with("_test.go")
                    })
                    .cloned()
                    .collect();
                return (candidates, 0.95, "go-qualified-package");
            }
            if let Some(receiver_type) = self.returns.receiver_type(call) {
                return (
                    resolve_method_owner(&receiver_type),
                    0.9,
                    "go-concrete-return-flow",
                );
            }
            // No concrete receiver type: a unique method name is only a hint.
            // In particular h.Highlight() is not evidence of self recursion.
            let candidates = defs
                .iter()
                .filter(|d| {
                    d.file_path.ends_with(".go")
                        && d.symbol_type == NodeLabel::Method
                        && d.node_id != call.source_id
                })
                .cloned()
                .collect();
            return (candidates, 0.35, "go-untyped-receiver-candidate");
        }
        let candidates = defs
            .iter()
            .filter(same_package)
            .filter(free)
            .cloned()
            .collect();
        (candidates, 0.95, "go-same-package")
    }
}
