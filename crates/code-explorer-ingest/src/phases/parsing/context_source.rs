//! Read declaration details for `context`, including from older snapshots.

use std::path::Path;

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::types::{GraphNode, NodeLabel};
use code_explorer_core::id::generate_id;
use code_explorer_core::source_read::read_source;
use tree_sitter::{Node, Parser};

use crate::phases::text_util::floor_char_boundary;

const MAX_SOURCE_LINES: usize = 120;
const MAX_SOURCE_BYTES: usize = 4096;

pub struct ContextSource {
    pub signature: Option<String>,
    pub excerpt: Option<SourceExcerpt>,
}

pub struct SourceExcerpt {
    pub text: String,
    pub truncated: bool,
}

pub fn for_node(
    repo: &Path,
    symbol: &GraphNode,
    include_source: bool,
    source_allowed: impl FnOnce() -> bool,
) -> ContextSource {
    let properties = &symbol.properties;
    let callable = matches!(
        symbol.label,
        NodeLabel::Function | NodeLabel::Method | NodeLabel::Constructor
    );
    let language = properties
        .language
        .or_else(|| SupportedLanguage::from_filename(&properties.file_path));
    let declaration_language = language.filter(|lang| {
        callable
            && matches!(
                lang,
                SupportedLanguage::Rust | SupportedLanguage::TypeScript | SupportedLanguage::Python
            )
    });
    let mut result = ContextSource {
        signature: callable.then(|| properties.name.clone()),
        excerpt: None,
    };
    if properties.start_line.is_none()
        || (!include_source && declaration_language.is_none())
        || !source_allowed()
    {
        return result;
    }
    let Ok((_, source)) = read_source(repo, &properties.file_path, None) else {
        return result;
    };

    let mut excerpt = None;
    if let Some(language) = declaration_language {
        // If the indexed declaration no longer matches, do not return the
        // contents of whatever now occupies its old line range.
        if let Some((signature, source)) = declaration_text(symbol, language, &source) {
            result.signature = Some(bounded(signature).to_owned());
            excerpt = Some(source);
        }
    } else if include_source {
        excerpt = indexed_lines(&source, properties.start_line, properties.end_line);
    }
    if include_source {
        result.excerpt = excerpt.filter(|text| !text.is_empty()).map(|text| {
            let prefix = bounded(text);
            SourceExcerpt {
                text: prefix.to_owned(),
                truncated: prefix.len() < text.len(),
            }
        });
    }
    result
}

fn declaration_text<'a>(
    symbol: &GraphNode,
    language: SupportedLanguage,
    text: &'a str,
) -> Option<(&'a str, &'a str)> {
    let props = &symbol.properties;
    let row = props.start_line?.checked_sub(1)? as usize;
    let mut parser = Parser::new();
    parser
        .set_language(&crate::grammar::get_language_for_file(
            language,
            &props.file_path,
        ))
        .ok()?;
    let tree = parser.parse(text, None)?;

    let mut stack = vec![tree.root_node()];
    let mut candidates = Vec::new();
    while let Some(node) = stack.pop() {
        if let Some((name, callable)) = declaration_at(node, symbol, row, text.as_bytes()) {
            candidates.push((node, name, callable));
        }
        let mut cursor = node.walk();
        stack.extend(
            node.named_children(&mut cursor)
                .skip_while(|child| child.end_position().row < row)
                .take_while(|child| child.start_position().row <= row),
        );
    }
    let (declaration, _, callable) = match candidates.as_slice() {
        [only] => *only,
        _ => {
            let mut matching = candidates.into_iter().filter(|(_, name, _)| {
                name.is_some_and(|name| {
                    let id = match language {
                        SupportedLanguage::Rust => {
                            super::rust::function_id(name, &props.file_path, text.as_bytes())
                        }
                        SupportedLanguage::TypeScript => {
                            super::script_method_name(name, &props.name, text.as_bytes()).map(
                                |qualified| {
                                    generate_id(
                                        symbol.label.as_str(),
                                        &format!("{}:{qualified}", props.file_path),
                                    )
                                },
                            )
                        }
                        _ => None,
                    };
                    id.as_deref() == Some(symbol.id.as_str())
                })
            });
            let candidate = matching.next()?;
            if matching.next().is_some() {
                return None;
            }
            candidate
        }
    };

    let head_end = callable.child_by_field_name("body").map_or_else(
        || declaration.end_byte(),
        |body| {
            std::iter::successors(body.prev_sibling(), Node::prev_sibling)
                .find(|token| !token.is_extra())
                .map_or(body.start_byte(), |token| token.end_byte())
        },
    );
    let start = declaration_start(declaration);
    let signature = text.get(start..head_end)?.trim_end();
    let source_start = declaration
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
        .map_or(start, |parent| parent.start_byte());
    Some((signature, text.get(source_start..declaration.end_byte())?))
}

