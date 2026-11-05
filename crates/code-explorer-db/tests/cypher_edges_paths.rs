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
fn inheritance_graph() -> KnowledgeGraph {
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
    graph
}
fn inheritance() -> InMemoryBackend {
    InMemoryBackend::from_graph(inheritance_graph())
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

#[test]
fn bounded_path_properties_keep_values_and_filter_every_edge() {
    let backend = inheritance();
    for pattern in ["(a)-[r:EXTENDS*1..3]->(b)", "(b)<-[r:EXTENDS*1..3]-(a)"] {
        let rows = backend
            .execute_query(&format!(
                "MATCH {pattern} RETURN a.name, b.name, r.confidence, r.reason ORDER BY b.name"
            ))
            .unwrap();
        assert_eq!(rows.len(), 3);
        for row in rows {
            if row["a.name"] == "a" && row["b.name"] == "c" {
                assert_eq!(row["r.confidence"], serde_json::json!([1.0, 1.0]));
                assert_eq!(row["r.reason"], serde_json::json!(["fixture", "fixture"]));
            } else {
                assert_eq!(row["r.confidence"], 1.0);
                assert_eq!(row["r.reason"], "fixture");
            }
        }
        let rows = backend.execute_query(&format!("MATCH {pattern} WHERE r.confidence >= 0.5 AND r.reason = 'fixture' RETURN DISTINCT r.confidence, r.reason ORDER BY r.confidence")).unwrap();
        assert_eq!(
            rows,
            serde_json::json!([
                {"r.confidence": 1.0, "r.reason": "fixture"},
                {"r.confidence": [1.0, 1.0], "r.reason": ["fixture", "fixture"]}
            ])
            .as_array()
            .unwrap()
            .clone()
        );
    }
    let rows = backend
        .execute_query("MATCH (a)-[r:EXTENDS*0]->(b) RETURN DISTINCT r.confidence")
        .unwrap();
    assert_eq!(rows[0]["r.confidence"], serde_json::json!([]));
    assert!(backend
        .execute_query("MATCH (a)-[r:EXTENDS*0]->(b) WHERE r.confidence >= 0.5 RETURN r")
        .unwrap()
        .is_empty());
}

#[test]
fn relationship_identifier_aliases_work_for_edges_and_paths() {
    let backend = inheritance();
    for bounds in ["", "*1..1", "*2"] {
        let rows = backend.execute_query(&format!("MATCH (a)-[r:EXTENDS{bounds}]->(b) WHERE a.name = 'a' RETURN r.source_id, r.sourceId, r.target_id, r.targetId")).unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["r.source_id"], row["r.sourceId"]);
        assert_eq!(row["r.target_id"], row["r.targetId"]);
        assert_eq!(
            row["r.source_id"],
            if bounds == "*2" {
                serde_json::json!(["a", "b"])
            } else {
                serde_json::json!("a")
            }
        );
    }
    assert_eq!(
        backend
            .execute_query(
                "MATCH (a)-[r:EXTENDS*1..3]->(b) WHERE r.source_id = 'a' RETURN r.source_id"
            )
            .unwrap()
            .len(),
        1
    );
    // The two-edge trail must fail even though its first edge matches.
    assert!(backend
        .execute_query("MATCH (a)-[r:EXTENDS*2]->(b) WHERE r.sourceId = 'a' RETURN r")
        .unwrap()
        .is_empty());
}

#[test]
fn mixed_path_values_preserve_order_and_reject_a_low_confidence_edge() {
    let mut graph = inheritance_graph();
    let mut edge = graph.get_relationship("bc").unwrap().clone();
    edge.confidence = 0.25;
    edge.reason = "weak".into();
    graph.add_relationship(edge);
    let backend = InMemoryBackend::from_graph(graph);
    let rows = backend
        .execute_query("MATCH (a)-[r:EXTENDS*2]->(b) RETURN r.confidence, r.reason")
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["r.confidence"], serde_json::json!([1.0, 0.25]));
    assert_eq!(rows[0]["r.reason"], serde_json::json!(["fixture", "weak"]));
    let rows = backend
        .execute_query(
            "MATCH (a)-[r:EXTENDS*1..3]->(b) WHERE r.confidence >= 0.5 RETURN a.name, b.name",
        )
        .unwrap();
    assert_eq!(
        rows,
        vec![serde_json::json!({"a.name": "a", "b.name": "b"})]
    );
    for predicate in [
        "r.reason = 'fixture'",
        "r.reason <> 'weak'",
        "r.reason CONTAINS 'fix'",
        "r.reason STARTS WITH 'fix'",
        "r.reason ENDS WITH 'ture'",
    ] {
        assert!(
            backend
                .execute_query(&format!(
                    "MATCH (a)-[r:EXTENDS*2]->(b) WHERE {predicate} RETURN r"
                ))
                .unwrap()
                .is_empty(),
            "{predicate}"
        );
    }
}
