//! Resolve Java method calls only when Java's own name lookup leaves a single
//! graph method. Java method IDs are scoped to a file, so methods of two types
//! declared in the same file collide: such names are not resolved.
//!
//! Two passes, both parallel per file. The first keeps a summary of every type
//! (members, supertypes, enclosing type) and drops the syntax tree. The second
//! parses each file again and resolves its calls against these summaries, so
//! a lookup costs a hash access instead of a walk over the members of a class.
//!
//! `Node::parent` walks down from the root on every call (tree-sitter 0.24),
//! which made deep or wide files quadratic. The second pass visits each file
//! once with a cursor and keeps the ancestors of the current node instead.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::test_paths::crosses_into_tests;
use rayon::prelude::*;
use tree_sitter::{Node, Parser, Tree};

use super::{parsing::ExtractedCall, structure::FileEntry};

#[derive(Clone)]
pub(super) enum JavaCall {
    Constructor,
    Unresolved,
    /// Target method ID, reason and confidence.
    Method(String, &'static str, f64),
}

/// Confidence of an edge whose target follows from the Java lookup rules.
const SURE: f64 = 0.85;
/// Confidence of an edge whose only doubt is a supertype outside the index:
/// it could declare a more specific overload, or a member of the same name.
const CANDIDATE: f64 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Class,
    Enum,
    Interface,
    Record,
    Annotation,
    /// Anonymous class body, including the body of an enum constant.
    Anonymous,
}

struct Sig {
    /// Unqualified or dotted type names as written, with their array rank.
    params: Vec<String>,
    varargs: bool,
    is_static: bool,
    is_private: bool,
    /// Declared in a class without `public`, `protected` or `private`: only
    /// subclasses of the same package inherit it (JLS 8.4.8).
    package_access: bool,
    /// An `abstract` class method or an interface method without a body.
    is_abstract: bool,
    /// Type parameters of the method, each with its first bound as written.
    type_vars: Vec<(String, Option<String>)>,
}

impl Sig {
    fn fits(&self, arity: usize) -> bool {
        if self.varargs {
            arity + 1 >= self.params.len()
        } else {
            arity == self.params.len()
        }
    }
}

enum TypeRef {
    /// Simple or dotted name as written, type arguments removed.
    Name(String),
    /// A type of the same file, by key (the body of an enum constant).
    Local(usize),
    Unknown,
}

struct TypeInfo {
    kind: Kind,
    outer: Option<usize>,
    superclass: Option<TypeRef>,
    interfaces: Vec<TypeRef>,
    methods: HashMap<String, Vec<Sig>>,
    /// Record components: each one declares an accessor without a graph node.
    components: Vec<String>,
    /// Field name to its simple declared type; `None` when the type is not a
    /// simple name (array, generic, qualified), which makes the binding unknown.
    fields: HashMap<String, Option<String>>,
    nested: HashMap<String, usize>,
    type_params: Vec<String>,
    /// First bound of each bounded type parameter, as written.
    type_bounds: HashMap<String, String>,
    /// A `private` member type: subclasses do not inherit it (JLS 8.5).
    is_private: bool,
    /// A member type of a class without `public`, `protected` or `private`:
    /// only subclasses of the same package inherit it (JLS 8.5).
    package_access: bool,
}

impl TypeInfo {
    fn has_bases(&self) -> bool {
        self.superclass.is_some() || !self.interfaces.is_empty()
    }
}

struct FileSummary {
    package: String,
    imports: Vec<(String, bool)>,
    has_error: bool,
    /// Types keyed by the start byte of their declaration (or anonymous body).
    types: HashMap<usize, TypeInfo>,
    top: HashMap<String, usize>,
    /// Method name to the number of types of this file that declare it.
    method_owners: HashMap<String, usize>,
    local_types: HashSet<String>,
}

#[derive(Default)]
pub(super) struct JavaIndex<'a> {
    entries: HashMap<&'a str, &'a FileEntry>,
    files: HashMap<&'a str, FileSummary>,
    // Multiple source roots can declare the same fully qualified class.
    top_types: HashMap<(String, String), Option<&'a str>>,
}

enum Resolved<'s> {
    Known(&'s str, usize),
    External(&'static [&'static str]),
    Unknown,
}

enum Lookup<'s> {
    /// The name is not a member of the type, and every supertype is known.
    NotMember,
    /// Not declared in the indexed hierarchy, but a supertype is unknown.
    Doubt,
    /// A member, but its target is not a single graph method.
    Abstain,
    Found {
        path: &'s str,
        sure: bool,
        inherited: bool,
    },
}

/// Per-file context of the second pass.
struct Site<'s> {
    path: &'s str,
    source: &'s str,
    summary: &'s FileSummary,
    // Identifier positions that could bind a value. Unknown roles are kept.
    possible_bindings: HashMap<&'s str, Vec<usize>>,
}

const OBJECT: &[&str] = &[
    "clone",
    "equals",
    "finalize",
    "getClass",
    "hashCode",
    "notify",
    "notifyAll",
    "toString",
    "wait",
];

const ENUM: &[&str] = &[
    "compareTo",
    "describeConstable",
    "getDeclaringClass",
    "name",
    "ordinal",
    "valueOf",
    "values",
];

/// Members of a few JDK supertypes, inherited members included, so that a
/// class implementing them keeps a sure lookup. Object's are always added.
fn jdk_members(fqn: &str) -> Option<&'static [&'static str]> {
    Some(match fqn {
        "java.lang.Object" | "java.lang.Cloneable" | "java.io.Serializable" => &[],
        "java.lang.Runnable" => &["run"],
        "java.lang.AutoCloseable" | "java.io.Closeable" => &["close"],
        "java.lang.Comparable" => &["compareTo"],
        "java.lang.Iterable" => &["forEach", "iterator", "spliterator"],
        "java.util.concurrent.Callable" => &["call"],
        "java.util.function.Supplier" => &["get"],
        "java.util.function.BooleanSupplier" => &["getAsBoolean"],
        "java.util.function.IntSupplier" => &["getAsInt"],
        "java.util.function.LongSupplier" => &["getAsLong"],
        "java.util.function.DoubleSupplier" => &["getAsDouble"],
        "java.util.function.Consumer" | "java.util.function.BiConsumer" => &["accept", "andThen"],
        "java.util.function.Function" | "java.util.function.UnaryOperator" => {
            &["andThen", "apply", "compose", "identity"]
        }
        "java.util.function.BiFunction" => &["andThen", "apply"],
        "java.util.function.BinaryOperator" => &["andThen", "apply", "maxBy", "minBy"],
        "java.util.function.Predicate" | "java.util.function.BiPredicate" => {
            &["and", "isEqual", "negate", "not", "or", "test"]
        }
        _ => return None,
    })
}

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn text<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    source.get(node.byte_range())
}

fn name<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    text(node.child_by_field_name("name")?, source)
}