fn declaration_at<'tree>(
    node: Node<'tree>,
    symbol: &GraphNode,
    row: usize,
    text: &[u8],
) -> Option<(Option<Node<'tree>>, Node<'tree>)> {
    let props = &symbol.properties;
    let (name, callable) = match node.kind() {
        "function_item"
        | "function_signature_item"
        | "function_definition"
        | "function_declaration"
        | "function_signature"
        | "method_definition"
        | "method_signature"
        | "abstract_method_signature" => (node.child_by_field_name("name"), node),
        "variable_declarator" | "public_field_definition" | "pair" => {
            let value = node.child_by_field_name("value")?;
            let callable = match value.kind() {
                "arrow_function" | "function_expression" => value,
                "call_expression" if node.kind() == "variable_declarator" => {
                    wrapped_callable(value, text)?
                }
                _ => return None,
            };
            let name = match node.kind() {
                "pair" => {
                    let key = node.child_by_field_name("key")?;
                    Some(if key.kind() == "string" {
                        let mut cursor = key.walk();
                        let mut fragments = key.named_children(&mut cursor);
                        fragments.find(|fragment| {
                            fragment.utf8_text(text).ok() == Some(props.name.as_str())
                        })?
                    } else {
                        key
                    })
                }
                _ => node.child_by_field_name("name"),
            };
            (name, callable)
        }
        "function_expression" if props.name == "default" => (None, node),
        _ => return None,
    };

    if let Some(name) = name {
        if name.start_position().row != row || name.utf8_text(text).ok()? != props.name {
            return None;
        }
    } else if props.name != "default"
        || node.start_position().row != row
        || !super::typescript::is_anonymous_default_export_declaration(&node, text)
    {
        return None;
    }
    // The index records the end of the name's parent (the quoted key for
    // a TypeScript string-keyed callable) and the name's starting line.
    let indexed_node = name.and_then(|name| name.parent()).unwrap_or(node);
    let end_line = indexed_node.end_position().row as u32 + 1;
    if props
        .end_line
        .is_some_and(|indexed_end| indexed_end != end_line)
    {
        return None;
    }
    Some((name, callable))
}

// Match the callable bindings indexed by the TypeScript queries, including an
// inline callback inside one nested wrapper and memo/forwardRef by reference.
fn wrapped_callable<'tree>(call: Node<'tree>, text: &[u8]) -> Option<Node<'tree>> {
    let arguments = call.child_by_field_name("arguments")?;
    if let Some(inline) = inline_argument(arguments, true) {
        return Some(inline);
    }
    let mut cursor = arguments.walk();
    let mut args = arguments
        .named_children(&mut cursor)
        .filter(|arg| !arg.is_extra());
    if args.next()?.kind() != "identifier" || args.next().is_some() {
        return None;
    }
    let wrapper = call.child_by_field_name("function")?;
    let name = match wrapper.kind() {
        "identifier" => wrapper.utf8_text(text).ok()?,
        "member_expression"
            if wrapper
                .child_by_field_name("object")?
                .utf8_text(text)
                .ok()?
                == "React" =>
        {
            wrapper
                .child_by_field_name("property")?
                .utf8_text(text)
                .ok()?
        }
        _ => return None,
    };
    matches!(name, "memo" | "forwardRef").then_some(call)
}

fn inline_argument(arguments: Node<'_>, nested: bool) -> Option<Node<'_>> {
    let mut cursor = arguments.walk();
    let mut args = arguments.named_children(&mut cursor);
    args.find_map(|arg| match arg.kind() {
        "arrow_function" | "function_expression" => Some(arg),
        "call_expression" if nested => {
            inline_argument(arg.child_by_field_name("arguments")?, false)
        }
        _ => None,
    })
}

fn declaration_start(mut node: Node<'_>) -> usize {
    if node.kind() == "variable_declarator" && node.prev_named_sibling().is_none() {
        if let Some(parent) = node.parent() {
            node = parent;
        }
    }
    node.parent()
        .filter(|parent| parent.kind() == "export_statement")
        .map_or(node.start_byte(), |parent| parent.start_byte())
}

fn indexed_lines(text: &str, start: Option<u32>, end: Option<u32>) -> Option<&str> {
    let start = start?;
    let mut lines = text.split_inclusive('\n');
    let mut offset = 0;
    for _ in 0..start.checked_sub(1)? {
        offset += lines.next()?.len();
    }
    let length: usize = lines
        .take((end.unwrap_or(start).checked_sub(start)? + 1) as usize)
        .map(str::len)
        .sum();
    Some(
        text.get(offset..offset + length)?
            .trim_end_matches(['\r', '\n']),
    )
}

fn bounded(text: &str) -> &str {
    let line_end = text
        .match_indices('\n')
        .nth(MAX_SOURCE_LINES - 1)
        .map_or(text.len(), |(offset, _)| offset);
    &text[..floor_char_boundary(text, line_end.min(MAX_SOURCE_BYTES))]
}
