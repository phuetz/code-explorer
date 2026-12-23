//! C# receiver resolution uses lexical declarations and exact member ownership.
//! Interface dispatch stays explicit: CALLS targets the contract; IMPLEMENTS
//! points from the implementing method to that contract.
use std::collections::{HashMap, HashSet};

use code_explorer_core::graph::{GraphRelationship, KnowledgeGraph, NodeLabel, RelationshipType};
use code_explorer_core::id::generate_id;
use rayon::prelude::*;
use tree_sitter::{Node, Parser};

use super::parsing::ExtractedCall;
use super::structure::FileEntry;

fn text(node: Node<'_>, source: &[u8]) -> String {
    node.utf8_text(source).unwrap_or("").to_string()
}

fn enclosing<'a>(mut node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    loop {
        if kinds.contains(&node.kind()) {
            return Some(node);
        }
        node = node.parent()?;
    }
}

const TYPES: &[&str] = &[
    "class_declaration",
    "interface_declaration",
    "struct_declaration",
    "record_declaration",
];
const CALLABLES: &[&str] = &[
    "method_declaration",
    "constructor_declaration",
    "local_function_statement",
    "lambda_expression",
];

fn type_parameters(node: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut c = node.walk();
    let list = node
        .named_children(&mut c)
        .find(|n| n.kind() == "type_parameter_list");
    list.map(|list| {
        let mut c = list.walk();
        list.named_children(&mut c)
            .filter_map(|n| n.child_by_field_name("name"))
            .map(|n| text(n, source))
            .collect()
    })
    .unwrap_or_default()
}

fn type_component(node: Node<'_>, source: &[u8]) -> Option<String> {
    let name = text(node.child_by_field_name("name")?, source);
    let arity = type_parameters(node, source).len();
    Some(if arity == 0 {
        name
    } else {
        format!("{name}`{arity}")
    })
}

pub(crate) fn type_id(node: Node<'_>, file: &str, source: &[u8], label: &str) -> Option<String> {
    let declaration = enclosing(node, TYPES)?;
    Some(generate_id(
        label,
        &format!("{file}:{}", type_component(declaration, source)?),
    ))
}

fn parameter_types(node: Node<'_>, source: &[u8]) -> Vec<String> {
    let Some(params) = node.child_by_field_name("parameters") else {
        return Vec::new();
    };
    let mut cursor = params.walk();
    params
        .named_children(&mut cursor)
        .filter(|p| p.kind() == "parameter")
        .map(|p| {
            let ty = p
                .child_by_field_name("type")
                .map(|t| text(t, source))
                .unwrap_or_default();
            // ref/out/in are part of an overload's identity.
            let mut c = p.walk();
            let modifier = p
                .named_children(&mut c)
                .find(|n| {
                    n.kind() == "modifier"
                        && matches!(text(*n, source).as_str(), "ref" | "out" | "in")
                })
                .map(|n| format!("{} ", text(n, source)))
                .unwrap_or_default();
            format!("{modifier}{}", ty.split_whitespace().collect::<String>())
        })
        .collect()
}

/// Definitions and their call sources must use exactly the same C# identity.
/// Include lexical owners and parameter types to keep homonyms/overloads apart.
pub(crate) fn callable_id(
    name: Node<'_>,
    file: &str,
    source: &[u8],
    label: &str,
) -> Option<String> {
    let decl = enclosing(name, CALLABLES)?;
    let mut owners = Vec::new();
    let mut parent = decl.parent();
    while let Some(node) = parent {
        if TYPES.contains(&node.kind()) || CALLABLES.contains(&node.kind()) {
            if let Some(n) = node.child_by_field_name("name") {
                owners.push(if TYPES.contains(&node.kind()) {
                    type_component(node, source)?
                } else {
                    text(n, source)
                });
            }
        }
        parent = node.parent();
    }
    owners.reverse();
    let explicit = {
        let mut c = decl.walk();
        let result = decl
            .named_children(&mut c)
            .find(|n| n.kind() == "explicit_interface_specifier")
            .map(|n| text(n, source))
            .unwrap_or_default();
        result
    };
    let generic = {
        let mut c = decl.walk();
        let result = decl
            .named_children(&mut c)
            .find(|n| n.kind() == "type_parameter_list")
            .map(|n| text(n, source).split_whitespace().collect::<String>())
            .unwrap_or_default();
        result
    };
    Some(generate_id(
        label,
        &format!(
            "{file}:{}:{explicit}{}{generic}({})",
            owners.join("."),
            text(name, source),
            parameter_types(decl, source).join(",")
        ),
    ))
}

#[derive(Clone)]
struct Binding {
    name: String,
    ty: String,
    start: usize,
    end: usize,
    declared: usize,
    field: bool,
    initializer: Option<InitialValue>,
    inference: Option<(String, f64)>,
}

#[derive(Clone)]
enum InitialValue {
    Call {
        receiver: String,
        method: String,
        awaited: bool,
        arity: usize,
    },
    Alias(String),
}

#[derive(Clone)]
struct TypeScope {
    id: String,
    name: String,
    start: usize,
    end: usize,
    namespace: String,
    parameters: Vec<String>,
    containing_types: Vec<String>,
    declaration_kind: String,
    partial: bool,
}

