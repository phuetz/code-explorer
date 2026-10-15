use code_explorer_core::graph::{KnowledgeGraph, RelationshipType};
use code_explorer_core::symbol::selection::select_symbol;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};

async fn fixture() -> KnowledgeGraph {
    run_pipeline(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/graph_precision"),
        None,
        PipelineOptions {
            skip_git: true,
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .graph
}
fn id(g: &KnowledgeGraph, name: &str) -> String {
    select_symbol(g, name, None).unwrap().unwrap().id.clone()
}
fn calls(g: &KnowledgeGraph, from: &str, to: &str) -> bool {
    let (from, to) = (id(g, from), id(g, to));
    g.iter_relationships()
        .any(|r| r.source_id == from && r.target_id == to && r.rel_type == RelationshipType::Calls)
}
#[tokio::test]
async fn python_members_require_receiver_evidence() {
    let g = fixture().await;
    assert!(calls(&g, "Jar.copy", "Jar.update"));
    assert!(calls(&g, "Jar.update", "Jar.set_cookie"));
    assert!(
        !calls(&g, "ordinary_updates", "Jar.update"),
        "dict and unresolved external receivers are not Jar"
    );
    assert!(!calls(&g, "Jar.update", "Jar.update"));
}
#[tokio::test]
async fn inherited_calls_use_file_namespace_and_generic_return_types() {
    let g = fixture().await;
    assert!(calls(&g, "Endpoint.Handle", "Message.CorrelationId"));
    assert!(calls(&g, "Endpoint.Handle", "Item.UpdateType"));
    assert!(calls(&g, "Endpoint.Handle", "IService.Add"));
    assert!(calls(&g, "Endpoint.ConcreteTest", "Service.Add"));
    assert!(!calls(&g, "Endpoint.ConcreteTest", "IService.Add"));
}