fn is_type(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "class_declaration"
            | "enum_declaration"
            | "interface_declaration"
            | "record_declaration"
            | "annotation_type_declaration"
    )
}

/// Key of the type that `node` opens, if it opens one.
fn type_key(node: Node<'_>, parent: Option<Node<'_>>) -> Option<usize> {
    if is_type(node)
        || node.kind() == "class_body"
            && parent
                .is_some_and(|p| matches!(p.kind(), "object_creation_expression" | "enum_constant"))
    {
        Some(node.start_byte())
    } else {
        None
    }
}

fn has_modifier(decl: Node<'_>, modifier: &str) -> bool {
    children(decl)
        .into_iter()
        .find(|n| n.kind() == "modifiers")
        .is_some_and(|m| {
            let mut cursor = m.walk();
            let found = m.children(&mut cursor).any(|n| n.kind() == modifier);
            found
        })
}

fn compact(node: Node<'_>, source: &str) -> String {
    text(node, source)
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// Keep the tokens of the erased type. A bracket in an annotation argument
/// or a comment never contributes a dimension.
fn append_type(node: Node<'_>, source: &str, ty: &mut String) {
    if node.is_extra()
        || matches!(
            node.kind(),
            "annotation" | "marker_annotation" | "type_arguments"
        )
    {
        return;
    }
    if node.child_count() == 0 {
        if let Some(token) = text(node, source) {
            ty.push_str(token);
        }
    } else {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            append_type(child, source, ty);
        }
    }
}

fn type_ref(node: Node<'_>, source: &str) -> TypeRef {
    match node.kind() {
        "type_identifier" | "scoped_type_identifier" => TypeRef::Name(compact(node, source)),
        "generic_type" => children(node)
            .into_iter()
            .find(|n| matches!(n.kind(), "type_identifier" | "scoped_type_identifier"))
            .map_or(TypeRef::Unknown, |n| type_ref(n, source)),
        _ => TypeRef::Unknown,
    }
}

fn signature(decl: Node<'_>, source: &str) -> Option<Sig> {
    let mut params = Vec::new();
    let mut varargs = false;
    for p in children(decl.child_by_field_name("parameters")?) {
        match p.kind() {
            "formal_parameter" => {
                let mut ty = String::new();
                append_type(p.child_by_field_name("type")?, source, &mut ty);
                if let Some(dims) = p.child_by_field_name("dimensions") {
                    append_type(dims, source, &mut ty);
                }
                params.push(ty);
            }
            "spread_parameter" => {
                varargs = true;
                let mut ty = String::new();
                for child in children(p) {
                    if !matches!(child.kind(), "modifiers" | "variable_declarator") {
                        append_type(child, source, &mut ty);
                    }
                }
                ty.push_str("[]");
                params.push(ty);
            }
            _ => {}
        }
    }
    let is_private = has_modifier(decl, "private");
    Some(Sig {
        params,
        varargs,
        is_static: has_modifier(decl, "static"),
        is_private,
        // Interface members are public; `summarize_type` clears the flag.
        package_access: !is_private
            && !has_modifier(decl, "public")
            && !has_modifier(decl, "protected"),
        // Interface methods: `summarize_type` sets it from the body.
        is_abstract: has_modifier(decl, "abstract"),
        type_vars: type_vars(decl, source),
    })
}

/// Type parameters of a declaration, each with its first bound as written.
fn type_vars(decl: Node<'_>, source: &str) -> Vec<(String, Option<String>)> {
    let Some(list) = decl.child_by_field_name("type_parameters") else {
        return Vec::new();
    };
    children(list)
        .into_iter()
        .filter_map(|p| {
            let parts = children(p);
            let name = parts
                .iter()
                .find(|n| n.kind() == "type_identifier")
                .and_then(|n| text(*n, source))?;
            let bound = parts
                .iter()
                .find(|n| n.kind() == "type_bound")
                .and_then(|b| children(*b).into_iter().find(|t| !t.is_extra()))
                .map(|t| {
                    let mut ty = String::new();
                    append_type(t, source, &mut ty);
                    ty
                });
            Some((name.to_owned(), bound))
        })
        .collect()
}

fn summarize_type(
    node: Node<'_>,
    parent: Option<Node<'_>>,
    outer: Option<usize>,
    source: &str,
) -> Option<TypeInfo> {
    let (kind, body) = if node.kind() == "class_body" {
        (Kind::Anonymous, node)
    } else {
        let kind = match node.kind() {
            "class_declaration" => Kind::Class,
            "enum_declaration" => Kind::Enum,
            "interface_declaration" => Kind::Interface,
            "record_declaration" => Kind::Record,
            _ => Kind::Annotation,
        };
        (kind, node.child_by_field_name("body")?)
    };
    let mut info = TypeInfo {
        kind,
        outer,
        superclass: None,
        interfaces: Vec::new(),
        methods: HashMap::new(),
        components: Vec::new(),
        fields: HashMap::new(),
        nested: HashMap::new(),
        type_params: Vec::new(),
        type_bounds: HashMap::new(),
        is_private: false,
        package_access: false,
    };
    if kind != Kind::Anonymous {
        // Member types of interfaces are implicitly public (JLS 9.5).
        let in_interface =
            parent.is_some_and(|p| matches!(p.kind(), "interface_body" | "annotation_type_body"));
        info.is_private = has_modifier(node, "private");
        info.package_access = !in_interface
            && !info.is_private
            && !has_modifier(node, "public")
            && !has_modifier(node, "protected");
    }
    if kind == Kind::Anonymous {
        let parent = parent?;
        info.superclass = Some(if parent.kind() == "enum_constant" {
            parent
                .parent()
                .and_then(|b| b.parent())
                .filter(|e| e.kind() == "enum_declaration")
                .map_or(TypeRef::Unknown, |e| TypeRef::Local(e.start_byte()))
        } else {
            parent
                .child_by_field_name("type")
                .map_or(TypeRef::Unknown, |t| type_ref(t, source))
        });
    } else {
        if let Some(sup) = node.child_by_field_name("superclass") {
            info.superclass = Some(
                children(sup)
                    .into_iter()
                    .next()
                    .map_or(TypeRef::Unknown, |t| type_ref(t, source)),
            );
        }
        for list in children(node)
            .into_iter()
            .filter(|n| matches!(n.kind(), "super_interfaces" | "extends_interfaces"))
            .flat_map(children)
        {
            info.interfaces
                .extend(children(list).into_iter().map(|t| type_ref(t, source)));
        }
        for (name, bound) in type_vars(node, source) {
            if let Some(bound) = bound {
                info.type_bounds.insert(name.clone(), bound);
            }
            info.type_params.push(name);
        }
        if kind == Kind::Record {
            if let Some(params) = node.child_by_field_name("parameters") {
                info.components.extend(
                    children(params)
                        .into_iter()
                        .filter_map(|p| name(p, source).map(str::to_owned)),
                );
            }
        }
    }
    let mut members = children(body);
    while let Some(member) = members.pop() {
        match member.kind() {
            "enum_body_declarations" => members.extend(children(member)),
            "method_declaration" => {
                if let (Some(id), Some(mut sig)) = (name(member, source), signature(member, source))
                {
                    if matches!(kind, Kind::Interface | Kind::Annotation) {
                        sig.package_access = false;
                        // Default, static and private interface methods have a body.
                        sig.is_abstract = member.child_by_field_name("body").is_none();
                    }
                    info.methods.entry(id.to_owned()).or_default().push(sig);
                }
            }
            "field_declaration" | "constant_declaration" => {
                let ty = member
                    .child_by_field_name("type")
                    .filter(|t| t.kind() == "type_identifier")
                    .and_then(|t| text(t, source));
                for var in children(member)
                    .into_iter()
                    .filter(|n| n.kind() == "variable_declarator")
                {
                    if let Some(id) = name(var, source) {
                        let simple = ty
                            .filter(|_| var.child_by_field_name("dimensions").is_none())
                            .map(str::to_owned);
                        info.fields.insert(id.to_owned(), simple);
                    }
                }
            }
            _ if is_type(member) => {
                if let Some(id) = name(member, source) {
                    info.nested.insert(id.to_owned(), member.start_byte());
                }
            }
            _ => {}
        }
    }
    Some(info)
}

