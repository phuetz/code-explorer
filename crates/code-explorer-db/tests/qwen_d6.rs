use code_explorer_core::graph::{
    types::{GraphNode, NodeLabel, NodeProperties},
    KnowledgeGraph,
};
use code_explorer_db::{adapter::DatabaseBackend, inmemory::backend::InMemoryBackend};

fn backend() -> InMemoryBackend {
    let mut graph = KnowledgeGraph::new();
    for i in 0..150 {
        graph.add_node(GraphNode {
            id: format!("function{i}"),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "auth".into(),
                ..Default::default()
            },
        });
    }
    graph.add_node(GraphNode {
        id: "class".into(),
        label: NodeLabel::Class,
        properties: NodeProperties {
            name: "auth".into(),
            ..Default::default()
        },
    });
    InMemoryBackend::from_graph(graph)
}

#[test]
fn fts_rejects_extra_arguments() {
    let backend = backend();
    assert!(backend
        .execute_query("CALL QUERY_FTS_INDEX('fts_Function','auth','1','ignored')")
        .is_err());
}

#[test]
fn fts_rejects_unknown_and_unindexed_names() {
    let backend = backend();
    for index in ["Function", "fts_", "fts_Functon", "fts_Process"] {
        let result = backend.execute_query(&format!("CALL QUERY_FTS_INDEX('{index}','auth')"));
        assert!(result.is_err(), "accepted unknown index {index}");
        let error = result.unwrap_err().to_string();
        assert!(error.contains("Unknown FTS index"), "{error}");
    }
    assert!(backend
        .execute_query("CALL QUERY_FTS_INDEX('fts_Class','auth')")
        .unwrap()
        .iter()
        .all(|r| r["label"] == "Class"));
    assert!(backend
        .execute_query("CALL QUERY_FTS_INDEX('fts_Method','auth')")
        .unwrap()
        .is_empty());
}

#[test]
fn fts_honors_optional_limit_including_above_default_cap() {
    let backend = backend();
    assert_eq!(
        backend
            .execute_query("CALL QUERY_FTS_INDEX('fts_Function','auth')")
            .unwrap()
            .len(),
        100
    );
    for limit in [0, 1, 120, 200] {
        for argument in [format!("'{limit}'"), limit.to_string()] {
            let query = format!("CALL QUERY_FTS_INDEX('fts_Function','auth',{argument})");
            assert_eq!(backend.execute_query(&query).unwrap().len(), limit.min(150));
        }
    }
}

#[test]
fn fts_rejects_invalid_limits() {
    let backend = backend();
    for limit in ["junk", "-1", "1.5", "999999999999999999999999999999"] {
        assert!(backend
            .execute_query(&format!(
                "CALL QUERY_FTS_INDEX('fts_Function','auth','{limit}')"
            ))
            .is_err());
    }
}
