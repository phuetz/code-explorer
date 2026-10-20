//! Receiver evidence for Python. An unknown object never falls back to a
//! same-named method on an unrelated class.
use super::{parsing::ExtractedCall, structure::FileEntry};
use code_explorer_core::graph::{KnowledgeGraph, NodeLabel, RelationshipType};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Parser, Tree};

pub(crate) struct PythonIndex {
    trees: HashMap<String, (Tree, String)>,
}
fn text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}
fn parent_kind<'a>(mut node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    loop {
        if node.kind() == kind {
            return Some(node);
        }
        node = node.parent()?;
    }
}
impl PythonIndex {
    /// Reject function-local parameters and assignments shadowing an imported
    /// module. Python determines local bindings for the whole function scope.
    pub(crate) fn module_binding_visible(&self, call: &ExtractedCall) -> bool {
        let Some(receiver) = call.receiver_name.as_deref() else {
            return false;
        };
        let Some((tree, source)) = self.trees.get(&call.file_path) else {
            return false;
        };
        let Some(byte) = call.start_byte else {
            return false;
        };
        let Some(node) = tree.root_node().descendant_for_byte_range(byte, byte) else {
            return false;
        };
        let Some(scope) = parent_kind(node, "function_definition") else {
            return true;
        };
        let root = receiver.split('.').next().unwrap_or(receiver);
        if let Some(parameters) = scope.child_by_field_name("parameters") {
            let mut stack = vec![parameters];
            while let Some(node) = stack.pop() {
                if node.kind() == "identifier" && text(node, source) == root {
                    return false;
                }
                let mut c = node.walk();
                stack.extend(node.named_children(&mut c));
            }
        }
        let mut assignments = Vec::new();
        collect_assignments(scope, root, usize::MAX, source, &mut assignments);
        assignments.is_empty()
    }

    pub(crate) fn build(files: &[FileEntry]) -> Self {
        let mut trees = HashMap::new();
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .expect("Python grammar");
        for file in files.iter().filter(|f| f.path.ends_with(".py")) {
            if let Some(tree) = parser.parse(&file.content, None) {
                trees.insert(file.path.clone(), (tree, file.content.clone()));
            }
        }
        Self { trees }
    }
    /// None means the receiver is unknown, not that a global method is viable.
    pub(crate) fn resolve(
        &self,
        call: &ExtractedCall,
        graph: &KnowledgeGraph,
    ) -> Option<Vec<String>> {
        let receiver = call.receiver_name.as_deref()?;
        let (tree, source) = self.trees.get(&call.file_path)?;
        let byte = call.start_byte?;
        let node = tree.root_node().descendant_for_byte_range(byte, byte)?;
        let ty = if matches!(receiver, "self" | "cls") {
            text(
                parent_kind(node, "class_definition")?.child_by_field_name("name")?,
                source,
            )
            .to_string()
        } else {
            let scope = parent_kind(node, "function_definition").unwrap_or(tree.root_node());
            let mut assignments = Vec::new();
            collect_assignments(scope, receiver, byte, source, &mut assignments);
            if let Some((_, ty)) = assignments.into_iter().max_by_key(|(pos, _)| *pos) {
                // An opaque reassignment shadows an earlier constructor.
                ty?
            } else {
                receiver.to_string()
            }
        };
        let classes: Vec<_> = graph
            .iter_nodes()
            .filter(|n| n.label == NodeLabel::Class && n.properties.name == ty)
            .collect();
        let local: Vec<_> = classes
            .iter()
            .copied()
            .filter(|n| n.properties.file_path == call.file_path)
            .collect();
        let classes = if local.is_empty() { classes } else { local };
        if classes.len() != 1 {
            return None;
        }
        Some(self.members(
            graph,
            &classes[0].id,
            &call.called_name,
            &mut HashSet::new(),
        ))
    }
    pub(crate) fn module_receiver(&self, file: &str, receiver: &str, target_file: &str) -> bool {
        let Some((tree, source)) = self.trees.get(file) else {
            return false;
        };
        let stem = std::path::Path::new(target_file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if matches!(node.kind(), "import_statement" | "import_from_statement") {
                let mut c = node.walk();
                for name in node.children_by_field_name("name", &mut c) {
                    let (module, local) = if name.kind() == "aliased_import" {
                        let Some(module) = name.child_by_field_name("name") else {
                            continue;
                        };
                        let Some(alias) = name.child_by_field_name("alias") else {
                            continue;
                        };
                        (text(module, source), text(alias, source))
                    } else {
                        let name = text(name, source);
                        (name, name)
                    };
                    if receiver == local && module.rsplit('.').next() == Some(stem) {
                        return true;
                    }
                    if receiver.starts_with(&format!("{local}."))
                        && receiver.rsplit('.').next() == Some(stem)
                    {
                        return true;
                    }
                }
            }
            let mut c = node.walk();
            stack.extend(node.named_children(&mut c));
        }
        false
    }