fn summarize(file: &FileEntry, tree: &Tree) -> FileSummary {
    let root = tree.root_node();
    let source = file.content.as_str();
    let top = children(root);
    let package = top
        .iter()
        .find(|n| n.kind() == "package_declaration")
        .and_then(|n| {
            children(*n)
                .into_iter()
                .find(|v| matches!(v.kind(), "identifier" | "scoped_identifier"))
        })
        .and_then(|n| text(n, source))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "<unnamed:{}>",
                file.path.rsplit_once('/').map_or("", |(dir, _)| dir)
            )
        });
    let mut summary = FileSummary {
        package,
        imports: Vec::new(),
        has_error: root.has_error(),
        types: HashMap::new(),
        top: HashMap::new(),
        method_owners: HashMap::new(),
        local_types: HashSet::new(),
    };
    for node in &top {
        if is_type(*node) {
            if let Some(ty) = name(*node, source) {
                summary.top.insert(ty.to_owned(), node.start_byte());
            }
        } else if node.kind() == "import_declaration" {
            let mut cursor = node.walk();
            let is_static = node.children(&mut cursor).any(|n| n.kind() == "static");
            let parts = children(*node);
            if parts.iter().any(|n| n.kind() == "asterisk") {
                summary.imports.push(("*".to_owned(), is_static));
            } else if let Some(path) = parts
                .into_iter()
                .find(|n| matches!(n.kind(), "identifier" | "scoped_identifier"))
                .and_then(|n| text(n, source))
            {
                let path = if path.chars().any(char::is_whitespace) || path.contains('/') {
                    "*"
                } else {
                    path
                };
                summary.imports.push((path.to_owned(), is_static));
            }
        }
    }
    let mut stack: Vec<(Node<'_>, Node<'_>, Option<usize>)> =
        top.into_iter().map(|n| (n, root, None)).collect();
    while let Some((n, parent, outer)) = stack.pop() {
        let mut inner = outer;
        if let Some(key) = type_key(n, Some(parent)) {
            if let Some(info) = summarize_type(n, Some(parent), outer, source) {
                for id in info.methods.keys() {
                    *summary.method_owners.entry(id.clone()).or_default() += 1;
                }
                summary.types.insert(key, info);
            }
            inner = Some(key);
            // A block-local class is visible only from its declaration.
            // Refrain from resolving this simple name anywhere in the unit.
            if is_type(n)
                && !matches!(
                    parent.kind(),
                    "program"
                        | "class_body"
                        | "interface_body"
                        | "enum_body_declarations"
                        | "annotation_type_body"
                )
            {
                if let Some(id) = name(n, source) {
                    summary.local_types.insert(id.to_owned());
                }
            }
        }
        let mut cursor = n.walk();
        stack.extend(n.named_children(&mut cursor).map(|c| (c, n, inner)));
    }
    summary
}

/// Visit every node in document order with its ancestors, root first.
fn walk<'t>(tree: &'t Tree, mut visit: impl FnMut(Node<'t>, &[Node<'t>])) {
    let mut cursor = tree.walk();
    let mut ancestors = Vec::new();
    loop {
        let node = cursor.node();
        visit(node, &ancestors);
        if cursor.goto_first_child() {
            ancestors.push(node);
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
            ancestors.pop();
        }
    }
}

/// Parent of `node` searched from `top` downwards, so the cost is bounded by
/// the subtree of `top` and not by the whole file as with `Node::parent`.
fn parent_within<'t>(top: Node<'t>, node: Node<'t>) -> Option<Node<'t>> {
    let mut current = top;
    loop {
        let next = current.child_with_descendant(node)?;
        if next == node {
            return Some(current);
        }
        current = next;
    }
}

fn possible_bindings<'s>(tree: &Tree, source: &'s str) -> HashMap<&'s str, Vec<usize>> {
    let mut bindings: HashMap<&str, Vec<usize>> = HashMap::new();
    walk(tree, |n, ancestors| {
        if n.kind() == "identifier" && !is_value_use(n, ancestors.last().copied()) {
            if let Some(id) = text(n, source) {
                bindings.entry(id).or_default().push(n.start_byte());
            }
        }
    });
    for positions in bindings.values_mut() {
        positions.sort_unstable();
    }
    bindings
}

fn java_parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&crate::grammar::get_language(SupportedLanguage::Java))
        .expect("Java grammar");
    parser
}