#[derive(Clone)]
struct Member {
    id: String,
    owner: String,
    name: String,
    params: Vec<String>,
    explicit: Option<String>,
    required: usize,
    variadic: bool,
    can_implement: bool,
    generic_parameters: Vec<String>,
    return_type: String,
    extension: bool,
}

#[derive(Default)]
struct Arguments {
    values: Vec<(String, Option<String>)>, // expression text, explicit/literal type
    generic_types: Vec<String>,
    named: bool,
}

#[derive(Default)]
pub(crate) struct CsharpIndex {
    bindings: HashMap<String, Vec<Binding>>,
    scopes: HashMap<String, Vec<TypeScope>>,
    members: Vec<Member>,
    /// Positions in `members`, in order. Every call asks for one name: reading
    /// the whole list each time made large solutions take minutes.
    members_by_name: HashMap<String, Vec<usize>>,
    types: HashMap<String, Vec<TypeScope>>,
    parents: Vec<(String, String, String, usize)>,
    /// Positions in `parents` of the bases each type declares.
    parents_by_child: HashMap<String, Vec<usize>>,
    arguments: HashMap<(String, usize), Arguments>,
    imports: HashMap<String, HashSet<String>>,
    file_namespaces: HashMap<String, String>,
}

impl CsharpIndex {
    pub(crate) fn build(files: &[FileEntry]) -> Self {
        // Trees weigh far more than their sources: hold one batch at a time.
        const BATCH: usize = 256;
        let sources: Vec<_> = files.iter().filter(|f| f.path.ends_with(".cs")).collect();
        let mut index = Self::default();
        for batch in sources.chunks(BATCH) {
            let trees: Vec<_> = batch
                .par_iter()
                .map(|file| {
                    let mut parser = Parser::new();
                    parser
                        .set_language(&crate::grammar::get_language_for_file(
                            code_explorer_core::config::languages::SupportedLanguage::CSharp,
                            &file.path,
                        ))
                        .ok()?;
                    parser.parse(&file.content, None)
                })
                .collect();
            for (file, tree) in batch.iter().zip(trees) {
                if let Some(tree) = tree {
                    index.collect(tree.root_node(), &file.path, file.content.as_bytes());
                }
            }
        }
        for (position, member) in index.members.iter().enumerate() {
            index
                .members_by_name
                .entry(member.name.clone())
                .or_default()
                .push(position);
        }
        for (position, (child, ..)) in index.parents.iter().enumerate() {
            index
                .parents_by_child
                .entry(child.clone())
                .or_default()
                .push(position);
        }
        index.infer_bindings();
        index
    }

