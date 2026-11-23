//! Directed shortest paths with an explicit relationship filter. No structural fallback.
use crate::graph::{KnowledgeGraph, RelationshipType};
use crate::symbol::selection::{select_symbol, SymbolAmbiguity};
use std::collections::{HashMap, VecDeque};

pub const DEFAULT_MAX_DEPTH: usize = 8;
pub const MAX_DEPTH: usize = 1000;

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error(transparent)]
    Ambiguous(#[from] SymbolAmbiguity),
    #[error("Symbol '{0}' not found; use query/context to find an exact ID")]
    NotFound(String),
    #[error("max_depth must be between 0 and {MAX_DEPTH}")]
    InvalidDepth,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathNode {
    pub id: String,
    pub name: String,
    pub label: String,
    pub file_path: String,
    pub start_line: Option<u32>,
}
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathEdge {
    pub id: String,
    pub source: String,
    pub target: String,
    #[serde(rename = "type")]
    pub rel_type: String,
    pub confidence: f64,
    pub reason: String,
}
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathResult {
    pub found: bool,
    pub relation: String,
    pub max_depth: usize,
    pub nodes: Vec<PathNode>,
    pub edges: Vec<PathEdge>,
}

pub fn find_path(
    graph: &KnowledgeGraph,
    from: &str,
    to: &str,
    relation: RelationshipType,
    max_depth: usize,
) -> Result<PathResult, PathError> {
    if max_depth > MAX_DEPTH {
        return Err(PathError::InvalidDepth);
    }
    let start =
        select_symbol(graph, from, None)?.ok_or_else(|| PathError::NotFound(from.into()))?;
    let end = select_symbol(graph, to, None)?.ok_or_else(|| PathError::NotFound(to.into()))?;
    let mut adjacency: HashMap<&str, Vec<_>> = HashMap::new();
    for edge in graph
        .iter_relationships()
        .filter(|e| e.rel_type == relation)
    {
        if graph.get_node(&edge.source_id).is_some() && graph.get_node(&edge.target_id).is_some() {
            adjacency.entry(&edge.source_id).or_default().push(edge);
        }
    }
    for edges in adjacency.values_mut() {
        edges.sort_by(|a, b| (&a.target_id, &a.id).cmp(&(&b.target_id, &b.id)));
    }
    let mut parents = HashMap::new();
    parents.insert(start.id.as_str(), None);
    let mut queue = VecDeque::from([(start.id.as_str(), 0)]);
    while let Some((id, depth)) = queue.pop_front() {
        if id == end.id {
            break;
        }
        if depth >= max_depth {
            continue;
        }
        for &edge in adjacency.get(id).into_iter().flatten() {
            if !parents.contains_key(edge.target_id.as_str()) {
                parents.insert(edge.target_id.as_str(), Some(edge));
                queue.push_back((&edge.target_id, depth + 1));
            }
        }
    }
    let mut result = PathResult {
        found: parents.contains_key(end.id.as_str()),
        relation: relation.as_str().into(),
        max_depth,
        nodes: vec![],
        edges: vec![],
    };
    if !result.found {
        return Ok(result);
    }
    let mut current = end.id.as_str();
    loop {
        let node = graph.get_node(current).expect("path endpoints exist");
        result.nodes.push(PathNode {
            id: node.id.clone(),
            name: node.properties.name.clone(),
            label: node.label.as_str().into(),
            file_path: node.properties.file_path.clone(),
            start_line: node.properties.start_line,
        });
        let Some(edge) = parents[current] else {
            break;
        };
        result.edges.push(PathEdge {
            id: edge.id.clone(),
            source: edge.source_id.clone(),
            target: edge.target_id.clone(),
            rel_type: edge.rel_type.as_str().into(),
            confidence: edge.confidence,
            reason: edge.reason.clone(),
        });
        current = &edge.source_id;
    }
    result.nodes.reverse();
    result.edges.reverse();
    Ok(result)
}
