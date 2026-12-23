//! Creates the function nodes of anonymous Express handlers and moves the calls
//! they contain under them.

use std::collections::HashSet;

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::types::{GraphNode, GraphRelationship, NodeLabel, NodeProperties};
use code_explorer_core::graph::RelationshipType;
use code_explorer_core::id::generate_id;
use tree_sitter::Node;

use crate::phases::express_routes::route_handlers;
use crate::phases::structure::FileEntry;

use super::{CallForm, ExtractedData};

pub(super) fn bind_express_handlers(
    root: Node,
    file: &FileEntry,
    lang: SupportedLanguage,
    file_node_id: &str,
    nodes: &mut Vec<GraphNode>,
    relationships: &mut Vec<GraphRelationship>,
    extracted: &mut ExtractedData,
) {
    let content = file.content.as_bytes();
    let mut handlers = route_handlers(root, content);
    // Innermost first: a handler declared inside another keeps its own calls.
    handlers.sort_by_key(|(node, _)| node.end_byte() - node.start_byte());
    // Callers that keep their calls: handlers already done and, below, the
    // functions declared inside a handler.
    let mut kept = HashSet::new();
    for (handler, name) in handlers {
        let id = generate_id("Function", &format!("{}:{name}", file.path));
        let outer = super::find_enclosing_method_id(&handler, &file.path, content)
            .unwrap_or_else(|| file_node_id.to_string());
        local_functions(handler, &file.path, content, &mut kept);
        for call in &mut extracted.calls {
            let inside = call
                .start_byte
                .is_some_and(|byte| handler.start_byte() <= byte && byte < handler.end_byte());
            if inside && call.file_path == file.path && !kept.contains(&call.source_id) {
                call.source_id = id.clone();
            }
        }
        kept.insert(id.clone());
        nodes.push(GraphNode {
            id: id.clone(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name,
                file_path: file.path.clone(),
                start_line: Some(handler.start_position().row as u32 + 1),
                end_line: Some(handler.end_position().row as u32 + 1),
                language: Some(lang),
                is_exported: Some(false),
                complexity: Some(super::compute_complexity(handler, content)),
                ast_framework_reason: Some("express route handler".to_string()),
                ..Default::default()
            },
        });
        // The function that registers the handler stays upstream of it.
        if outer != file_node_id {
            relationships.push(GraphRelationship {
                id: format!("calls_{outer}_{id}"),
                source_id: outer.clone(),
                target_id: id.clone(),
                rel_type: RelationshipType::Calls,
                confidence: 1.0,
                reason: "express-route-registration".to_string(),
                step: None,
            });
        }
        relationships.push(GraphRelationship {
            id: format!("defines_{file_node_id}_{id}"),
            source_id: file_node_id.to_string(),
            target_id: id,
            rel_type: RelationshipType::Defines,
            confidence: 1.0,
            reason: "express_route_handler".to_string(),
            step: None,
        });
    }
    // Constructor calls carry a position only for the attribution above.
    for call in &mut extracted.calls {
        if call.file_path == file.path && call.call_form == CallForm::Constructor {
            call.start_byte = None;
        }
    }
}

/// Ids of the functions declared by name inside a handler. A variable that only
/// holds the result of `list.filter(..)` is not one of them.
fn local_functions(handler: Node, path: &str, content: &[u8], ids: &mut HashSet<String>) {
    let mut pending = vec![handler];
    while let Some(node) = pending.pop() {
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));
        let declared = match node.kind() {
            "function_declaration" | "generator_function_declaration" | "method_definition" => true,
            "arrow_function" | "function_expression" => node.parent().is_some_and(|parent| {
                matches!(
                    parent.kind(),
                    "variable_declarator" | "pair" | "public_field_definition"
                )
            }),
            _ => false,
        };
        if !declared {
            continue;
        }
        // The id is the one a call written inside the function receives.
        if let Some(id) = node
            .child_by_field_name("body")
            .and_then(|body| super::find_enclosing_method_id(&body, path, content))
        {
            ids.insert(id);
        }
    }
}
