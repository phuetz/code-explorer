//! Anonymous Express handlers, named after their method and path.
//!
//! `router.get('/users/:id', (req, res) => ...)` is the function `GET
//! /users/{id}`. Path parameters are written with braces because `:` separates
//! the parts of a node id. Routes registered twice in a file are numbered in
//! source order (`GET / #2`), so ids do not change between two indexings of the
//! same content. The last argument of a route is its handler; functions given
//! before it are middlewares and are numbered after it.

use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

const METHODS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "head", "options", "all", "use",
];

/// How many wrappers may surround a handler.
const WRAPPER_DEPTH: u8 = 3;

/// The anonymous handlers of a script file with their route name, in source
/// order.
pub(crate) fn route_handlers<'tree>(
    root: Node<'tree>,
    content: &[u8],
) -> Vec<(Node<'tree>, String)> {
    let mut routers = HashSet::new();
    let mut calls = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));
        match node.kind() {
            "call_expression" => calls.push(node),
            "variable_declarator" => {
                if let Some(name) = router_declaration(node, content) {
                    routers.insert(name);
                }
            }
            _ => {}
        }
    }
    calls.sort_by_key(|call| {
        // Chained calls share their start; the property gives the source order.
        call.child_by_field_name("arguments")
            .map_or(call.start_byte(), |arguments| arguments.start_byte())
    });

    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut handlers = Vec::new();
    for call in calls {
        let Some((route, arguments)) = route_call(call, content, &routers) else {
            continue;
        };
        let mut functions = Vec::new();
        let mut cursor = arguments.walk();
        let mut given: Vec<_> = arguments
            .named_children(&mut cursor)
            .skip(1)
            .filter(|argument| argument.kind() != "comment")
            .collect();
        if let Some(handler) = given.pop() {
            anonymous_functions(handler, 0, &mut functions);
        }
        // `requireAuth((req) => ..)` calls that function itself, whenever it
        // likes: only a function given directly is run for the route.
        for middleware in given {
            anonymous_functions(middleware, WRAPPER_DEPTH, &mut functions);
        }
        for function in functions {
            let count = seen.entry(route.clone()).or_default();
            *count += 1;
            let name = match *count {
                1 => route.clone(),
                n => format!("{route} #{n}"),
            };
            handlers.push((function, name));
        }
    }
    handlers
}

/// `const api = Router()`, `express.Router()` or `express()`.
fn router_declaration(declarator: Node, content: &[u8]) -> Option<String> {
    let value = declarator.child_by_field_name("value")?;
    if value.kind() != "call_expression" {
        return None;
    }
    let function = value.child_by_field_name("function")?;
    let called = function.utf8_text(content).ok()?;
    if !matches!(called, "Router" | "express" | "express.Router") {
        return None;
    }
    let name = declarator.child_by_field_name("name")?;
    name.utf8_text(content).ok().map(str::to_string)
}

fn route_call<'tree>(
    call: Node<'tree>,
    content: &[u8],
    routers: &HashSet<String>,
) -> Option<(String, Node<'tree>)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    let method = function
        .child_by_field_name("property")?
        .utf8_text(content)
        .ok()?;
    if !METHODS.contains(&method) {
        return None;
    }
    let mut object = function.child_by_field_name("object")?;
    // `router.get(..).post(..)`: each call returns the router.
    while object.kind() == "call_expression" {
        let chained = object.child_by_field_name("function")?;
        let name = chained.child_by_field_name("property")?;
        if !METHODS.contains(&name.utf8_text(content).ok()?) {
            return None;
        }
        object = chained.child_by_field_name("object")?;
    }
    let receiver = match object.kind() {
        "identifier" => object,
        "member_expression" => object.child_by_field_name("property")?,
        _ => return None,
    }
    .utf8_text(content)
    .ok()?;
    let lower = receiver.to_ascii_lowercase();
    if !routers.contains(receiver) && !lower.ends_with("router") && !lower.ends_with("app") {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let first = arguments.named_child(0)?;
    if !matches!(first.kind(), "string" | "template_string") {
        return None;
    }
    let path = first.utf8_text(content).ok()?;
    let path = path.trim_matches(['"', '\'', '`']);
    if !path.starts_with('/') || path.contains("${") {
        return None;
    }
    Some((
        format!("{} {}", method.to_ascii_uppercase(), readable_path(path)),
        arguments,
    ))
}

fn readable_path(path: &str) -> String {
    path.split('/')
        .map(|segment| match segment.strip_prefix(':') {
            Some(parameter) => {
                let end = parameter
                    .find(|c: char| !c.is_alphanumeric() && c != '_')
                    .unwrap_or(parameter.len());
                format!("{{{}}}{}", &parameter[..end], &parameter[end..])
            }
            None => segment.to_string(),
        })
        .collect::<Vec<_>>()
        .join("/")
        .replace(':', "_")
}

/// The handler itself, or the function given to a wrapper such as
/// `asyncHandler(fn)` or to a list of handlers.
fn anonymous_functions<'tree>(node: Node<'tree>, depth: u8, found: &mut Vec<Node<'tree>>) {
    match node.kind() {
        "arrow_function" | "function_expression" => {
            if node.child_by_field_name("name").is_none() {
                found.push(node);
            }
            return;
        }
        "call_expression" => {
            // `asyncHandler(fn)` or `utils.asyncHandler(fn)`.
            let wrapper = node
                .child_by_field_name("function")
                .is_some_and(|function| {
                    function.kind() == "identifier"
                        || function
                            .child_by_field_name("object")
                            .is_some_and(|object| object.kind() == "identifier")
                });
            let Some(arguments) = node.child_by_field_name("arguments").filter(|_| wrapper) else {
                return;
            };
            if depth < WRAPPER_DEPTH {
                let mut cursor = arguments.walk();
                for argument in arguments.named_children(&mut cursor) {
                    anonymous_functions(argument, depth + 1, found);
                }
            }
            return;
        }
        "array" | "as_expression" | "parenthesized_expression" => {}
        _ => return,
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        anonymous_functions(child, depth, found);
    }
}