    fn members(
        &self,
        graph: &KnowledgeGraph,
        class: &str,
        name: &str,
        seen: &mut HashSet<String>,
    ) -> Vec<String> {
        if !seen.insert(class.into()) {
            return Vec::new();
        }
        let members: Vec<_> = graph
            .iter_relationships()
            .filter(|r| r.source_id == class && r.rel_type == RelationshipType::HasMethod)
            .filter(|r| {
                graph
                    .get_node(&r.target_id)
                    .is_some_and(|n| n.properties.name == name)
            })
            .map(|r| r.target_id.clone())
            .collect();
        if !members.is_empty() {
            return members;
        }
        let Some(class_node) = graph.get_node(class) else {
            return Vec::new();
        };
        let Some((tree, source)) = self.trees.get(&class_node.properties.file_path) else {
            return Vec::new();
        };
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.kind() == "class_definition"
                && node
                    .child_by_field_name("name")
                    .is_some_and(|n| text(n, source) == class_node.properties.name)
            {
                if let Some(bases) = node.child_by_field_name("superclasses") {
                    let mut result = Vec::new();
                    let mut cursor = bases.walk();
                    // Only named repository classes; external/dynamic bases stay unknown.
                    for base in bases.named_children(&mut cursor) {
                        let candidates: Vec<_> = graph
                            .iter_nodes()
                            .filter(|n| {
                                n.label == NodeLabel::Class
                                    && n.properties.name == text(base, source)
                            })
                            .collect();
                        if candidates.len() == 1 {
                            result.extend(self.members(graph, &candidates[0].id, name, seen));
                        }
                    }
                    result.sort();
                    result.dedup();
                    return result;
                }
            }
            let mut c = node.walk();
            stack.extend(node.named_children(&mut c));
        }
        Vec::new()
    }
}
fn collect_assignments(
    node: Node<'_>,
    receiver: &str,
    byte: usize,
    source: &str,
    out: &mut Vec<(usize, Option<String>)>,
) {
    if node.start_byte() >= byte {
        return;
    }
    if node.kind() == "assignment"
        && node
            .child_by_field_name("left")
            .is_some_and(|n| text(n, source) == receiver)
    {
        let ty = node
            .child_by_field_name("type")
            .map(|n| text(n, source).to_string())
            .or_else(|| {
                let rhs = node.child_by_field_name("right")?;
                if rhs.kind() != "call" {
                    return None;
                }
                let function = rhs.child_by_field_name("function")?;
                (function.kind() == "identifier").then(|| text(function, source).to_string())
            });
        out.push((node.start_byte(), ty));
    }
    let mut c = node.walk();
    for child in node.named_children(&mut c) {
        if !matches!(
            child.kind(),
            "function_definition" | "class_definition" | "lambda"
        ) {
            collect_assignments(child, receiver, byte, source, out);
        }
    }
}
