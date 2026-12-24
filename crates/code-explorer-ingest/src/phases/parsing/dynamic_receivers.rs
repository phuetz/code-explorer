//! Calls made on a module object obtained from `import("literal")`, outside the
//! declaration forms handled by the named bindings:
//!
//! ```ts
//! import("./a.js").then((m) => m.run());
//! (await import("./a.js")).run();
//! let cached; cached = await import("./a.js"); cached.run();
//! ```
//!
//! Each such call gets a private module alias, so the binding stays limited to
//! that call: another variable with the same name in the file is not affected.
//! A computed path, or a variable that may hold anything else, stays unlinked.

use code_explorer_core::config::languages::SupportedLanguage;
use tree_sitter::Node;

use crate::phases::structure::FileEntry;

use super::{ExtractedData, ExtractedImport};

pub(super) fn bind_dynamic_import_receivers(
    root: Node,
    file: &FileEntry,
    lang: SupportedLanguage,
    extracted: &mut ExtractedData,
) {
    if !file.content.contains("import(") {
        return;
    }
    let content = file.content.as_bytes();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));

        let Some(source) = call_receiver_source(node, content) else {
            continue;
        };
        let member = |field| {
            node.child_by_field_name("function")?
                .child_by_field_name(field)?
                .utf8_text(content)
                .ok()
        };
        let (object, called) = (member("object"), member("property"));
        let position = node.start_position();
        let alias = format!("dynamicImport_{}_{}", position.row + 1, node.start_byte());
        let mut bound = false;
        for call in &mut extracted.calls {
            // `m.create()` and `m.create().run()` start at the same byte: only
            // the first is a call on the module.
            if call.file_path == file.path
                && call.start_byte == Some(node.start_byte())
                && Some(call.called_name.as_str()) == called
                && (call.receiver_name.is_none() || call.receiver_name.as_deref() == object)
            {
                call.receiver_name = Some(alias.clone());
                bound = true;
            }
        }
        if bound {
            extracted.imports.push(ExtractedImport {
                file_path: file.path.clone(),
                binding_text: Some(format!("import * as {alias} from \"{source}\"")),
                raw_import_path: source,
                language: lang.as_str().to_string(),
                type_only: false,
            });
        }
    }
}

/// Module path behind the receiver of a member call, when it is certain.
fn call_receiver_source(call: Node, content: &[u8]) -> Option<String> {
    if call.kind() != "call_expression" {
        return None;
    }
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    let (object, awaited) = unwrap_receiver(function.child_by_field_name("object")?);
    match object.kind() {
        // Without `await` the receiver is the promise, not the module.
        "call_expression" if awaited => literal_import_source(object, content),
        "identifier" if !awaited => variable_source(object.utf8_text(content).ok()?, call, content),
        _ => None,
    }
}

fn unwrap_receiver(mut node: Node) -> (Node, bool) {
    let mut awaited = false;
    while matches!(
        node.kind(),
        "parenthesized_expression"
            | "await_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression"
    ) {
        awaited |= node.kind() == "await_expression";
        let Some(child) = node.named_child(0) else {
            break;
        };
        node = child;
    }
    (node, awaited)
}

fn literal_import_source(call: Node, content: &[u8]) -> Option<String> {
    if call.child_by_field_name("function")?.kind() != "import" {
        return None;
    }
    let argument = call.child_by_field_name("arguments")?.named_child(0)?;
    if argument.kind() != "string" {
        return None;
    }
    let text = argument.utf8_text(content).ok()?;
    Some(text.trim_matches(['"', '\'']).to_string())
}

/// Find the declaration of `name` visible from `from`, then what it can hold.
fn variable_source(name: &str, from: Node, content: &[u8]) -> Option<String> {
    let mut node = from;
    while let Some(parent) = node.parent() {
        if is_function(parent) && parameters_bind(parent, name, content) {
            return then_parameter_source(parent, name, content);
        }
        let header = match parent.kind() {
            "catch_clause" => parent.child_by_field_name("parameter"),
            "for_in_statement" => parent.child_by_field_name("left"),
            "for_statement" => parent.child_by_field_name("initializer"),
            _ => None,
        };
        if header.is_some_and(|header| mentions_binding(header, name, content)) {
            return None;
        }
        if matches!(parent.kind(), "statement_block" | "program") {
            if let Some(declaration) = direct_declaration(parent, name, content) {
                return assigned_source(parent, declaration, name, content);
            }
        }
        node = parent;
    }
    None
}

fn is_function(node: Node) -> bool {
    matches!(
        node.kind(),
        "arrow_function"
            | "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
    )
}

fn parameters_bind(function: Node, name: &str, content: &[u8]) -> bool {
    function
        .child_by_field_name("parameters")
        .or_else(|| function.child_by_field_name("parameter"))
        .is_some_and(|parameters| mentions_binding(parameters, name, content))
}