impl<'a> JavaIndex<'a> {
    pub(super) fn build(files: &'a [FileEntry]) -> Self {
        let summaries: Vec<(&'a FileEntry, FileSummary)> = files
            .par_iter()
            .filter(|f| f.path.ends_with(".java"))
            .map_init(java_parser, |parser, file| {
                parser
                    .parse(&file.content, None)
                    .map(|tree| (file, summarize(file, &tree)))
            })
            .flatten()
            .collect();
        let mut index = Self::default();
        for (file, summary) in summaries {
            for ty in summary.top.keys() {
                index
                    .top_types
                    .entry((summary.package.clone(), ty.clone()))
                    .and_modify(|path| *path = None)
                    .or_insert(Some(&file.path));
            }
            index.entries.insert(&file.path, file);
            index.files.insert(&file.path, summary);
        }
        index
    }

    /// Resolve every call; the result is aligned with `calls`.
    pub(super) fn resolve_all(&self, calls: &[ExtractedCall]) -> Vec<JavaCall> {
        let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, call) in calls.iter().enumerate() {
            if self.files.contains_key(call.file_path.as_str()) {
                by_file.entry(call.file_path.as_str()).or_default().push(i);
            }
        }
        let groups: Vec<_> = by_file.into_iter().collect();
        let resolved: Vec<(usize, JavaCall)> = groups
            .par_iter()
            .map_init(java_parser, |parser, (path, indices)| {
                let (Some(file), Some(summary)) = (self.entries.get(path), self.files.get(path))
                else {
                    return Vec::new();
                };
                let Some(tree) = parser.parse(&file.content, None) else {
                    return Vec::new();
                };
                let source = file.content.as_str();
                let site = Site {
                    path: &file.path,
                    source,
                    summary,
                    possible_bindings: possible_bindings(&tree, source),
                };
                // Calls that start at the same byte with the same name are
                // nested (a chain): like before, the innermost node wins.
                let mut wanted: HashMap<(usize, &str), Vec<usize>> = HashMap::new();
                for &i in indices {
                    if let Some(offset) = calls[i].start_byte {
                        wanted
                            .entry((offset, calls[i].called_name.as_str()))
                            .or_default()
                            .push(i);
                    }
                }
                let mut found: HashMap<(usize, &str), JavaCall> = HashMap::new();
                walk(&tree, |node, ancestors| {
                    let kind = node.kind();
                    let called = match kind {
                        "method_invocation" => name(node, source),
                        "object_creation_expression" => node
                            .child_by_field_name("type")
                            .and_then(|n| text(n, source)),
                        _ => return,
                    };
                    let Some(called) = called else {
                        return;
                    };
                    let Some((&key, _)) = wanted.get_key_value(&(node.start_byte(), called)) else {
                        return;
                    };
                    let call = if kind == "object_creation_expression" {
                        JavaCall::Constructor
                    } else {
                        self.method_target(&site, node, ancestors, called).map_or(
                            JavaCall::Unresolved,
                            |(path, reason, confidence)| {
                                JavaCall::Method(
                                    format!("Method:{path}:{called}"),
                                    reason,
                                    confidence,
                                )
                            },
                        )
                    };
                    found.insert(key, call);
                });
                let mut out = Vec::with_capacity(indices.len());
                for (key, call) in found {
                    for &i in &wanted[&key] {
                        out.push((i, call.clone()));
                    }
                }
                out
            })
            .flatten()
            .collect();
        let mut out: Vec<JavaCall> = calls.iter().map(|_| JavaCall::Unresolved).collect();
        for (i, call) in resolved {
            out[i] = call;
        }
        out
    }

    fn method_target<'s>(
        &'s self,
        site: &Site<'s>,
        invocation: Node<'_>,
        ancestors: &[Node<'_>],
        called: &str,
    ) -> Option<(&'s str, &'static str, f64)> {
        if site.summary.has_error {
            return None;
        }
        let args = invocation.child_by_field_name("arguments")?;
        let arity = children(args).iter().filter(|n| !n.is_extra()).count();
        let object = invocation.child_by_field_name("object");
        let (path, reason, sure) = match object.map(|n| n.kind()) {
            None => self.unqualified(site, ancestors, called, arity)?,
            Some("this") => {
                let key = enclosing_type(ancestors)?;
                match self.lookup(site.path, key, called, arity, false) {
                    Lookup::Found {
                        path,
                        sure,
                        inherited,
                    } => (path, reason(false, inherited, sure), sure),
                    _ => return None,
                }
            }
            Some("super") => {
                let key = enclosing_type(ancestors)?;
                let info = site.summary.types.get(&key)?;
                if !matches!(info.kind, Kind::Class | Kind::Anonymous) {
                    return None;
                }
                let Resolved::Known(p, k) =
                    self.resolve_type(site.path, info.outer, info.superclass.as_ref()?)
                else {
                    return None;
                };
                match self.lookup(p, k, called, arity, false) {
                    Lookup::Found {
                        path, sure: true, ..
                    } => (path, "java-super", true),
                    _ => return None,
                }
            }
            Some("identifier" | "field_access") => {
                let (path, reason) =
                    self.receiver_target(site, invocation, ancestors, object?, called, arity)?;
                (path, reason, true)
            }
            _ => return None,
        };
        let target = self.files.get(path)?;
        if target.has_error
            || crosses_into_tests(site.path, path)
            || target.method_owners.get(called).copied().unwrap_or(0) > 1
        {
            return None;
        }
        Some((path, reason, if sure { SURE } else { CANDIDATE }))
    }

    /// JLS 15.12.1: the class to search is the innermost enclosing type of
    /// which the method is a member. Lambdas do not open a type.
    fn unqualified<'s>(
        &'s self,
        site: &Site<'s>,
        ancestors: &[Node<'_>],
        called: &str,
        arity: usize,
    ) -> Option<(&'s str, &'static str, bool)> {
        let mut doubt = false;
        let mut crossed = false;
        for (i, &node) in ancestors.iter().enumerate().rev() {
            let parent = i.checked_sub(1).map(|j| ancestors[j]);
            let Some(key) = type_key(node, parent) else {
                continue;
            };
            match self.lookup(site.path, key, called, arity, false) {
                Lookup::NotMember => {}
                Lookup::Doubt => doubt = true,
                Lookup::Abstain => return None,
                Lookup::Found {
                    path,
                    sure,
                    inherited,
                } => {
                    let sure = sure && !doubt;
                    return Some((path, reason(crossed, inherited, sure), sure));
                }
            }
            crossed = true;
        }
        // No enclosing type has the method: a single static import may.
        if doubt {
            return None;
        }
        let import = explicit_import(site.summary, called, true)??;
        let (pkg, ty) = import.rsplit_once('.')?.0.rsplit_once('.')?;
        let (p, k) = self.top_type(pkg, ty)?;
        match self.lookup(p, k, called, arity, true) {
            Lookup::Found {
                path, sure: true, ..
            } => Some((path, "java-static-import", true)),
            _ => None,
        }
    }

