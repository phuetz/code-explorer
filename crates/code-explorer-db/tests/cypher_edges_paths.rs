mod common;
use code_explorer_core::graph::{types::*, KnowledgeGraph};
use code_explorer_db::{adapter::DatabaseBackend, inmemory::backend::InMemoryBackend};

#[test]
fn edge_properties_project_filter_sort_and_distinguish_parallel_edges() {
    let mut graph = common::graph();
    let mut edge = graph.get_relationship("calls").unwrap().clone();
    edge.id = "parallel".into();
    edge.confidence = 0.5;
    edge.reason = "global".into();
    graph.add_relationship(edge);
    let backend = InMemoryBackend::from_graph(graph);
    for pattern in [
        "(a)-[r:CALLS]->(b)",
        "(b)<-[r:CALLS]-(a)",
        "(a)-[r:CALLS]-(b)",
    ] {
        let rows = backend
            .execute_query(&format!(
                "MATCH {pattern} RETURN DISTINCT r.confidence, r.reason ORDER BY r.confidence"
            ))
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["r.confidence"], 0.5);
        assert_eq!(rows[0]["r.reason"], "global");
        assert_eq!(rows[1]["r.confidence"], 0.9);
        assert_eq!(rows[1]["r.reason"], "exact");
    }
    let rows = backend.execute_query("MATCH (a)-[r:CALLS]->(b) WHERE r.confidence >= 0.8 AND r.reason = 'exact' RETURN r.step").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["r.step"], 2);
}
fn inheritance() -> InMemoryBackend {
    let mut graph = KnowledgeGraph::new();
    for id in ["a", "b", "c"] {
        graph.add_node(GraphNode {
            id: id.into(),
            label: NodeLabel::Class,
            properties: NodeProperties {
                name: id.into(),
                ..Default::default()
            },
        });
    }
    for (id, src, dst) in [("ab", "a", "b"), ("bc", "b", "c")] {
        graph.add_relationship(GraphRelationship {
            id: id.into(),
            source_id: src.into(),
            target_id: dst.into(),
            rel_type: RelationshipType::Extends,
            confidence: 1.0,
            reason: "fixture".into(),
            step: None,
        });
    }
    InMemoryBackend::from_graph(graph)
}
#[test]
fn bounded_paths_obey_depth_direction_labels_and_relationship_uniqueness() {
    let backend = inheritance();
    for (pattern, count) in [
        ("(a:Class)-[:EXTENDS*1..2]->(b:Class)", 3),
        ("(a)<-[:EXTENDS*1..2]-(b)", 3),
        ("(a)-[:EXTENDS*1..2]-(b)", 6),
        ("(a)-[:EXTENDS*0..1]->(b)", 5),
        ("(a)-[:EXTENDS*2]->(b)", 1),
    ] {
        assert_eq!(
            backend
                .execute_query(&format!("MATCH {pattern} RETURN a.name, b.name"))
                .unwrap()
                .len(),
            count,
            "{pattern}"
        );
    }
    let rows = backend
        .execute_query(
            "MATCH (a)-[r:EXTENDS*1..3]->(b) WHERE a.name = 'a' RETURN b.name, r ORDER BY b.name",
        )
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["r"].as_array().unwrap().len(), 1);
    assert_eq!(rows[1]["r"].as_array().unwrap().len(), 2);
    for range in ["*3..1", "*1..33", "*", "*1..", "*-1..2"] {
        assert!(backend
            .execute_query(&format!("MATCH (a)-[:EXTENDS{range}]->(b) RETURN b"))
            .is_err());
    }
}

#[test]
fn path_work_limit_is_reported_without_silent_truncation() {
    let mut graph = KnowledgeGraph::new();
    for i in 0..18 {
        graph.add_node(GraphNode {
            id: i.to_string(),
            label: NodeLabel::Class,
            properties: NodeProperties {
                name: i.to_string(),
                ..Default::default()
            },
        });
    }
    for i in 0..17 {
        for parallel in 0..2 {
            graph.add_relationship(GraphRelationship {
                id: format!("{i}-{parallel}"),
                source_id: i.to_string(),
                target_id: (i + 1).to_string(),
                rel_type: RelationshipType::Extends,
                confidence: 1.0,
                reason: "fixture".into(),
                step: None,
            });
        }
    }
    let backend = InMemoryBackend::from_graph(graph);
    let error = backend
        .execute_query("MATCH (a)-[:EXTENDS*1..32]->(b) RETURN b")
        .unwrap_err();
    assert!(error.to_string().contains("100000 expansions"), "{error}");
}