    fn collect(&mut self, node: Node<'_>, file: &str, source: &[u8]) {
        if node.kind() == "compilation_unit" {
            let mut cursor = node.walk();
            if let Some(namespace) = node
                .named_children(&mut cursor)
                .find(|n| n.kind() == "file_scoped_namespace_declaration")
            {
                if let Some(name) = namespace.child_by_field_name("name") {
                    self.file_namespaces.insert(file.into(), text(name, source));
                }
            };
        }
        if node.kind() == "using_directive" {
            let directive = text(node, source);
            if let Some(namespace) = directive.trim().strip_prefix("using ") {
                let namespace = namespace.trim().trim_end_matches(';').trim();
                if !namespace.contains('=') && !namespace.starts_with("static ") {
                    self.imports
                        .entry(file.to_string())
                        .or_default()
                        .insert(namespace.to_string());
                }
            }
        }

        if TYPES.contains(&node.kind()) {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = text(name_node, source);
                let label = match node.kind() {
                    "interface_declaration" => "Interface",
                    "struct_declaration" => "Struct",
                    "record_declaration" => "Record",
                    _ => "Class",
                };
                let mut namespace = Vec::new();
                let mut containing_types = Vec::new();
                let mut p = node.parent();
                while let Some(parent) = p {
                    if matches!(
                        parent.kind(),
                        "namespace_declaration" | "file_scoped_namespace_declaration"
                    ) {
                        if let Some(n) = parent.child_by_field_name("name") {
                            namespace.push(text(n, source));
                        }
                    }
                    if TYPES.contains(&parent.kind()) {
                        if let Some(component) = type_component(parent, source) {
                            containing_types.push(component);
                        }
                    }
                    p = parent.parent();
                }
                namespace.reverse();
                containing_types.reverse();
                let partial = {
                    let mut cursor = node.walk();
                    let found = node.named_children(&mut cursor).any(|child| {
                        child.kind() == "modifier" && text(child, source) == "partial"
                    });
                    found
                };
                let scope = TypeScope {
                    id: type_id(node, file, source, label).unwrap(),
                    name: name.clone(),
                    start: node.start_byte(),
                    end: node.end_byte(),
                    namespace: if namespace.is_empty() {
                        self.file_namespaces.get(file).cloned().unwrap_or_default()
                    } else {
                        namespace.join(".")
                    },
                    parameters: type_parameters(node, source),
                    containing_types,
                    declaration_kind: node.kind().to_string(),
                    partial,
                };
                self.types.entry(name).or_default().push(scope.clone());
                self.scopes.entry(file.to_string()).or_default().push(scope);
                let mut c = node.walk();
                let bases = node
                    .named_children(&mut c)
                    .find(|n| n.kind() == "base_list");
                if let Some(bases) = bases {
                    let mut bc = bases.walk();
                    for base in bases.named_children(&mut bc) {
                        self.parents.push((
                            type_id(node, file, source, label).unwrap(),
                            text(base, source),
                            file.to_string(),
                            node.start_byte(),
                        ));
                    }
                }
            }
        }
        if node.kind() == "method_declaration" {
            if let (Some(owner), Some(name)) = (
                node.parent().and_then(|p| enclosing(p, TYPES)),
                node.child_by_field_name("name"),
            ) {
                if owner.child_by_field_name("name").is_some() {
                    let label = match owner.kind() {
                        "interface_declaration" => "Interface",
                        "struct_declaration" => "Struct",
                        "record_declaration" => "Record",
                        _ => "Class",
                    };
                    let mut c = node.walk();
                    let explicit = node
                        .named_children(&mut c)
                        .find(|n| n.kind() == "explicit_interface_specifier")
                        .map(|n| text(n, source).trim_end_matches('.').to_string());
                    if let Some(id) = callable_id(name, file, source, "Method") {
                        self.members.push(Member {
                            id,
                            owner: type_id(owner, file, source, label).unwrap(),
                            name: text(name, source),
                            params: parameter_types(node, source),
                            required: node
                                .child_by_field_name("parameters")
                                .map(|p| {
                                    let mut c = p.walk();
                                    p.named_children(&mut c)
                                        .filter(|p| p.kind() == "parameter")
                                        .filter(|p| {
                                            let mut c = p.walk();
                                            let optional = p.children(&mut c).any(|n| {
                                                n.kind() == "="
                                                    || (n.kind() == "modifier"
                                                        && text(n, source) == "params")
                                            });
                                            !optional
                                        })
                                        .count()
                                })
                                .unwrap_or(0),
                            variadic: node
                                .child_by_field_name("parameters")
                                .is_some_and(|p| text(p, source).contains("params ")),
                            can_implement: explicit.is_some() || {
                                let mut c = node.walk();
                                let modifiers: Vec<_> = node
                                    .named_children(&mut c)
                                    .filter(|n| n.kind() == "modifier")
                                    .map(|n| text(n, source))
                                    .collect();
                                modifiers.iter().any(|m| m == "public")
                                    && !modifiers.iter().any(|m| m == "static")
                            },
                            explicit,
                            generic_parameters: type_parameters(node, source),
                            return_type: node
                                .child_by_field_name("returns")
                                .or_else(|| node.child_by_field_name("type"))
                                .map(|n| text(n, source))
                                .unwrap_or_default(),
                            extension: node.child_by_field_name("parameters").is_some_and(|p| {
                                text(p, source)
                                    .trim_start_matches('(')
                                    .trim_start()
                                    .starts_with("this ")
                            }),
                        });
                    }
                }
            }
        }
        // C# fields and explicitly typed locals have the same declaration AST.
        if node.kind() == "variable_declaration" {
            if let Some(ty) = node.child_by_field_name("type") {
                let parent = node.parent();
                let field = parent.is_some_and(|p| p.kind() == "field_declaration");
                let scope = if field {
                    enclosing(node, TYPES)
                } else {
                    enclosing(node, &["block", "lambda_expression"])
                };
                if let Some(scope) = scope {
                    let mut c = node.walk();
                    for var in node
                        .named_children(&mut c)
                        .filter(|v| v.kind() == "variable_declarator")
                    {
                        if let Some(name) = var.child_by_field_name("name") {
                            self.bindings
                                .entry(file.to_string())
                                .or_default()
                                .push(Binding {
                                    name: text(name, source),
                                    ty: if text(ty, source) == "var" {
                                        let mut vc = var.walk();
                                        let result = var
                                            .named_children(&mut vc)
                                            .find(|v| v.kind() == "object_creation_expression")
                                            .and_then(|v| v.child_by_field_name("type"))
                                            .map(|t| text(t, source))
                                            .unwrap_or_else(|| "var".to_string());
                                        result
                                    } else {
                                        text(ty, source)
                                    },
                                    start: scope.start_byte(),
                                    end: scope.end_byte(),
                                    declared: if field {
                                        scope.start_byte()
                                    } else {
                                        var.start_byte()
                                    },
                                    field,
                                    initializer: {
                                        let mut c = var.walk();
                                        let value = var
                                            .named_children(&mut c)
                                            .last()
                                            .and_then(|n| initial_value(n, source, false));
                                        value
                                    },
                                    inference: None,
                                });
                        }
                    }
                }
            }
        }
        if matches!(node.kind(), "parameter" | "property_declaration") {
            let field = node.kind() == "property_declaration";
            let scope = if field {
                enclosing(node, TYPES)
            } else {
                enclosing(node, CALLABLES)
            };
            if let (Some(scope), Some(ty), Some(name)) = (
                scope,
                node.child_by_field_name("type"),
                node.child_by_field_name("name"),
            ) {
                self.bindings
                    .entry(file.to_string())
                    .or_default()
                    .push(Binding {
                        name: text(name, source),
                        ty: text(ty, source),
                        start: scope.start_byte(),
                        end: scope.end_byte(),
                        declared: scope.start_byte(),
                        field,
                        initializer: None,
                        inference: None,
                    });
            }
        }
        if node.kind() == "invocation_expression" {
            let mut args = Arguments::default();
            if let Some(list) = node.child_by_field_name("arguments") {
                let mut c = list.walk();
                for argument in list
                    .named_children(&mut c)
                    .filter(|n| n.kind() == "argument")
                {
                    let mut c = argument.walk();
                    args.named |= argument.children(&mut c).any(|n| n.kind() == ":");
                    let mut c = argument.walk();
                    if let Some(expression) = argument.named_children(&mut c).last() {
                        args.values.push((
                            text(expression, source),
                            expression_type(expression, source),
                        ));
                    }
                }
            }
            if let Some(function) = node.child_by_field_name("function") {
                let name = function.child_by_field_name("name").unwrap_or(function);
                if name.kind() == "generic_name" {
                    let mut c = name.walk();
                    let list = name
                        .named_children(&mut c)
                        .find(|n| n.kind() == "type_argument_list");
                    if let Some(list) = list {
                        let mut c = list.walk();
                        args.generic_types = list
                            .named_children(&mut c)
                            .map(|n| text(n, source))
                            .collect();
                    }
                }
            }
            self.arguments
                .insert((file.to_string(), node.start_byte()), args);
        }
        let mut c = node.walk();
        for child in node.named_children(&mut c) {
            self.collect(child, file, source);
        }
    }

    fn members_named(&self, name: &str) -> impl Iterator<Item = &Member> {
        let positions = self.members_by_name.get(name).into_iter().flatten();
        positions.map(|&position| &self.members[position])
    }

    fn bases_of(&self, id: &str) -> impl Iterator<Item = &(String, String, String, usize)> {
        let positions = self.parents_by_child.get(id).into_iter().flatten();
        positions.map(|&position| &self.parents[position])
    }

    fn owner_at(&self, file: &str, byte: usize) -> Option<&TypeScope> {
        self.scopes
            .get(file)?
            .iter()
            .filter(|s| s.start <= byte && byte < s.end)
            .min_by_key(|s| s.end - s.start)
    }

    fn type_at(&self, ty: &str, file: &str, byte: usize) -> Option<&TypeScope> {
        let base = ty
            .split('<')
            .next()?
            .trim()
            .trim_end_matches('?')
            .trim_start_matches("global::");
        let short = base.rsplit('.').next()?;
        let arity = generic_arguments(ty.trim().trim_end_matches('?')).len();
        let candidates: Vec<_> = self
            .types
            .get(short)?
            .iter()
            .filter(|s| s.parameters.len() == arity)
            .collect();
        if candidates.len() == 1 && !base.contains('.') {
            return Some(candidates[0]);
        }
        let namespace = self
            .owner_at(file, byte)
            .map(|s| s.namespace.as_str())
            .unwrap_or("");
        if base.contains('.') {
            let matching: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|s| format!("{}.{}", s.namespace, s.name) == base)
                .collect();
            return (matching.len() == 1).then(|| matching[0]);
        }
        let mut enclosing_namespace = namespace;
        loop {
            let matching: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|s| s.namespace == enclosing_namespace)
                .collect();
            if !matching.is_empty() {
                return (matching.len() == 1).then(|| matching[0]);
            }
            let Some((parent, _)) = enclosing_namespace.rsplit_once('.') else {
                break;
            };
            enclosing_namespace = parent;
        }
        let imported: Vec<_> = candidates
            .iter()
            .filter(|s| {
                self.imports
                    .get(file)
                    .is_some_and(|namespaces| namespaces.contains(&s.namespace))
            })
            .collect();
        if imported.len() == 1 {
            Some(*imported[0])
        } else {
            None
        }
    }

    /// Some(empty) means a typed receiver or `this` was recognized but cannot
    /// resolve uniquely. Never let that case fall through to a global homonym.
    pub(crate) fn resolve(&self, call: &ExtractedCall) -> Option<(Vec<String>, bool)> {
        let byte = call.start_byte?;
        let owner = self.owner_at(&call.file_path, byte)?;
        let receiver = call.receiver_name.as_deref();
        let target_owner = match receiver {
            None | Some("this") => owner,
            Some(raw) => {
                let (name, fields_only) = raw
                    .strip_prefix("this.")
                    .map(|s| (s, true))
                    .unwrap_or((raw, false));
                if let Some(ty) = self.expression_binding_type(raw, &call.file_path, byte) {
                    match self.type_at(&ty, &call.file_path, byte) {
                        Some(ty) => ty,
                        None => return self.extension_targets(call).or(Some((Vec::new(), false))),
                    }
                } else if let Some(ty) = self.type_at(raw, &call.file_path, byte) {
                    ty
                } else {
                    if let Some(targets) = self.extension_targets(call) {
                        return Some(targets);
                    }
                    let bound = self.bindings.get(&call.file_path).is_some_and(|bs| {
                        bs.iter().any(|b| {
                            b.name == name
                                && b.start <= byte
                                && byte < b.end
                                && b.declared <= byte
                                && (!fields_only || b.field)
                        })
                    });
                    return bound.then(|| (Vec::new(), false));
                }
            }
        };
        let argument_evidence = self.arguments.get(&(call.file_path.clone(), byte));
        let family = self.family(&target_owner.id);
        let mut candidates = Vec::new();
        for scope_id in family {
            let mut owners = HashSet::from([scope_id.as_str()]);
            // Parts share a lexical type only when all identity components match.
            // Keep overload selection below for the whole partial declaration.
            if receiver.is_none() && scope_id == target_owner.id && target_owner.partial {
                if let Some(parts) = self.types.get(&target_owner.name) {
                    owners.extend(
                        parts
                            .iter()
                            .filter(|part| {
                                part.partial
                                    && part.namespace == target_owner.namespace
                                    && part.containing_types == target_owner.containing_types
                                    && part.declaration_kind == target_owner.declaration_kind
                                    && part.parameters.len() == target_owner.parameters.len()
                            })
                            .map(|part| part.id.as_str()),
                    );
                }
            }
            candidates = self
                .members_named(&call.called_name)
                .filter(|m| {
                    owners.contains(m.owner.as_str())
                        && m.explicit.is_none()
                        && call.arg_count.is_none_or(|n| {
                            n as usize >= m.required && (m.variadic || n as usize <= m.params.len())
                        })
                        && argument_evidence.is_none_or(|a| {
                            a.generic_types.is_empty()
                                || a.generic_types.len() == m.generic_parameters.len()
                        })
                })
                .collect::<Vec<_>>();
            if !candidates.is_empty() {
                break;
            }
        }
        if candidates.is_empty() && receiver.is_none() {
            return None;
        }
        if candidates.len() > 1 {
            if let Some(arguments) = argument_evidence.filter(|a| !a.named) {
                let scored: Vec<_> = candidates
                    .iter()
                    .filter_map(|member| {
                        let substitution: HashMap<_, _> = member
                            .generic_parameters
                            .iter()
                            .cloned()
                            .zip(arguments.generic_types.iter().cloned())
                            .collect();
                        let mut score = 0;
                        for (i, (expression, hint)) in arguments.values.iter().enumerate() {
                            let parameter =
                                member.params.get(i).or_else(|| member.params.last())?;
                            let parameter = substitute(parameter, &substitution);
                            let actual = hint.clone().or_else(|| {
                                self.expression_binding_type(expression, &call.file_path, byte)
                            });
                            if let Some(actual) = actual {
                                score += argument_score(&actual, &parameter)?;
                            }
                        }
                        Some((*member, score))
                    })
                    .collect();
                if let Some(best) = scored.iter().map(|(_, score)| *score).max() {
                    candidates = scored
                        .into_iter()
                        .filter(|(_, score)| *score == best)
                        .map(|(member, _)| member)
                        .collect();
                } else {
                    candidates.clear();
                }
            }
        }
        let ambiguous = candidates.len() > 1;
        Some((
            candidates.into_iter().map(|m| m.id.clone()).collect(),
            ambiguous,
        ))
    }

    fn infer_bindings(&mut self) {
        // Dependencies between local initializers are monotone. Unknown values
        // stay opaque; no bare member-name fallback is permitted.
        for _ in 0..8 {
            let mut updates = Vec::new();
            for (file, bindings) in &self.bindings {
                for (index, binding) in bindings.iter().enumerate().filter(|(_, b)| b.ty == "var") {
                    let Some(initializer) = &binding.initializer else {
                        continue;
                    };
                    let result = match initializer {
                        InitialValue::Alias(name) => self
                            .expression_binding_type(name, file, binding.declared)
                            .map(|ty| (ty, "local-alias".into(), 0.9)),
                        InitialValue::Call {
                            receiver,
                            method,
                            awaited,
                            arity,
                        } => self
                            .expression_binding_type(receiver, file, binding.declared)
                            .and_then(|ty| {
                                self.member_return(
                                    &ty,
                                    method,
                                    *arity,
                                    file,
                                    binding.declared,
                                    &mut HashSet::new(),
                                )
                            })
                            .and_then(|(ty, reason, confidence)| {
                                let ty = if *awaited { awaited_type(&ty)? } else { ty };
                                Some((
                                    ty,
                                    format!("{reason}; initializer={receiver}.{method}"),
                                    confidence,
                                ))
                            }),
                    };
                    if let Some((ty, reason, confidence)) = result {
                        updates.push((file.clone(), index, ty, reason, confidence));
                    }
                }
            }
            if updates.is_empty() {
                break;
            }
            for (file, index, ty, reason, confidence) in updates {
                let binding = &mut self.bindings.get_mut(&file).unwrap()[index];
                binding.ty = ty;
                binding.inference = Some((reason, confidence));
            }
        }
    }

    fn member_return(
        &self,
        ty: &str,
        method: &str,
        arity: usize,
        file: &str,
        byte: usize,
        seen: &mut HashSet<String>,
    ) -> Option<(String, String, f64)> {
        if !seen.insert(ty.into()) {
            return None;
        }
        let Some(owner) = self.type_at(ty, file, byte) else {
            // Explicit summary for the external Ardalis.Specification contract.
            // This is a library convention, published with lower confidence.
            let name = ty.split('<').next()?.rsplit('.').next()?;
            if matches!(name, "IRepositoryBase" | "IReadRepositoryBase")
                && self
                    .imports
                    .get(file)
                    .is_some_and(|i| i.contains("Ardalis.Specification"))
                && matches!(
                    method,
                    "GetByIdAsync" | "FirstOrDefaultAsync" | "SingleOrDefaultAsync" | "AddAsync"
                )
            {
                let arguments = generic_arguments(ty);
                if arguments.len() == 1 {
                    return Some((
                        format!("Task<{}>", arguments[0]),
                        format!("library-summary:Ardalis.Specification.{ty}.{method}"),
                        0.75,
                    ));
                }
            }
            return None;
        };
        let substitution: HashMap<_, _> = owner
            .parameters
            .iter()
            .cloned()
            .zip(generic_arguments(ty))
            .collect();
        let members: Vec<_> = self
            .members_named(method)
            .filter(|m| {
                m.owner == owner.id
                    && arity >= m.required
                    && (m.variadic || arity <= m.params.len())
            })
            .collect();
        if !members.is_empty() {
            let returns: HashSet<_> = members
                .iter()
                .map(|m| substitute(&m.return_type, &substitution))
                .filter(|t| !t.is_empty())
                .collect();
            if returns.len() == 1 {
                return Some((
                    returns.into_iter().next()?,
                    format!("declared-generic-return:{ty}.{method}"),
                    0.9,
                ));
            }
            return None;
        }
        let mut results = Vec::new();
        for (_, parent, parent_file, parent_byte) in self.bases_of(&owner.id) {
            if let Some(result) = self.member_return(
                &substitute(parent, &substitution),
                method,
                arity,
                parent_file,
                *parent_byte,
                seen,
            ) {
                results.push(result);
            }
        }
        (results.len() == 1).then(|| results.remove(0))
    }

    pub(crate) fn call_evidence(&self, call: &ExtractedCall) -> (String, f64) {
        let receiver = call.receiver_name.as_deref().unwrap_or("this");
        let byte = call.start_byte.unwrap_or(0);
        let binding = self.bindings.get(&call.file_path).and_then(|bs| {
            bs.iter()
                .filter(|b| {
                    b.name == receiver.trim_start_matches("this.")
                        && b.start <= byte
                        && byte < b.end
                        && b.declared <= byte
                })
                .min_by_key(|b| (b.end - b.start, usize::MAX - b.declared))
        });
        if let Some(binding) = binding {
            let (reason, confidence) = binding
                .inference
                .clone()
                .unwrap_or(("declared-or-constructor-type".into(), 0.95));
            (
                format!(
                    "csharp-typed-member; receiver={receiver}; type={}; {reason}",
                    binding.ty
                ),
                confidence,
            )
        } else {
            (
                format!("csharp-typed-member-or-extension; receiver={receiver}"),
                0.95,
            )
        }
    }

    fn extension_targets(&self, call: &ExtractedCall) -> Option<(Vec<String>, bool)> {
        let receiver = call.receiver_name.as_deref()?;
        let byte = call.start_byte?;
        let ty = self
            .expression_binding_type(receiver, &call.file_path, byte)
            .or_else(|| {
                (receiver == "Guard.Against"
                    && self
                        .imports
                        .get(&call.file_path)
                        .is_some_and(|i| i.contains("Ardalis.GuardClauses")))
                .then(|| "IGuardClause".into())
            })?;
        let candidates: Vec<_> = self
            .members_named(&call.called_name)
            .filter(|m| {
                m.extension
                    && m.params.first().is_some_and(|p| p == &ty)
                    && call.arg_count.is_some_and(|n| {
                        n as usize + 1 >= m.required
                            && (m.variadic || (n as usize) < m.params.len())
                    })
                    && self
                        .types
                        .values()
                        .flatten()
                        .find(|s| s.id == m.owner)
                        .is_some_and(|s| {
                            self.imports
                                .get(&call.file_path)
                                .is_some_and(|i| i.contains(&s.namespace))
                                || self
                                    .owner_at(&call.file_path, byte)
                                    .is_some_and(|o| o.namespace == s.namespace)
                        })
            })
            .map(|m| m.id.clone())
            .collect();
        let ambiguous = candidates.len() > 1;
        Some((candidates, ambiguous))
    }

    fn family(&self, id: &str) -> Vec<String> {
        let mut queue = vec![id.to_string()];
        let mut seen = HashSet::from([id.to_string()]);
        let mut i = 0;
        while i < queue.len() {
            let current = queue[i].clone();
            for (_, parent, file, byte) in self.bases_of(&current) {
                if let Some(scope) = self.type_at(parent, file, *byte) {
                    if seen.insert(scope.id.clone()) {
                        queue.push(scope.id.clone());
                    }
                }
            }
            i += 1;
        }
        queue
    }

    fn expression_binding_type(&self, expression: &str, file: &str, byte: usize) -> Option<String> {
        let expression = expression.trim();
        let fields_only = expression.starts_with("this.");
        let expression = expression.trim_start_matches("this.");
        let binding = self
            .bindings
            .get(file)?
            .iter()
            .filter(|b| {
                b.name == expression
                    && b.start <= byte
                    && byte < b.end
                    && b.declared <= byte
                    && (!fields_only || b.field)
            })
            .min_by_key(|b| (b.end - b.start, usize::MAX - b.declared));
        binding
            .map(|b| b.ty.clone())
            .filter(|ty| ty != "var" && ty != "dynamic")
    }

    pub(crate) fn link_implementations(&self, graph: &mut KnowledgeGraph) {
        for (class, parent_name, file, byte) in &self.parents {
            if let Some(parent) = self.type_at(parent_name, file, *byte) {
                if let Some(node) = graph.get_node(&parent.id) {
                    let rel_type = if node.label == NodeLabel::Interface
                        && graph
                            .get_node(class)
                            .is_some_and(|n| n.label != NodeLabel::Interface)
                    {
                        RelationshipType::Implements
                    } else {
                        RelationshipType::Extends
                    };
                    if graph.get_node(class).is_some() {
                        graph.add_relationship(GraphRelationship {
                            id: format!("heritage_{}_{}", class, parent.id),
                            source_id: class.clone(),
                            target_id: parent.id.clone(),
                            rel_type,
                            confidence: 0.95,
                            reason: "csharp-declared-base".to_string(),
                            step: None,
                        });
                    }
                }
            }
        }
        let heritage: Vec<_> = graph
            .iter_relationships()
            .filter(|r| {
                r.rel_type == RelationshipType::Implements
                    && graph
                        .get_node(&r.source_id)
                        .is_some_and(|n| n.properties.file_path.ends_with(".cs"))
                    && graph
                        .get_node(&r.target_id)
                        .is_some_and(|n| n.label == NodeLabel::Interface)
            })
            .map(|r| (r.source_id.clone(), r.target_id.clone()))
            .collect();
        for (class, interface) in heritage {
            let substitution: HashMap<String, String> = self
                .bases_of(&class)
                .find_map(|(_, ty, file, byte)| {
                    let scope = self.type_at(ty, file, *byte)?;
                    if scope.id != interface {
                        return None;
                    }
                    let args = generic_arguments(ty);
                    Some(scope.parameters.iter().cloned().zip(args).collect())
                })
                .unwrap_or_default();
            let interfaces = self.family(&interface);
            let classes: Vec<_> = self
                .family(&class)
                .into_iter()
                .filter(|id| {
                    graph.get_node(id).is_some_and(|n| {
                        matches!(
                            n.label,
                            NodeLabel::Class | NodeLabel::Struct | NodeLabel::Record
                        )
                    })
                })
                .collect();
            for contract in self
                .members
                .iter()
                .filter(|m| interfaces.contains(&m.owner))
            {
                let candidates: Vec<_> = self
                    .members_named(&contract.name)
                    .filter(|m| {
                        classes.contains(&m.owner)
                            && m.can_implement
                            && m.generic_parameters.len() == contract.generic_parameters.len()
                            && {
                                let mut bindings = substitution.clone();
                                bindings.extend(
                                    contract
                                        .generic_parameters
                                        .iter()
                                        .cloned()
                                        .zip(m.generic_parameters.iter().cloned()),
                                );
                                m.params
                                    == contract
                                        .params
                                        .iter()
                                        .map(|p| substitute(p, &bindings))
                                        .collect::<Vec<_>>()
                            }
                            && m.explicit.as_deref().is_none_or(|e| {
                                self.types
                                    .get(e)
                                    .is_some_and(|ts| ts.iter().any(|t| t.id == interface))
                            })
                    })
                    .collect();
                let nearest = candidates
                    .iter()
                    .filter_map(|m| classes.iter().position(|c| c == &m.owner))
                    .min();
                let candidates: Vec<_> = candidates
                    .into_iter()
                    .filter(|m| classes.iter().position(|c| c == &m.owner) == nearest)
                    .collect();
                if candidates.len() == 1
                    && graph.get_node(&contract.id).is_some()
                    && graph.get_node(&candidates[0].id).is_some()
                {
                    let implementation = candidates[0];
                    graph.add_relationship(GraphRelationship {
                        id: format!("implements_method_{}_{}", implementation.id, contract.id),
                        source_id: implementation.id.clone(),
                        target_id: contract.id.clone(),
                        rel_type: RelationshipType::Implements,
                        confidence: 0.95,
                        reason: "csharp-interface-member".to_string(),
                        step: None,
                    });
                }
            }
        }
    }
}