    /// A call on a local, a parameter, a field or a type name, in a method of
    /// a top-level class (lambdas included). Nested types are not followed.
    fn receiver_target<'s>(
        &'s self,
        site: &Site<'s>,
        invocation: Node<'_>,
        ancestors: &[Node<'_>],
        object: Node<'_>,
        called: &str,
        arity: usize,
    ) -> Option<(&'s str, &'static str)> {
        let source = site.source;
        let mut method = None;
        let mut class = None;
        for (i, &node) in ancestors.iter().enumerate().rev() {
            if method.is_none()
                && matches!(
                    node.kind(),
                    "method_declaration" | "constructor_declaration"
                )
            {
                method = Some(node);
            }
            let parent = i.checked_sub(1).map(|j| ancestors[j]);
            if type_key(node, parent).is_some() {
                class = Some((node, parent));
                break;
            }
        }
        let (method, (class, class_parent)) = (method?, class?);
        if class.kind() != "class_declaration" || class_parent?.kind() != "program" {
            return None;
        }
        let info = site.summary.types.get(&class.start_byte())?;
        let (receiver, binding) = if object.kind() == "field_access" {
            if object.child_by_field_name("object")?.kind() != "this" {
                return None;
            }
            let receiver = text(object.child_by_field_name("field")?, source)?;
            (receiver, Some(info.fields.get(receiver)?.as_deref()?))
        } else {
            let receiver = text(object, source)?;
            (
                receiver,
                value_binding(site, method, info, invocation, receiver)?,
            )
        };
        let (ty, static_only) = (binding.unwrap_or(receiver), binding.is_none());
        let method_params = method
            .child_by_field_name("type_parameters")
            .map(children)
            .unwrap_or_default();
        if info.type_params.iter().any(|p| p == ty)
            || method_params.into_iter().any(|p| {
                children(p)
                    .into_iter()
                    .find(|n| n.kind() == "type_identifier")
                    .and_then(|n| text(n, source))
                    == Some(ty)
            })
        {
            return None;
        }
        if info.has_bases() && !self.base_names_are_clear(site, info, receiver, ty) {
            return None;
        }
        if site.summary.local_types.contains(ty) {
            return None;
        }
        // A static import can also introduce a field or a member type.
        if explicit_import(site.summary, ty, true)?.is_some() {
            return None;
        }
        let (path, owner, reason) = if let Some(&k) = info.nested.get(ty) {
            (site.path, k, "java-member-type")
        } else if let Some(import) = explicit_import(site.summary, ty, false)? {
            let (pkg, name) = import.rsplit_once('.')?;
            let (p, k) = self.top_type(pkg, name)?;
            (p, k, "java-explicit-import")
        } else {
            let (p, k) = self.top_type(&site.summary.package, ty)?;
            (
                p,
                k,
                if static_only {
                    "java-same-package"
                } else {
                    "java-declared-receiver"
                },
            )
        };
        match self.lookup(path, owner, called, arity, static_only) {
            Lookup::Found {
                path, sure: true, ..
            } => Some((path, reason)),
            _ => None,
        }
    }

    // Inspect a single indexed superclass. Interfaces, external parents and
    // deeper hierarchies can contribute unknown member types or values.
    fn base_names_are_clear(
        &self,
        site: &Site<'_>,
        info: &TypeInfo,
        receiver: &str,
        ty: &str,
    ) -> bool {
        let check = || {
            if !info.interfaces.is_empty() {
                return None;
            }
            let TypeRef::Name(simple) = info.superclass.as_ref()? else {
                return None;
            };
            if simple.contains('.') || explicit_import(site.summary, simple, true)?.is_some() {
                return None;
            }
            let (pkg, base) = match explicit_import(site.summary, simple, false)? {
                Some(path) => path.rsplit_once('.')?,
                None => (site.summary.package.as_str(), simple.as_str()),
            };
            let (p, k) = self.top_type(pkg, base)?;
            let other = self.files.get(p)?;
            let base = other.types.get(&k)?;
            if base.kind != Kind::Class || base.has_bases() || other.has_error {
                return None;
            }
            Some(!base.nested.contains_key(ty) && !base.fields.contains_key(receiver))
        };
        check() == Some(true)
    }

    fn top_type(&self, package: &str, ty: &str) -> Option<(&str, usize)> {
        let path = (*self.top_types.get(&(package.to_owned(), ty.to_owned()))?)?;
        let key = *self.files.get(path)?.top.get(ty)?;
        Some((path, key))
    }

