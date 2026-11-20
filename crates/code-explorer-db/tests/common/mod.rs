use code_explorer_core::graph::types::{
    GraphNode, GraphRelationship, NodeLabel, NodeProperties, RelationshipType,
};
use code_explorer_core::graph::KnowledgeGraph;

pub fn graph() -> KnowledgeGraph {
    let mut graph = KnowledgeGraph::new();
    for (id, label) in [("a", NodeLabel::Function), ("b", NodeLabel::Function)] {
        graph.add_node(GraphNode {
            id: id.into(),
            label,
            properties: NodeProperties {
                name: id.into(),
                file_path: "src/auth.rs".into(),
                ..Default::default()
            },
        });
    }
    for (id, rel_type) in [
        ("calls", RelationshipType::Calls),
        ("imports", RelationshipType::Imports),
    ] {
        graph.add_relationship(GraphRelationship {
            id: id.into(),
            source_id: "a".into(),
            target_id: "b".into(),
            rel_type,
            confidence: 0.9,
            reason: "exact".into(),
            step: Some(2),
        });
    }
    graph
}
