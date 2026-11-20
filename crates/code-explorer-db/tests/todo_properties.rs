use code_explorer_core::graph::{types::*, KnowledgeGraph};
use code_explorer_db::{adapter::DatabaseBackend, inmemory::backend::InMemoryBackend};

#[test]
fn todo_aliases_match_canonical_values_in_projection_filter_and_sort() {
    let mut graph = KnowledgeGraph::new();
    graph.add_node(GraphNode {
        id: "todo".into(),
        label: NodeLabel::TodoMarker,
        properties: NodeProperties {
            name: "TODO".into(),
            file_path: "source.rs".into(),
            start_line: Some(7),
            todo_text: Some("synthetic marker".into()),
            ..Default::default()
        },
    });
    let backend = InMemoryBackend::from_graph(graph);
    let rows = backend.execute_query("MATCH (n:TodoMarker) RETURN n.file, n.line, n.text, n.filePath, n.startLine, n.todoText").unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["n.file"], "source.rs");
    assert_eq!(row["n.line"], 7);
    assert_eq!(row["n.text"], "synthetic marker");
    assert_eq!(row["n.file"], row["n.filePath"]);
    assert_eq!(row["n.line"], row["n.startLine"]);
    assert_eq!(row["n.text"], row["n.todoText"]);
    let filtered = backend.execute_query("MATCH (n:TodoMarker) WHERE n.file = 'source.rs' AND n.text = 'synthetic marker' RETURN n.line ORDER BY n.line").unwrap();
    assert_eq!(filtered.len(), 1);
}