    /// Resolve a supertype name in the scope of the type `scope` of `path`.
    fn resolve_type<'s>(
        &'s self,
        path: &'s str,
        scope: Option<usize>,
        r: &TypeRef,
    ) -> Resolved<'s> {
        let Some(summary) = self.files.get(path) else {
            return Resolved::Unknown;
        };
        let simple = match r {
            TypeRef::Unknown => return Resolved::Unknown,
            TypeRef::Local(key) => return Resolved::Known(path, *key),
            TypeRef::Name(name) if name.contains('.') => {
                if let Some(members) = jdk_members(name) {
                    return Resolved::External(members);
                }
                return name
                    .rsplit_once('.')
                    .and_then(|(pkg, ty)| self.top_type(pkg, ty))
                    .map_or(Resolved::Unknown, |(p, k)| Resolved::Known(p, k));
            }
            TypeRef::Name(name) => name.as_str(),
        };
        // Member types of the enclosing types, inherited ones included.
        let mut current = scope;
        while let Some(key) = current {
            let Some(info) = summary.types.get(&key) else {
                return Resolved::Unknown;
            };
            if info.type_params.iter().any(|p| p == simple) {
                return Resolved::Unknown;
            }
            match self.member_type(path, key, simple, 0) {
                Some(Some(found)) => return found,
                Some(None) => {}
                None => return Resolved::Unknown,
            }
            current = info.outer;
        }
        if summary.local_types.contains(simple) {
            return Resolved::Unknown;
        }
        if let Some(Some(fqn)) = explicit_import(summary, simple, false) {
            if let Some(members) = jdk_members(fqn) {
                return Resolved::External(members);
            }
            return fqn
                .rsplit_once('.')
                .and_then(|(pkg, ty)| self.top_type(pkg, ty))
                .map_or(Resolved::Unknown, |(p, k)| Resolved::Known(p, k));
        }
        if summary
            .imports
            .iter()
            .any(|(p, s)| *s && (p == "*" || p.rsplit('.').next() == Some(simple)))
        {
            return Resolved::Unknown;
        }
        if let Some((p, k)) = self.top_type(&summary.package, simple) {
            return Resolved::Known(p, k);
        }
        // An on-demand import cannot shadow java.lang without making the name
        // ambiguous, which javac rejects.
        jdk_members(&format!("java.lang.{simple}")).map_or(Resolved::Unknown, Resolved::External)
    }

    /// `Some(Some(_))`: a member type of that name, `Some(None)`: none in a
    /// fully known hierarchy, `None`: a supertype outside the index. A type
    /// inherits the member types of its supertypes except the private ones
    /// and, outside their package, the package-access ones (JLS 8.5). The
    /// member type of a supertype that is not inherited still hides the
    /// deeper ones of that supertype, so the search moves to the next one.
    fn member_type<'s>(
        &'s self,
        path: &'s str,
        key: usize,
        simple: &str,
        depth: usize,
    ) -> Option<Option<Resolved<'s>>> {
        let file = self.files.get(path)?;
        let info = file.types.get(&key)?;
        if let Some(&k) = info.nested.get(simple) {
            return Some(Some(Resolved::Known(path, k)));
        }
        if depth > 16 {
            return None;
        }
        for sup in info.superclass.iter().chain(&info.interfaces) {
            match self.resolve_type(path, info.outer, sup) {
                Resolved::Known(p, k) => {
                    let Some(found) = self.member_type(p, k, simple, depth + 1)? else {
                        continue;
                    };
                    let Resolved::Known(fp, fk) = found else {
                        return None;
                    };
                    let owner = self.files.get(fp)?;
                    let member = owner.types.get(&fk)?;
                    if member.is_private || member.package_access && owner.package != file.package {
                        continue;
                    }
                    return Some(Some(found));
                }
                Resolved::External(_) => {}
                Resolved::Unknown => return None,
            }
        }
        Some(None)
    }

    /// The methods named `called` that are members of type `key` of `path`:
    /// those it declares, then those it inherits from each direct supertype
    /// (JLS 8.4.8, 9.4.1), computed type by type so that every hiding rule
    /// applies where javac applies it. Not inherited: private methods, static
    /// interface methods, package-access methods of another package, methods
    /// with the erased parameter types of a declared one, abstract or default
    /// methods with those of a concrete one inherited from the superclass
    /// ("the class wins"), and methods overridden in a subtype of their
    /// declaring type that is also a supertype. In code that compiles, two
    /// methods with the same erasure are override-equivalent (JLS 8.4.8.3).
    fn members<'s>(
        &'s self,
        path: &'s str,
        key: usize,
        search: &mut Search<'s, '_>,
        depth: usize,
    ) -> Rc<Members<'s>> {
        let unknown = || {
            Rc::new(Members {
                unknown: true,
                ..Members::default()
            })
        };
        match search.memo.get(&(path, key)) {
            Some(Some(done)) => return Rc::clone(done),
            // A cycle: the code does not compile.
            Some(None) => return unknown(),
            None => {}
        }
        let Some((file, info)) = self
            .files
            .get(path)
            .and_then(|f| Some((f, f.types.get(&key)?)))
        else {
            return unknown();
        };
        if depth > 32 {
            return unknown();
        }
        search.memo.insert((path, key), None);
        let called = search.called;
        let mut out = Members::default();
        let in_interface = info.kind == Kind::Interface;
        let declared: Vec<Member<'s>> = info
            .methods
            .get(called)
            .into_iter()
            .flatten()
            .map(|sig| Member {
                path,
                key,
                depth: 0,
                in_interface,
                sig,
            })
            .collect();
        if OBJECT.contains(&called)
            || info.kind == Kind::Enum && ENUM.contains(&called)
            || info.kind == Kind::Record
                && !info.methods.contains_key(called)
                && info.components.iter().any(|c| c == called)
        {
            out.external = true;
        }
        if info.kind == Kind::Annotation {
            out.unknown = true;
        }
        let mut candidates: Vec<Member<'s>> = Vec::new();
        for sup in info.superclass.iter().chain(&info.interfaces) {
            match self.resolve_type(path, info.outer, sup) {
                Resolved::Known(p, k) => {
                    let found = self.members(p, k, search, depth + 1);
                    out.external |= found.external;
                    out.unknown |= found.unknown;
                    for m in &found.list {
                        let Some(declaring) = self.files.get(m.path) else {
                            out.unknown = true;
                            continue;
                        };
                        let other_package =
                            m.sig.package_access && declaring.package != file.package;
                        if m.sig.is_private || m.in_interface && m.sig.is_static || other_package {
                            continue;
                        }
                        candidates.push(Member {
                            depth: m.depth + 1,
                            ..*m
                        });
                    }
                }
                Resolved::External(names) => out.external |= names.contains(&called),
                Resolved::Unknown => out.unknown = true,
            }
        }
        // The same declaration reached through two supertypes is one member.
        candidates.sort_by_key(|m| m.depth);
        let mut seen: HashSet<*const Sig> = HashSet::with_capacity(candidates.len());
        let unique: Vec<Member<'s>> = candidates
            .into_iter()
            .filter(|m| seen.insert(m.sig))
            .collect();
        // Only methods with the same number of parameters can have the same
        // erasure: the others are never compared, nor erased.
        let mut arities: HashMap<usize, usize> = HashMap::new();
        for m in declared.iter().chain(&unique) {
            *arities.entry(m.sig.params.len()).or_default() += 1;
        }
        let shared = |m: &Member<'_>| arities.get(&m.sig.params.len()).is_some_and(|&n| n > 1);
        // Methods grouped by erasure: comparing two methods is a hash lookup,
        // not a walk over every overload of the name. Each group keeps the
        // order of `declared` and `unique`, so the first match is the one
        // that a pairwise walk would find.
        let mut declared_by_erasure: HashMap<Rc<[String]>, bool> = HashMap::new();
        for d in &declared {
            if shared(d) {
                if let Some((ids, doubt)) = self.erasure(d, search) {
                    declared_by_erasure.entry(ids).or_insert(doubt);
                }
            }
        }
        let mut erasures = Vec::with_capacity(unique.len());
        let mut inherited_by_erasure: HashMap<Rc<[String]>, Vec<(usize, bool)>> = HashMap::new();
        for (i, m) in unique.iter().enumerate() {
            let erasure = if shared(m) {
                self.erasure(m, search)
            } else {
                None
            };
            if let Some((ids, doubt)) = &erasure {
                inherited_by_erasure
                    .entry(Rc::clone(ids))
                    .or_default()
                    .push((i, *doubt));
            }
            erasures.push(erasure);
        }
        let fits = |sig: &Sig| sig.fits(search.arity) && (!search.static_only || sig.is_static);
        let mut kept = Vec::with_capacity(unique.len());
        for (i, (m, erasure)) in unique.iter().zip(&erasures).enumerate() {
            // `Some(doubt)`: hidden by a method with the same erasure.
            let hidden = erasure.as_ref().and_then(|(ids, doubt)| {
                let by_declared = declared_by_erasure.get(ids).map(|d| *d || *doubt);
                by_declared.or_else(|| {
                    inherited_by_erasure[ids]
                        .iter()
                        .filter(|&&(j, _)| j != i)
                        .find(|&&(j, _)| {
                            let o = &unique[j];
                            let class_wins =
                                m.in_interface && !o.in_interface && !o.sig.is_abstract;
                            class_wins || self.is_subtype((o.path, o.key), (m.path, m.key))
                        })
                        .map(|&(_, o_doubt)| o_doubt || *doubt)
                })
            });
            match hidden {
                None => kept.push(*m),
                // An external supertype could declare a member type with one
                // of these names: the override, hence the target, is a doubt.
                Some(doubt) => out.unknown |= doubt && fits(m.sig),
            }
        }
        out.list = declared;
        out.list.extend(kept);
        let out = Rc::new(out);
        search.memo.insert((path, key), Some(Rc::clone(&out)));
        out
    }

    /// Whether type `sub` is `sup` or extends or implements it, through types
    /// of the index only: `false` when the path leaves the index.
    fn is_subtype(&self, sub: (&str, usize), sup: (&str, usize)) -> bool {
        let mut stack = vec![(sub, 0usize)];
        let mut seen = HashSet::new();
        while let Some(((path, key), depth)) = stack.pop() {
            if (path, key) == sup {
                return true;
            }
            if depth > 32 || !seen.insert((path, key)) {
                continue;
            }
            let Some(info) = self.files.get(path).and_then(|f| f.types.get(&key)) else {
                continue;
            };
            for s in info.superclass.iter().chain(&info.interfaces) {
                if let Resolved::Known(p, k) = self.resolve_type(path, info.outer, s) {
                    stack.push(((p, k), depth + 1));
                }
            }
        }
        false
    }

    fn lookup<'s>(
        &'s self,
        path: &'s str,
        key: usize,
        called: &str,
        arity: usize,
        static_only: bool,
    ) -> Lookup<'s> {
        let mut search = Search {
            called,
            arity,
            static_only,
            memo: HashMap::new(),
            erasures: HashMap::new(),
        };
        let members = self.members(path, key, &mut search, 0);
        let (external, unknown) = (members.external, members.unknown);
        if members.list.is_empty() && !external {
            return if unknown {
                Lookup::Doubt
            } else {
                Lookup::NotMember
            };
        }
        let fitting: Vec<&Member<'s>> = members
            .list
            .iter()
            .filter(|m| m.sig.fits(arity) && (!static_only || m.sig.is_static))
            .collect();
        // An exact no-argument declaration of the type itself overrides any
        // inherited one and wins over varargs.
        if arity == 0
            && fitting
                .iter()
                .any(|m| m.depth == 0 && m.sig.params.is_empty() && !m.sig.varargs)
        {
            return Lookup::Found {
                path,
                sure: true,
                inherited: false,
            };
        }
        if external || fitting.is_empty() {
            return Lookup::Abstain;
        }
        let target = fitting[0].path;
        if fitting.iter().any(|m| m.path != target) {
            return Lookup::Abstain;
        }
        Lookup::Found {
            path: target,
            sure: !unknown,
            inherited: fitting.iter().all(|m| m.depth > 0),
        }
    }

    /// The erased parameter types of a method, each resolved in its declaring
    /// type, with `doubt` when that rests on supertypes outside the index
    /// declaring no member type of these names; `None` when the index cannot
    /// tell one of them. Two methods have the same erased parameter types when
    /// both are `Some` and the lists are equal (JLS 8.4.2). Computed once per
    /// declaration and lookup: it does not depend on the type that inherits.
    fn erasure(&self, m: &Member<'_>, search: &mut Search<'_, '_>) -> Erasure {
        let id: *const Sig = m.sig;
        if let Some(done) = search.erasures.get(&id) {
            return done.clone();
        }
        let mut doubt = false;
        let ids: Option<Rc<[String]>> = m
            .sig
            .params
            .iter()
            .map(|p| self.param_identity(m.path, m.key, &m.sig.type_vars, p, 0, &mut doubt))
            .collect();
        let out = ids.map(|ids| (ids, doubt));
        search.erasures.insert(id, out.clone());
        out
    }

    /// Identity of the erasure of a parameter type written in type `key` of
    /// `path` (`vars`: type parameters of the method), or `None` when the
    /// index cannot tell what the name designates. A variable arity parameter
    /// `T...` has the type `T[]` (JLS 8.4.1): both forms give one identity.
    fn param_identity(
        &self,
        path: &str,
        key: usize,
        vars: &[(String, Option<String>)],
        written: &str,
        depth: usize,
        doubt: &mut bool,
    ) -> Option<String> {
        if depth > 8 {
            return None;
        }
        let base_len = written.trim_end_matches("[]").len();
        let (base, suffix) = written.split_at(base_len);
        if PRIMITIVES.contains(&base) {
            return Some(written.to_owned());
        }
        // A type variable erases to its first bound, Object without one.
        if let Some((_, bound)) = vars.iter().find(|(v, _)| v == base) {
            let id = match bound {
                Some(b) => self.param_identity(path, key, vars, b, depth + 1, doubt)?,
                None => "fqn:java.lang.Object".to_owned(),
            };
            return Some(id + suffix);
        }
        let (head, rest) = base.split_once('.').unwrap_or((base, ""));
        let rest = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let summary = self.files.get(path)?;
        let on_demand = summary.imports.iter().any(|(p, _)| p == "*");
        match self.type_identity(path, key, head, depth, doubt) {
            TypeIdentity::Known(id) => Some(format!("{id}{rest}{suffix}")),
            TypeIdentity::Unknown => None,
            // An on-demand import may supply the head (`Map` of `Map.Entry`).
            TypeIdentity::NotFound if on_demand && !JAVA_LANG.contains(&head) => None,
            TypeIdentity::NotFound if rest.is_empty() => {
                Some(if JAVA_LANG.contains(&head) {
                    format!("fqn:java.lang.{head}{suffix}")
                } else {
                    // java.lang or a type of the package outside the index.
                    format!("lone:{}:{head}{suffix}", summary.package)
                })
            }
            // A dotted name whose head is not a type starts with a package.
            TypeIdentity::NotFound => Some(
                base.rsplit_once('.')
                    .and_then(|(pkg, ty)| self.top_type(pkg, ty))
                    .map_or_else(|| format!("fqn:{base}"), |(p, k)| format!("type:{p}#{k}"))
                    + suffix,
            ),
        }
    }

    /// What a simple type name designates in type `key` of `path`, following
    /// the scope order of JLS 6.4.1: type variables and member types of the
    /// enclosing types, single imports, the package; `NotFound` leaves
    /// java.lang and the on-demand imports.
    fn type_identity(
        &self,
        path: &str,
        key: usize,
        simple: &str,
        depth: usize,
        doubt: &mut bool,
    ) -> TypeIdentity {
        let Some(summary) = self.files.get(path) else {
            return TypeIdentity::Unknown;
        };
        let mut current = Some(key);
        while let Some(k) = current {
            let Some(info) = summary.types.get(&k) else {
                return TypeIdentity::Unknown;
            };
            if info.type_params.iter().any(|p| p == simple) {
                return match info.type_bounds.get(simple) {
                    None => TypeIdentity::Known("fqn:java.lang.Object".to_owned()),
                    Some(bound) => self
                        .param_identity(path, k, &[], bound, depth + 1, doubt)
                        .map_or(TypeIdentity::Unknown, TypeIdentity::Known),
                };
            }
            match self.member_type(path, k, simple, 0) {
                Some(Some(Resolved::Known(p, k))) => {
                    return TypeIdentity::Known(format!("type:{p}#{k}"))
                }
                Some(Some(_)) => return TypeIdentity::Unknown,
                // A supertype outside the index: assume no member type there.
                None => *doubt = true,
                Some(None) => {}
            }
            current = info.outer;
        }
        if summary.local_types.contains(simple)
            || summary
                .imports
                .iter()
                .any(|(p, s)| *s && p != "*" && p.rsplit('.').next() == Some(simple))
        {
            return TypeIdentity::Unknown;
        }
        let single: Vec<&str> = summary
            .imports
            .iter()
            .filter(|(p, s)| !*s && p != "*" && p.rsplit('.').next() == Some(simple))
            .map(|(p, _)| p.as_str())
            .collect();
        match single.as_slice() {
            [fqn] => {
                return TypeIdentity::Known(
                    fqn.rsplit_once('.')
                        .and_then(|(pkg, ty)| self.top_type(pkg, ty))
                        .map_or_else(|| format!("fqn:{fqn}"), |(p, k)| format!("type:{p}#{k}")),
                )
            }
            [] => {}
            _ => return TypeIdentity::Unknown,
        }
        match self.top_type(&summary.package, simple) {
            Some((p, k)) => TypeIdentity::Known(format!("type:{p}#{k}")),
            None => TypeIdentity::NotFound,
        }
    }
}

