use code_explorer_core::graph::{
    types::{GraphNode, NodeLabel, NodeProperties},
    KnowledgeGraph,
};
use code_explorer_db::{adapter::DatabaseBackend, inmemory::backend::InMemoryBackend};

#[test]
fn order_by_nan_is_total_across_input_rotations() {
    let values = ["NaN", "1", "2", "-inf", "inf", "-0", "0", "text"];
    let expected = ["-inf", "-0", "0", "1", "2", "inf", "NaN", "text"];
    // IDs, not insertion order, drive the label index. Rotate the values so
    // NaN is compared from different positions in the actual query sort.
    for offset in 0..values.len() {
        let mut graph = KnowledgeGraph::new();
        for i in 0..values.len() {
            graph.add_node(GraphNode {
                id: format!("n{i}"),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: values[(i + offset) % values.len()].into(),
                    ..Default::default()
                },
            });
        }
        let backend = InMemoryBackend::from_graph(graph);
        for ascending in [true, false] {
            let direction = if ascending { "ASC" } else { "DESC" };
            let rows = backend
                .execute_query(&format!(
                    "MATCH (n:Function) RETURN n.name ORDER BY n.name {direction}"
                ))
                .unwrap();
            let actual: Vec<_> = rows.iter().map(|r| r["n.name"].as_str().unwrap()).collect();
            let mut wanted = expected.to_vec();
            if !ascending {
                wanted.reverse();
            }
            assert_eq!(actual, wanted, "offset={offset}, {direction}");
        }
    }
}
