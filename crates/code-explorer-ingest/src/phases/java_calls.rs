//! Resolve Java method calls only when the syntax identifies a single owner
//! and a single graph method. Java method IDs are scoped to a file, so even
//! overloads or methods on other classes in that file can collide.

use std::collections::{HashMap, HashSet};

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::id::generate_id;
use code_explorer_core::test_paths::crosses_into_tests;
use tree_sitter::{Node, Parser, Tree};

use super::{parsing::ExtractedCall, structure::FileEntry};

struct Unit<'a> {
    file: &'a FileEntry,
    tree: Tree,
    package: String,
    imports: Vec<(&'a str, bool)>,
    duplicate_methods: HashSet<&'a str>,
    local_types: HashSet<&'a str>,
    // Identifier positions that could bind a value. Unknown roles are kept.
    possible_bindings: HashMap<&'a str, Vec<usize>>,
}

pub(super) enum JavaCall {
    Constructor,
    Unresolved,
    Method(String, &'static str),
}

#[derive(Default)]
pub(super) struct JavaIndex<'a> {
    units: HashMap<&'a str, Unit<'a>>,
    // Multiple source roots can declare the same fully qualified class.
    top_types: HashMap<(String, &'a str), Option<&'a str>>,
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

fn has_bases(node: Node<'_>) -> bool {
    children(node).iter().any(|n| {
        matches!(
            n.kind(),
            "superclass" | "super_interfaces" | "extends_interfaces"
        )
    })
}

impl<'a> JavaIndex<'a> {
    pub(super) fn build(files: &'a [FileEntry]) -> Self {
        let mut index = Self::default();
        let mut parser = Parser::new();
        for file in files.iter().filter(|f| f.path.ends_with(".java")) {
            if parser.language().is_none() {
                parser
                    .set_language(&crate::grammar::get_language(SupportedLanguage::Java))
                    .expect("Java grammar");
            }
            let Some(tree) = parser.parse(&file.content, None) else {
                continue;
            };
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
            let mut imports = Vec::new();
            for node in &top {
                if is_type(*node) {
                    if let Some(ty) = name(*node, source) {
                        index
                            .top_types
                            .entry((package.clone(), ty))
                            .and_modify(|path| *path = None)
                            .or_insert(Some(&file.path));
                    }
                } else if node.kind() == "import_declaration" {
                    let mut cursor = node.walk();
                    let is_static = node.children(&mut cursor).any(|n| n.kind() == "static");
                    let parts = children(*node);
                    if parts.iter().any(|n| n.kind() == "asterisk") {
                        imports.push(("*", is_static));
                    } else if let Some(path) = parts
                        .into_iter()
                        .find(|n| matches!(n.kind(), "identifier" | "scoped_identifier"))
                        .and_then(|n| text(n, source))
                    {
                        imports.push((
                            if path.chars().any(char::is_whitespace) || path.contains('/') {
                                "*"
                            } else {
                                path
                            },
                            is_static,
                        ));
                    }
                }
            }
            let mut methods = HashSet::new();
            let mut duplicate_methods = HashSet::new();
            let mut local_types = HashSet::new();
            let mut possible_bindings: HashMap<&str, Vec<usize>> = HashMap::new();
            let mut stack = top;
            while let Some(n) = stack.pop() {
                if n.kind() == "identifier" && !is_value_use(n) {
                    if let Some(id) = text(n, source) {
                        possible_bindings
                            .entry(id)
                            .or_default()
                            .push(n.start_byte());
                    }
                }
                if let Some(id) = name(n, source) {
                    if n.kind() == "method_declaration" && !methods.insert(id) {
                        duplicate_methods.insert(id);
                    }
                    // A block-local class is visible only from its declaration.
                    // Refrain from resolving this simple name anywhere in the unit.
                    if is_type(n)
                        && n.parent()
                            .is_some_and(|p| !matches!(p.kind(), "program" | "class_body"))
                    {
                        local_types.insert(id);
                    }
                }
                let mut cursor = n.walk();
                stack.extend(n.named_children(&mut cursor));
            }
            for positions in possible_bindings.values_mut() {
                positions.sort_unstable();
            }
            index.units.insert(
                &file.path,
                Unit {
                    file,
                    tree,
                    package,
                    imports,
                    duplicate_methods,
                    local_types,
                    possible_bindings,
                },
            );
        }
        index
    }

    pub(super) fn resolve(&self, call: &ExtractedCall) -> JavaCall {
        let Some(unit) = self.units.get(call.file_path.as_str()) else {
            return JavaCall::Unresolved;
        };
        let Some(offset) = call.start_byte else {
            return JavaCall::Unresolved;
        };
        let Some(mut node) = unit
            .tree
            .root_node()
            .descendant_for_byte_range(offset, offset + 1)
        else {
            return JavaCall::Unresolved;
        };
        loop {
            if node.start_byte() == offset {
                if node.kind() == "object_creation_expression"
                    && node
                        .child_by_field_name("type")
                        .and_then(|n| text(n, &unit.file.content))
                        == Some(&call.called_name)
                {
                    return JavaCall::Constructor;
                }
                if node.kind() == "method_invocation"
                    && name(node, &unit.file.content) == Some(&call.called_name)
                {
                    return self
                        .method_target(unit, node, &call.called_name)
                        .map_or(JavaCall::Unresolved, |(target, reason)| {
                            JavaCall::Method(target, reason)
                        });
                }
            }
            let Some(parent) = node.parent() else {
                return JavaCall::Unresolved;
            };
            node = parent;
        }
    }

    fn method_target(
        &self,
        unit: &Unit<'_>,
        invocation: Node<'_>,
        called: &str,
    ) -> Option<(String, &'static str)> {
        let source = &unit.file.content;
        if unit.tree.root_node().has_error() {
            return None;
        }
        let mut method = invocation;
        while !matches!(
            method.kind(),
            "method_declaration" | "constructor_declaration"
        ) {
            if matches!(method.kind(), "lambda_expression" | "class_body") {
                return None;
            }
            method = method.parent()?;
        }
        let class = method.parent()?.parent()?;
        if class.kind() != "class_declaration" || class.parent()?.kind() != "program" {
            return None;
        }
        let args = invocation.child_by_field_name("arguments")?;
        let arity = children(args).iter().filter(|n| !n.is_extra()).count();
        let object = invocation.child_by_field_name("object");
        let (target, owner, static_only, reason) = match object.map(|n| n.kind()) {
            None if unit.method(class, called).is_none() => {
                if has_bases(class) {
                    return None;
                }
                // Methods inherited from Object take precedence over static imports.
                if matches!(
                    called,
                    "clone"
                        | "equals"
                        | "finalize"
                        | "getClass"
                        | "hashCode"
                        | "notify"
                        | "notifyAll"
                        | "toString"
                        | "wait"
                ) {
                    return None;
                }
                let import = unit.explicit_import(called, true)??;
                let (pkg, ty) = import.rsplit_once('.')?.0.rsplit_once('.')?;
                let (target, owner) = self.top_type(pkg, ty)?;
                (target, owner, true, "java-static-import")
            }
            None | Some("this") => (unit, class, false, "java-same-class"),
            Some("identifier" | "field_access") => {
                let object = object?;
                let (receiver, binding) = if object.kind() == "field_access" {
                    if object.child_by_field_name("object")?.kind() != "this" {
                        return None;
                    }
                    let receiver = text(object.child_by_field_name("field")?, source)?;
                    (
                        receiver,
                        Some(simple_type(
                            field_binding(class, receiver, source)??,
                            source,
                        )?),
                    )
                } else {
                    let receiver = text(object, source)?;
                    (
                        receiver,
                        value_binding(unit, method, class, invocation, receiver)?,
                    )
                };
                let (ty, static_only) = (binding.unwrap_or(receiver), binding.is_none());
                if [method, class]
                    .iter()
                    .filter_map(|n| n.child_by_field_name("type_parameters"))
                    .flat_map(children)
                    .filter_map(|p| {
                        children(p)
                            .into_iter()
                            .find(|n| n.kind() == "type_identifier")
                    })
                    .any(|n| text(n, source) == Some(ty))
                {
                    return None;
                }
                if has_bases(class) && !self.base_names_are_clear(unit, class, receiver, ty) {
                    return None;
                }
                if unit.local_types.contains(ty) {
                    return None;
                }
                // A static import can also introduce a field or a member type.
                if unit.explicit_import(ty, true)?.is_some() {
                    return None;
                }
                let members = children(class.child_by_field_name("body")?);
                let nested = members
                    .into_iter()
                    .find(|n| is_type(*n) && name(*n, source) == Some(ty));
                let (target, owner, reason) = if let Some(n) = nested {
                    (unit, n, "java-member-type")
                } else if let Some(import) = unit.explicit_import(ty, false)? {
                    let (pkg, name) = import.rsplit_once('.')?;
                    let (target, owner) = self.top_type(pkg, name)?;
                    (target, owner, "java-explicit-import")
                } else {
                    let (target, owner) = self.top_type(&unit.package, ty)?;
                    (
                        target,
                        owner,
                        if static_only {
                            "java-same-package"
                        } else {
                            "java-declared-receiver"
                        },
                    )
                };
                (target, owner, static_only, reason)
            }
            _ => return None,
        };
        if target.tree.root_node().has_error()
            || crosses_into_tests(&unit.file.path, &target.file.path)
            || target.duplicate_methods.contains(called)
        {
            return None;
        }
        let decl = target.method(owner, called)?;
        if static_only {
            let modifiers = children(decl)
                .into_iter()
                .find(|n| n.kind() == "modifiers")?;
            let mut cursor = modifiers.walk();
            if !modifiers
                .children(&mut cursor)
                .any(|n| n.kind() == "static")
            {
                return None;
            }
        }
        let params: Vec<_> = children(decl.child_by_field_name("parameters")?)
            .into_iter()
            .filter(|n| matches!(n.kind(), "formal_parameter" | "spread_parameter"))
            .collect();
        // An exact no-argument declaration wins over inherited varargs.
        // For other arities an inherited overload may be more specific.
        if !params.is_empty()
            && (has_bases(owner)
                || matches!((called, arity), ("equals", 1) | ("wait", 1 | 2))
                || owner.kind() == "enum_declaration"
                    && matches!(called, "compareTo" | "valueOf" | "describeConstable"))
        {
            return None;
        }
        let fits = if params
            .last()
            .is_some_and(|n| n.kind() == "spread_parameter")
        {
            arity >= params.len() - 1
        } else {
            arity == params.len()
        };
        fits.then(|| {
            (
                generate_id("Method", &format!("{}:{called}", target.file.path)),
                reason,
            )
        })
    }

    // Inspect a single indexed superclass. Interfaces, external parents and
    // deeper hierarchies can contribute unknown member types or values.
    fn base_names_are_clear(
        &self,
        unit: &Unit<'_>,
        class: Node<'_>,
        receiver: &str,
        ty: &str,
    ) -> bool {
        let check = || {
            if class.child_by_field_name("interfaces").is_some() {
                return None;
            }
            let parent = class.child_by_field_name("superclass")?;
            let simple = text(
                children(parent)
                    .into_iter()
                    .find(|n| n.kind() == "type_identifier")?,
                &unit.file.content,
            )?;
            if unit.explicit_import(simple, true)?.is_some() {
                return None;
            }
            let (pkg, base) = match unit.explicit_import(simple, false)? {
                Some(path) => path.rsplit_once('.')?,
                None => (unit.package.as_str(), simple),
            };
            let (other, base) = self.top_type(pkg, base)?;
            if base.kind() != "class_declaration"
                || has_bases(base)
                || other.tree.root_node().has_error()
            {
                return None;
            }
            let members = children(base.child_by_field_name("body")?);
            Some(
                !members
                    .iter()
                    .any(|n| is_type(*n) && name(*n, &other.file.content) == Some(ty))
                    && field_binding(base, receiver, &other.file.content)?.is_none(),
            )
        };
        check() == Some(true)
    }

    fn top_type(&self, package: &str, ty: &str) -> Option<(&Unit<'a>, Node<'_>)> {
        let path = self.top_types.get(&(package.to_owned(), ty))?.as_ref()?;
        let unit = self.units.get(path)?;
        let owner = children(unit.tree.root_node())
            .into_iter()
            .find(|n| is_type(*n) && name(*n, &unit.file.content) == Some(ty))?;
        Some((unit, owner))
    }
}

impl Unit<'_> {
    fn method<'t>(&self, class: Node<'t>, called: &str) -> Option<Node<'t>> {
        let mut members = children(class.child_by_field_name("body")?);
        while let Some(n) = members.pop() {
            if n.kind() == "enum_body_declarations" {
                members.extend(children(n));
            }
            if n.kind() == "method_declaration" && name(n, &self.file.content) == Some(called) {
                return Some(n);
            }
        }
        None
    }

    // An on-demand import may supply a value or type from outside the index.
    fn explicit_import(&self, simple: &str, is_static: bool) -> Option<Option<&str>> {
        let mut found = None;
        for &(path, stat) in &self.imports {
            if stat != is_static {
                continue;
            }
            if path == "*" {
                return None;
            }
            if path.rsplit('.').next() == Some(simple) && found.replace(path).is_some() {
                return None;
            }
        }
        Some(found)
    }
}