/// A method member of a type, with the type that declares it.
#[derive(Clone, Copy)]
struct Member<'s> {
    path: &'s str,
    key: usize,
    /// Supertype steps from the type whose member it is to the declaring one.
    depth: usize,
    /// Declared in an interface.
    in_interface: bool,
    sig: &'s Sig,
}

/// The methods of one name that are members of a type.
#[derive(Default)]
struct Members<'s> {
    list: Vec<Member<'s>>,
    /// A supertype outside the index declares a method of that name.
    external: bool,
    /// A supertype, or a hiding, that the index cannot tell.
    unknown: bool,
}

/// State of one `lookup`: the members of each type it visits, computed once.
struct Search<'s, 'c> {
    called: &'c str,
    arity: usize,
    static_only: bool,
    /// `None` while the members of the type are being computed.
    memo: HashMap<(&'s str, usize), Option<Rc<Members<'s>>>>,
    /// Erasure of each method declaration met, by address.
    erasures: HashMap<*const Sig, Erasure>,
}

/// Erased parameter types of a method and their doubt (see `erasure`).
type Erasure = Option<(Rc<[String]>, bool)>;

enum TypeIdentity {
    Known(String),
    /// Not a type of the index in scope: java.lang, on-demand import, or a
    /// package prefix.
    NotFound,
    /// A type variable, a local type, or a scope the index does not know.
    Unknown,
}

const PRIMITIVES: &[&str] = &[
    "boolean", "byte", "char", "short", "int", "long", "float", "double",
];

/// Frequent java.lang parameter types. An on-demand import cannot shadow them
/// without making the name ambiguous, which javac rejects.
const JAVA_LANG: &[&str] = &[
    "Object",
    "String",
    "CharSequence",
    "StringBuilder",
    "StringBuffer",
    "Boolean",
    "Byte",
    "Character",
    "Short",
    "Integer",
    "Long",
    "Float",
    "Double",
    "Number",
    "Void",
    "Class",
    "Enum",
    "Iterable",
    "Comparable",
    "Runnable",
    "AutoCloseable",
    "Appendable",
    "Thread",
    "ClassLoader",
    "Throwable",
    "Exception",
    "RuntimeException",
    "Error",
];

fn reason(crossed: bool, inherited: bool, sure: bool) -> &'static str {
    match (crossed, inherited, sure) {
        (_, true, true) => "java-inherited",
        (_, true, false) => "java-inherited-candidate",
        (false, false, true) => "java-same-class",
        (false, false, false) => "java-same-class-candidate",
        (true, false, true) => "java-enclosing-class",
        (true, false, false) => "java-enclosing-class-candidate",
    }
}

