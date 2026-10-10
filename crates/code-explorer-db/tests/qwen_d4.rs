use code_explorer_core::graph::KnowledgeGraph;
use code_explorer_db::{adapter::DatabaseBackend, inmemory::backend::InMemoryBackend};

#[test]
fn overflowing_integer_reports_the_literal_and_its_position() {
    let backend = InMemoryBackend::from_graph(KnowledgeGraph::new());
    for literal in ["9223372036854775808", "99999999999999999999"] {
        let query = format!("MATCH (n) WHERE n.x = {literal} RETURN n");
        let error = backend.execute_query(&query).unwrap_err().to_string();
        assert!(error.contains("Invalid integer literal"), "{error}");
        assert!(error.contains(literal), "{error}");
        assert!(error.contains("position 22"), "{error}");
    }
    assert!(backend
        .execute_query("MATCH (n) WHERE n.x = 9223372036854775807 RETURN n")
        .is_ok());
}
