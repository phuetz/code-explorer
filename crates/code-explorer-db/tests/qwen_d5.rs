mod common;

use code_explorer_db::{adapter::DatabaseBackend, inmemory::backend::InMemoryBackend};

#[test]
fn unknown_labels_and_relationship_types_both_match_nothing() {
    let backend = InMemoryBackend::from_graph(common::graph());
    for query in [
        "MATCH (n:Functon) RETURN n",
        "MATCH (n:function) RETURN n",
        "MATCH (a)-[:CALL]->(b) RETURN a,b",
    ] {
        assert!(backend.execute_query(query).unwrap().is_empty(), "{query}");
    }
}