// Split only commas at the outer generic level (Dictionary<K, V> is one argument).
fn generic_arguments(ty: &str) -> Vec<String> {
    let Some((_, rest)) = ty.split_once('<') else {
        return Vec::new();
    };
    let rest = rest.strip_suffix('>').unwrap_or(rest);
    let mut result = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, ch) in rest.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => depth -= 1,
            ',' if depth == 0 => {
                result.push(rest[start..i].split_whitespace().collect());
                start = i + 1;
            }
            _ => {}
        }
    }
    result.push(rest[start..].split_whitespace().collect());
    result
}

fn substitute(ty: &str, substitutions: &HashMap<String, String>) -> String {
    let mut result = String::new();
    let mut token = String::new();
    for ch in ty.chars().chain(std::iter::once(' ')) {
        if ch.is_alphanumeric() || ch == '_' {
            token.push(ch);
        } else {
            result.push_str(
                substitutions
                    .get(&token)
                    .map(String::as_str)
                    .unwrap_or(&token),
            );
            token.clear();
            if ch != ' ' {
                result.push(ch);
            }
        }
    }
    result
}

fn expression_type(node: Node<'_>, source: &[u8]) -> Option<String> {
    let value = text(node, source);
    if matches!(
        node.kind(),
        "object_creation_expression" | "cast_expression"
    ) {
        return node.child_by_field_name("type").map(|n| text(n, source));
    }
    if value.starts_with('"') || value.starts_with("@\"") {
        return Some("string".into());
    }
    if value.starts_with('\'') {
        return Some("char".into());
    }
    if value == "true" || value == "false" {
        return Some("bool".into());
    }
    if value == "null" {
        return Some("null".into());
    }
    if value.starts_with(|c: char| c.is_ascii_digit())
        || (value.starts_with('-') && value[1..].starts_with(|c: char| c.is_ascii_digit()))
    {
        let lower = value.to_ascii_lowercase();
        let ty = if lower.ends_with("ul") || lower.ends_with("lu") {
            "ulong"
        } else if lower.ends_with('l') {
            "long"
        } else if lower.ends_with('u') {
            "uint"
        } else if lower.ends_with('m') {
            "decimal"
        } else if lower.ends_with('f') {
            "float"
        } else if lower.ends_with('d') || lower.contains('.') {
            "double"
        } else {
            "int"
        };
        // Only literals/unary literals: an expression such as 1 + value has no simple numeric type here.
        if value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return Some(ty.into());
        }
    }
    None
}

