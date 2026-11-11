mod common;

use code_explorer_db::{adapter::DatabaseBackend, inmemory::backend::InMemoryBackend};

#[test]
fn relationship_variable_returns_the_real_edge_in_all_directions() {
    let graph = common::graph();
    let expected = serde_json::to_value(graph.get_relationship("calls").unwrap()).unwrap();
    let backend = InMemoryBackend::from_graph(graph);
    for pattern in [
        "(a)-[r:CALLS]->(b)",
        "(b)<-[r:CALLS]-(a)",
        "(a)-[r:CALLS]-(b)",
    ] {
        let rows = backend
            .execute_query(&format!("MATCH {pattern} RETURN a,r,b"))
            .unwrap();
        assert!(!rows.is_empty());
        for row in rows {
            assert_eq!(row["r"], expected);
            assert!(row["a"].is_object());
            assert!(row["b"].is_object());
        }
    }
}

#[test]
fn distinct_relationships_preserve_parallel_edges_and_node_id_collisions() {
    let mut graph = common::graph();
    let mut parallel = graph.get_relationship("calls").unwrap().clone();
    parallel.id = "a".into(); // Same ID as a node, but a different entity.
    graph.add_relationship(parallel);
    let backend = InMemoryBackend::from_graph(graph);
    let rows = backend
        .execute_query("MATCH (a)-[r:CALLS]->(b) RETURN DISTINCT a,r")
        .unwrap();
    assert_eq!(rows.len(), 2);
    let mut ids: Vec<_> = rows
        .iter()
        .map(|row| row["r"]["id"].as_str().unwrap())
        .collect();
    ids.sort();
    assert_eq!(ids, ["a", "calls"]);
    assert!(rows.iter().all(|row| row["a"]["_id"] == "a"));
    assert_eq!(
        backend
            .execute_query("MATCH (a)-[r:CALLS]->(b) RETURN DISTINCT a")
            .unwrap()
            .len(),
        1
    );
}