/// The innermost type among `ancestors` (root first); lambdas do not open one.
fn enclosing_type(ancestors: &[Node<'_>]) -> Option<usize> {
    ancestors
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, &node)| type_key(node, i.checked_sub(1).map(|j| ancestors[j])))
}

// An on-demand import may supply a value or type from outside the index.
fn explicit_import<'s>(
    summary: &'s FileSummary,
    simple: &str,
    is_static: bool,
) -> Option<Option<&'s str>> {
    let mut found = None;
    for (path, stat) in &summary.imports {
        if *stat != is_static {
            continue;
        }
        if path == "*" {
            return None;
        }
        if path.rsplit('.').next() == Some(simple) && found.replace(path.as_str()).is_some() {
            return None;
        }
    }
    Some(found)
}

fn is_value_use(node: Node<'_>, parent: Option<Node<'_>>) -> bool {
    parent.is_some_and(|p| {
        matches!(
            p.kind(),
            "argument_list" | "return_statement" | "binary_expression" | "assignment_expression"
        ) || (matches!(p.kind(), "method_invocation" | "field_access")
            && p.child_by_field_name("object") == Some(node))
    })
}

/// Return the type of the nearest supported binding, or Some(None) for a
/// possible type name. An occurrence of the receiver in any unrecognised
/// syntactic role makes the binding uncertain, including new pattern forms.
fn value_binding<'s>(
    site: &Site<'s>,
    method: Node<'_>,
    class: &'s TypeInfo,
    call: Node<'_>,
    receiver: &str,
) -> Option<Option<&'s str>> {
    let source = site.source;
    let mut best = None;
    if let Some(positions) = site.possible_bindings.get(receiver) {
        let first = positions.partition_point(|p| *p < method.start_byte());
        for &offset in positions[first..]
            .iter()
            .take_while(|p| **p < method.end_byte())
        {
            let n = method.descendant_for_byte_range(offset, offset + receiver.len())?;
            let p = parent_within(method, n)?;
            if p.child_by_field_name("name") != Some(n) {
                return None;
            }
            let decl = match p.kind() {
                "formal_parameter"
                    if parent_within(method, p) == method.child_by_field_name("parameters") =>
                {
                    p
                }
                "enhanced_for_statement" => {
                    let body = p.child_by_field_name("body")?;
                    if call.start_byte() < body.start_byte() || call.end_byte() > body.end_byte() {
                        continue;
                    }
                    p
                }
                "variable_declarator" => {
                    let decl = parent_within(method, p)?;
                    let block = parent_within(method, decl)?;
                    if decl.kind() != "local_variable_declaration"
                        || !matches!(block.kind(), "block" | "for_statement")
                    {
                        return None;
                    }
                    if block.start_byte() > call.start_byte()
                        || block.end_byte() < call.end_byte()
                        || p.start_byte() >= call.start_byte()
                    {
                        continue;
                    }
                    decl
                }
                _ => return None,
            };
            if p.child_by_field_name("dimensions").is_some() {
                return None;
            }
            if best.is_none_or(|(pos, _)| pos < n.start_byte()) {
                best = Some((n.start_byte(), decl));
            }
        }
    }
    match best {
        Some((_, local)) => {
            let ty = local.child_by_field_name("type")?;
            if ty.kind() != "type_identifier" {
                return None;
            }
            Some(Some(text(ty, source)?))
        }
        None => match class.fields.get(receiver) {
            Some(field) => Some(Some(field.as_deref()?)),
            None => Some(None),
        },
    }
}
