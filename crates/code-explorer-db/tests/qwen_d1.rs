mod common;

use code_explorer_db::{adapter::DatabaseBackend, inmemory::backend::InMemoryBackend};

#[test]
fn unknown_relationship_type_matches_nothing_in_all_directions() {
    let backend = InMemoryBackend::from_graph(common::graph());
    for pattern in [
        "(a)-[:CALL]->(b)",
        "(a)<-[:CALL]-(b)",
        "(a)-[:CALL]-(b)",
        "(a)-[:calls]->(b)",
    ] {
        let query = format!("MATCH {pattern} RETURN a,b");
        assert!(backend.execute_query(&query).unwrap().is_empty(), "{query}");
        let query = format!("MATCH {pattern} RETURN count(a)");
        assert_eq!(backend.execute_query(&query).unwrap()[0]["count"], 0);
    }
    for (pattern, count) in [
        ("(a)-[:CALLS]->(b)", 1),
        ("(a)-[]->(b)", 2),
        ("(a)-[]-(b)", 4),
    ] {
        assert_eq!(
            backend
                .execute_query(&format!("MATCH {pattern} RETURN a,b"))
                .unwrap()
                .len(),
            count
        );
    }
}
