//! Read declaration details for `context`, including from older snapshots.

use std::path::Path;

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::types::{GraphNode, NodeLabel, RelationshipType};
use code_explorer_core::graph::KnowledgeGraph;
use code_explorer_core::id::generate_id;
use code_explorer_core::source_read::read_source;
use tree_sitter::{Node, Parser};

use crate::phases::text_util::floor_char_boundary;

const MAX_SOURCE_LINES: usize = 120;
const MAX_SOURCE_BYTES: usize = 4096;

pub struct ContextSource {
    pub signature: Option<String>,
    pub source: Option<Result<SourceExcerpt, &'static str>>,
}

pub struct SourceExcerpt {
    pub text: String,
    pub truncated: bool,
}

pub fn for_node(
    repo: &Path,
    graph: &KnowledgeGraph,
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
                SupportedLanguage::Rust
                    | SupportedLanguage::Rattle
                    | SupportedLanguage::TypeScript
                    | SupportedLanguage::JavaScript
                    | SupportedLanguage::Python
            )
    });
    let mut result = ContextSource {
        signature: declaration_language.map(|_| properties.name.clone()),
        source: None,
    };
    if !include_source && declaration_language.is_none() {
        return result;
    }

    let source = (|| {
        let start = properties
            .start_line
            .ok_or("The index has no source range for this symbol.")?;
        if declaration_language == Some(SupportedLanguage::Python)
            && has_multiple_method_owners(graph, &symbol.id)
        {
            return Err(
                "Several Python classes share this indexed method. Its source is ambiguous.",
            );
        }
        if !source_allowed() {
            return Err("The source file is unavailable in the selected repository.");
        }
        let (_, text) = read_source(repo, &properties.file_path, None)
            .map_err(|_| "The source file could not be read with the source access rules.")?;
        let file = graph
            .get_node(&generate_id(
                NodeLabel::File.as_str(),
                &properties.file_path,
            ))
            .map(|node| &node.properties);
        let indexed_hash = file.and_then(|file| file.indexed_source_hash.as_deref());
        // Use the exact text that the parser saw. Code ingestion removes a
        // UTF-8 BOM, while document indexing reads the text as-is.
        let text = if file.is_some_and(|file| file.language.is_some()) {
            text.trim_start_matches('\u{feff}')
        } else {
            &text
        };
        // Compare the buffer that will be returned, against the fingerprint in
        // this snapshot. Reading a separate manifest could race a reindex.
        if indexed_hash.is_some_and(|hash| hash != crate::manifest::compute_hash_from_content(text))
        {
            return Err(
                "The source file changed since indexing. Reindex before requesting source.",
            );
        }

        let declaration =
            declaration_language.and_then(|lang| declaration_text(symbol, lang, text));
        if let Some((signature, _)) = declaration {
            result.signature = Some(bounded(signature).to_owned());
        }
        if !include_source {
            return Ok(None);
        }
        if indexed_hash.is_none() {
            return Err(
                "The index lacks a source fingerprint. Run 'code-explorer analyze --force'.",
            );
        }
        let excerpt = match declaration_language {
            Some(_) => declaration.map(|(_, source)| source),
            None => indexed_lines(text, start, properties.end_line),
        }
        .filter(|text| !text.is_empty())
        .ok_or("The indexed source range could not be matched to a declaration.")?;
        let prefix = bounded(excerpt);
        Ok(Some(SourceExcerpt {
            text: prefix.to_owned(),
            truncated: prefix.len() < excerpt.len(),
        }))
    })();
    if include_source {
        result.source = source.transpose();
    }
    result
}

fn has_multiple_method_owners(graph: &KnowledgeGraph, symbol_id: &str) -> bool {
    let mut owners = graph
        .iter_relationships()
        .filter(|edge| edge.rel_type == RelationshipType::HasMethod && edge.target_id == symbol_id)
        .map(|edge| &edge.source_id);
    owners
        .next()
        .is_some_and(|first| owners.any(|owner| owner != first))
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
    let sanitized = (language == SupportedLanguage::Rattle).then(|| super::rattle::sanitize(text));
    let parse_text = sanitized.as_deref().unwrap_or(text);
    let tree = parser.parse(parse_text, None)?;

    let mut stack = vec![tree.root_node()];
    let mut candidates = Vec::new();
    while let Some(node) = stack.pop() {
        if let Some((name, callable)) = declaration_at(node, symbol, row, parse_text.as_bytes()) {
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
                        SupportedLanguage::Rust | SupportedLanguage::Rattle => {
                            super::rust::function_id(name, &props.file_path, parse_text.as_bytes())
                        }
                        SupportedLanguage::TypeScript | SupportedLanguage::JavaScript => {
                            super::script_method_name(name, &props.name, parse_text.as_bytes()).map(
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

// Match the callable bindings indexed by the JS/TS queries, including an
// inline callback inside one nested wrapper and memo/forwardRef by reference.
fn wrapped_callable<'tree>(call: Node<'tree>, text: &[u8]) -> Option<Node<'tree>> {
    let arguments = call.child_by_field_name("arguments")?;
    if let Some(inline) = inline_argument(arguments, true) {
        return Some(inline);
    }
    let mut cursor = arguments.walk();
    if !arguments
        .named_children(&mut cursor)
        .any(|arg| arg.kind() == "identifier")
    {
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

fn indexed_lines(text: &str, start: u32, end: Option<u32>) -> Option<&str> {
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
    let end = floor_char_boundary(text, line_end.min(MAX_SOURCE_BYTES));
    let prefix = &text[..end];
    if text.as_bytes().get(end) == Some(&b'\n') {
        return prefix.strip_suffix('\r').unwrap_or(prefix);
    }
    prefix
}