fn is_value_use(node: Node<'_>) -> bool {
    node.parent().is_some_and(|p| {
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
fn value_binding<'a>(
    unit: &Unit<'a>,
    method: Node<'_>,
    class: Node<'_>,
    call: Node<'_>,
    receiver: &str,
) -> Option<Option<&'a str>> {
    let source = &unit.file.content;
    let mut best = None;
    if let Some(positions) = unit.possible_bindings.get(receiver) {
        let first = positions.partition_point(|p| *p < method.start_byte());
        for &offset in positions[first..]
            .iter()
            .take_while(|p| **p < method.end_byte())
        {
            let n = method.descendant_for_byte_range(offset, offset + receiver.len())?;
            let p = n.parent()?;
            if p.child_by_field_name("name") != Some(n) {
                return None;
            }
            let decl = match p.kind() {
                "formal_parameter" if p.parent() == method.child_by_field_name("parameters") => p,
                "enhanced_for_statement" => {
                    let body = p.child_by_field_name("body")?;
                    if call.start_byte() < body.start_byte() || call.end_byte() > body.end_byte() {
                        continue;
                    }
                    p
                }
                "variable_declarator" => {
                    let decl = p.parent()?;
                    let block = decl.parent()?;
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
    let decl = match best {
        Some((_, local)) => local,
        None => match field_binding(class, receiver, source)? {
            Some(field) => field,
            None => return Some(None),
        },
    };
    Some(Some(simple_type(decl, source)?))
}

fn field_binding<'t>(class: Node<'t>, receiver: &str, source: &str) -> Option<Option<Node<'t>>> {
    for field in children(class.child_by_field_name("body")?)
        .into_iter()
        .filter(|n| n.kind() == "field_declaration")
    {
        for var in children(field)
            .into_iter()
            .filter(|n| n.kind() == "variable_declarator")
        {
            if name(var, source) == Some(receiver) {
                if var.child_by_field_name("dimensions").is_some() {
                    return None;
                }
                return Some(Some(field));
            }
        }
    }
    Some(None)
}

fn simple_type<'a>(decl: Node<'_>, source: &'a str) -> Option<&'a str> {
    let ty = decl.child_by_field_name("type")?;
    if ty.kind() != "type_identifier" {
        return None;
    }
    text(ty, source)
}