/// True when `name` appears as a binding inside a parameter list or pattern.
fn mentions_binding(node: Node, name: &str, content: &[u8]) -> bool {
    match node.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            node.utf8_text(content) == Ok(name)
        }
        "type_annotation" => false,
        _ => {
            let mut cursor = node.walk();
            let found = node
                .named_children(&mut cursor)
                .any(|child| mentions_binding(child, name, content));
            found
        }
    }
}

/// `import("./a").then((name) => ...)`: the first parameter is the module.
fn then_parameter_source(callback: Node, name: &str, content: &[u8]) -> Option<String> {
    let arguments = callback
        .parent()
        .filter(|node| node.kind() == "arguments")?;
    if arguments.named_child(0)?.id() != callback.id() {
        return None;
    }
    let then_call = arguments.parent()?;
    let function = then_call.child_by_field_name("function")?;
    if function.kind() != "member_expression"
        || function.child_by_field_name("property")?.utf8_text(content) != Ok("then")
    {
        return None;
    }
    let first = match callback.child_by_field_name("parameter") {
        Some(parameter) => parameter,
        None => {
            let parameter = callback.child_by_field_name("parameters")?.named_child(0)?;
            parameter
                .child_by_field_name("pattern")
                .unwrap_or(parameter)
        }
    };
    if first.kind() != "identifier" || first.utf8_text(content) != Ok(name) {
        return None;
    }
    let body = callback.child_by_field_name("body")?;
    let mut values = Vec::new();
    if !assigned_values(body, name, content, &mut values) || !values.is_empty() {
        return None;
    }
    literal_import_source(function.child_by_field_name("object")?, content)
}

/// The declarator of `name` written directly in this block, or the function or
/// class declaration that takes the name.
fn direct_declaration<'tree>(
    block: Node<'tree>,
    name: &str,
    content: &[u8],
) -> Option<Node<'tree>> {
    let mut cursor = block.walk();
    for mut statement in block.named_children(&mut cursor) {
        if statement.kind() == "export_statement" {
            match statement.child_by_field_name("declaration") {
                Some(declaration) => statement = declaration,
                None => continue,
            }
        }
        if matches!(
            statement.kind(),
            "lexical_declaration" | "variable_declaration"
        ) {
            let mut declarators = statement.walk();
            for declarator in statement.named_children(&mut declarators) {
                if declarator
                    .child_by_field_name("name")
                    .is_some_and(|pattern| mentions_binding(pattern, name, content))
                {
                    return Some(declarator);
                }
            }
        } else if statement
            .child_by_field_name("name")
            .is_some_and(|own| own.utf8_text(content) == Ok(name))
        {
            return Some(statement);
        }
    }
    None
}

/// A variable declared empty and only ever assigned one literal import.
/// Declarations with an initial value are left to the named bindings.
fn assigned_source(scope: Node, declaration: Node, name: &str, content: &[u8]) -> Option<String> {
    if declaration.kind() != "variable_declarator"
        || declaration.child_by_field_name("name")?.kind() != "identifier"
        || declaration
            .child_by_field_name("value")
            .is_some_and(|value| !matches!(value.kind(), "null" | "undefined"))
    {
        return None;
    }
    let mut values = Vec::new();
    let mut cursor = scope.walk();
    for statement in scope.named_children(&mut cursor) {
        if !assigned_values(statement, name, content, &mut values) {
            return None;
        }
    }
    let mut source = None;
    for value in values {
        let (value, awaited) = unwrap_receiver(value);
        if matches!(value.kind(), "null" | "undefined") {
            continue;
        }
        let found = literal_import_source(value, content).filter(|_| awaited)?;
        if source.as_ref().is_some_and(|known| *known != found) {
            return None;
        }
        source = Some(found);
    }
    source
}

/// Collect the right-hand sides assigned to `name`, skipping inner scopes that
/// declare their own. False when an assignment cannot be read.
fn assigned_values<'tree>(
    node: Node<'tree>,
    name: &str,
    content: &[u8],
    values: &mut Vec<Node<'tree>>,
) -> bool {
    if is_function(node) && parameters_bind(node, name, content) {
        return true;
    }
    if node.kind() == "statement_block" && direct_declaration(node, name, content).is_some() {
        return true;
    }
    if matches!(
        node.kind(),
        "assignment_expression" | "augmented_assignment_expression"
    ) {
        if let Some(left) = node.child_by_field_name("left") {
            if left.kind() == "identifier" && left.utf8_text(content) == Ok(name) {
                let operator = node
                    .child_by_field_name("operator")
                    .and_then(|operator| operator.utf8_text(content).ok());
                if !matches!(operator, None | Some("??=" | "||=")) {
                    return false;
                }
                let Some(right) = node.child_by_field_name("right") else {
                    return false;
                };
                values.push(right);
            } else if matches!(left.kind(), "object_pattern" | "array_pattern")
                && mentions_binding(left, name, content)
            {
                return false;
            }
        }
    }
    let mut cursor = node.walk();
    let readable = node
        .named_children(&mut cursor)
        .all(|child| assigned_values(child, name, content, values));
    readable
}
