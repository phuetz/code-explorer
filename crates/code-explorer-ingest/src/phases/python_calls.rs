//! Receiver evidence for Python. An unknown object never falls back to a
//! same-named method on an unrelated class.
use super::{parsing::ExtractedCall, structure::FileEntry};
use code_explorer_core::graph::{KnowledgeGraph, NodeLabel, RelationshipType};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Parser, Tree};

pub(crate) struct PythonIndex {
    trees: HashMap<String, (Tree, String)>,
    classes: HashMap<String, Vec<String>>,
    methods: HashMap<String, HashMap<String, Vec<String>>>,
    bases: HashMap<String, Vec<String>>,
    ambiguous_classes: HashSet<String>,
    imports: HashMap<String, Vec<(String, String)>>,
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
    /// Evidence for a local callable alias: the last assignment before the
    /// call must read an attribute bearing the same name as the local.
    pub(crate) fn attribute_callable_alias(&self, call: &ExtractedCall) -> bool {
        if call.receiver_name.is_some() {
            return false;
        }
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
            return false;
        };
        let mut assignments = Vec::new();
        collect_alias_assignments(scope, &call.called_name, byte, source, &mut assignments);
        assignments
            .into_iter()
            .max_by_key(|(pos, _)| *pos)
            .is_some_and(|(_, alias)| alias)
    }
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

    pub(crate) fn build(files: &[FileEntry], graph: &KnowledgeGraph) -> Self {
        let trees: HashMap<String, (Tree, String)> = files
            .par_iter()
            .filter(|f| f.path.ends_with(".py"))
            .filter_map(|file| {
                let mut parser = Parser::new();
                parser
                    .set_language(&tree_sitter_python::LANGUAGE.into())
                    .expect("Python grammar");
                let tree = parser.parse(&file.content, None)?;
                Some((file.path.clone(), (tree, file.content.clone())))
            })
            .collect();
        let mut classes: HashMap<String, Vec<String>> = HashMap::new();
        for node in graph.iter_nodes().filter(|n| n.label == NodeLabel::Class) {
            classes
                .entry(node.properties.name.clone())
                .or_default()
                .push(node.id.clone());
        }
        let mut methods: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
        for edge in graph
            .iter_relationships()
            .filter(|e| e.rel_type == RelationshipType::HasMethod)
        {
            if let Some(method) = graph.get_node(&edge.target_id) {
                methods
                    .entry(edge.source_id.clone())
                    .or_default()
                    .entry(method.properties.name.clone())
                    .or_default()
                    .push(method.id.clone());
            }
        }
        let mut raw_bases: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut class_counts: HashMap<(String, String), usize> = HashMap::new();
        let mut imports: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (file_path, (tree, source)) in &trees {
            let mut file_imports = Vec::new();
            let mut stack = vec![tree.root_node()];
            while let Some(node) = stack.pop() {
                if node.kind() == "class_definition" {
                    if let Some(name) = node.child_by_field_name("name") {
                        *class_counts
                            .entry((file_path.clone(), text(name, source).to_string()))
                            .or_default() += 1;
                    }
                    if let (Some(name_node), Some(superclasses)) = (
                        node.child_by_field_name("name"),
                        node.child_by_field_name("superclasses"),
                    ) {
                        let class_name = text(name_node, source).to_string();
                        raw_bases
                            .entry((file_path.clone(), class_name))
                            .or_insert_with(|| {
                                let mut cursor = superclasses.walk();
                                superclasses
                                    .named_children(&mut cursor)
                                    .map(|base| text(base, source).to_string())
                                    .collect()
                            });
                    }
                } else if matches!(node.kind(), "import_statement" | "import_from_statement") {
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
                            let n = text(name, source);
                            (n, n)
                        };
                        let mod_tail = module.rsplit('.').next().unwrap_or("").to_string();
                        file_imports.push((mod_tail, local.to_string()));
                    }
                }
                let mut c = node.walk();
                stack.extend(node.named_children(&mut c));
            }
            if !file_imports.is_empty() {
                imports.insert(file_path.clone(), file_imports);
            }
        }
        let mut bases: HashMap<String, Vec<String>> = HashMap::new();
        for class_node in graph.iter_nodes().filter(|n| n.label == NodeLabel::Class) {
            let Some(base_names) = raw_bases.get(&(
                class_node.properties.file_path.clone(),
                class_node.properties.name.clone(),
            )) else {
                continue;
            };
            let mut resolved = Vec::new();
            // Only named repository classes; external/dynamic bases stay unknown.
            for base_name in base_names {
                let candidates: Vec<_> = classes
                    .get(base_name.as_str())
                    .into_iter()
                    .flatten()
                    .filter_map(|id| graph.get_node(id))
                    .collect();
                let local: Vec<_> = candidates
                    .iter()
                    .copied()
                    .filter(|n| n.properties.file_path == class_node.properties.file_path)
                    .collect();
                let candidates = if local.is_empty() { candidates } else { local };
                if candidates.len() == 1 {
                    resolved.push(candidates[0].id.clone());
                }
            }
            if !resolved.is_empty() {
                bases.insert(class_node.id.clone(), resolved);
            }
        }
        // Class IDs omit lexical scope; methods and bases from duplicate names
        // are merged in the graph. Never use that merged evidence as a class.
        let ambiguous_classes = graph
            .iter_nodes()
            .filter(|n| n.label == NodeLabel::Class)
            .filter(|n| {
                class_counts
                    .get(&(n.properties.file_path.clone(), n.properties.name.clone()))
                    .copied()
                    .unwrap_or(0)
                    > 1
            })
            .map(|n| n.id.clone())
            .collect();
        Self {
            trees,
            classes,
            methods,
            bases,
            ambiguous_classes,
            imports,
        }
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
        } else if let Some(ty) =
            inline_constructor_receiver(node, source, receiver, &call.called_name)
        {
            let constructor = ExtractedCall {
                receiver_name: Some(ty.clone()),
                ..call.clone()
            };
            if !self.module_binding_visible(&constructor) {
                return None;
            }
            ty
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
        let classes: Vec<_> = self
            .classes
            .get(&ty)?
            .iter()
            .filter_map(|id| graph.get_node(id))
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
        Some(self.members(&classes[0].id, &call.called_name, &mut HashSet::new()))
    }
    pub(crate) fn module_receiver(&self, file: &str, receiver: &str, target_file: &str) -> bool {
        let Some(file_imports) = self.imports.get(file) else {
            return false;
        };
        let stem = std::path::Path::new(target_file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        for (mod_tail, local) in file_imports {
            if receiver == local && mod_tail == stem {
                return true;
            }
            if receiver.starts_with(&format!("{local}."))
                && receiver.rsplit('.').next() == Some(stem)
            {
                return true;
            }
        }
        false
    }

    fn members(&self, class: &str, name: &str, seen: &mut HashSet<String>) -> Vec<String> {
        if self.ambiguous_classes.contains(class) || !seen.insert(class.into()) {
            return Vec::new();
        }
        let members = self
            .methods
            .get(class)
            .and_then(|methods| methods.get(name))
            .cloned()
            .unwrap_or_default();
        if !members.is_empty() {
            return members;
        }
        let Some(base_ids) = self.bases.get(class) else {
            return Vec::new();
        };
        let mut result = Vec::new();
        for base_id in base_ids {
            result.extend(self.members(base_id, name, seen));
        }
        result.sort();
        result.dedup();
        result
    }
}
fn collect_alias_assignments(
    node: Node<'_>,
    name: &str,
    byte: usize,
    source: &str,
    out: &mut Vec<(usize, bool)>,
) {
    if node.start_byte() >= byte {
        return;
    }
    if node.kind() == "assignment"
        && node
            .child_by_field_name("left")
            .is_some_and(|n| text(n, source) == name)
    {
        fn has_attribute(node: Node<'_>, name: &str, source: &str) -> bool {
            if node.kind() == "attribute" {
                return node
                    .child_by_field_name("attribute")
                    .is_some_and(|n| text(n, source) == name);
            }
            if node.kind() != "boolean_operator" && node.kind() != "parenthesized_expression" {
                return false;
            }
            let mut cursor = node.walk();
            let found = node
                .named_children(&mut cursor)
                .any(|child| has_attribute(child, name, source));
            found
        }
        let alias = node
            .child_by_field_name("right")
            .is_some_and(|rhs| has_attribute(rhs, name, source));
        out.push((node.start_byte(), alias));
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if !matches!(
            child.kind(),
            "function_definition" | "class_definition" | "lambda"
        ) {
            collect_alias_assignments(child, name, byte, source, out);
        }
    }
}
/// `TimestampSigner(...).sign_object()` has the same receiver evidence as
/// `signer = TimestampSigner(...); signer.sign_object()`. Opaque factories
/// stay unresolved; no global method fallback is introduced.
fn inline_constructor_receiver(
    mut node: Node<'_>,
    source: &str,
    receiver: &str,
    method: &str,
) -> Option<String> {
    loop {
        if node.kind() == "attribute"
            && node
                .child_by_field_name("attribute")
                .is_some_and(|n| text(n, source) == method)
        {
            let object = node.child_by_field_name("object")?;
            if object.kind() == "call" && text(object, source) == receiver {
                let function = object.child_by_field_name("function")?;
                if function.kind() == "identifier" {
                    return Some(text(function, source).to_string());
                }
            }
        }
        if node.kind() == "function_definition" {
            return None;
        }
        node = node.parent()?;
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