fn initial_value(node: Node<'_>, source: &[u8], awaited: bool) -> Option<InitialValue> {
    if node.kind() == "await_expression" {
        let mut c = node.walk();
        return node
            .named_children(&mut c)
            .last()
            .and_then(|n| initial_value(n, source, true));
    }
    if node.kind() == "identifier" {
        return Some(InitialValue::Alias(text(node, source)));
    }
    if node.kind() != "invocation_expression" {
        return None;
    }
    let function = node.child_by_field_name("function")?;
    let receiver = text(function.child_by_field_name("expression")?, source);
    let method = text(function.child_by_field_name("name")?, source);
    let arguments = node.child_by_field_name("arguments")?;
    let mut c = arguments.walk();
    let arity = arguments
        .named_children(&mut c)
        .filter(|n| n.kind() == "argument")
        .count();
    Some(InitialValue::Call {
        receiver,
        method,
        awaited,
        arity,
    })
}
fn awaited_type(ty: &str) -> Option<String> {
    let base = ty.split('<').next()?.trim().rsplit('.').next()?;
    if !matches!(base, "Task" | "ValueTask") {
        return None;
    }
    let args = generic_arguments(ty);
    (args.len() == 1).then(|| args[0].clone())
}

fn canonical_type(ty: &str) -> &str {
    match ty.trim() {
        "System.Int32" | "Int32" => "int",
        "System.Int64" | "Int64" => "long",
        "System.String" | "String" => "string",
        "System.Decimal" | "Decimal" => "decimal",
        "System.Boolean" | "Boolean" => "bool",
        "System.Object" | "Object" => "object",
        ty => ty,
    }
}

fn argument_score(actual: &str, expected: &str) -> Option<u32> {
    let actual = canonical_type(actual);
    let expected = canonical_type(expected);
    if actual == expected {
        return Some(3);
    }
    if expected.strip_suffix('?').is_some_and(|ty| ty == actual) {
        return Some(2);
    }
    if expected == "object" || actual == "dynamic" {
        return Some(0);
    }
    if actual == "null" {
        return if matches!(
            expected,
            "int" | "long" | "bool" | "double" | "float" | "decimal" | "char" | "uint" | "ulong"
        ) {
            None
        } else {
            Some(0)
        };
    }
    if matches!(
        (actual, expected),
        ("int", "long" | "float" | "double" | "decimal")
            | ("long", "float" | "double" | "decimal")
            | ("float", "double")
    ) {
        return Some(1);
    }
    let primitive = |ty| {
        matches!(
            ty,
            "int"
                | "long"
                | "bool"
                | "double"
                | "float"
                | "decimal"
                | "char"
                | "string"
                | "uint"
                | "ulong"
        )
    };
    if primitive(actual) && primitive(expected) {
        None
    } else {
        Some(0)
    }
}
