use code_explorer_core::graph::{KnowledgeGraph, RelationshipType};
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};

async fn graph(files: &[(&str, &str)]) -> KnowledgeGraph {
    let repo = tempfile::Builder::new()
        .prefix("code-explorer-csharp-partial-")
        .disable_cleanup(true)
        .tempdir()
        .unwrap();
    for (name, contents) in files {
        std::fs::write(repo.path().join(name), contents).unwrap();
    }
    run_pipeline(
        repo.path(),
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

fn calls_from(graph: &KnowledgeGraph, path: &str, name: &str) -> Vec<(String, String)> {
    let caller = graph
        .iter_nodes()
        .find(|node| node.properties.file_path.ends_with(path) && node.properties.name == name)
        .unwrap_or_else(|| panic!("missing {path}::{name}"));
    graph
        .iter_relationships()
        .filter(|edge| edge.rel_type == RelationshipType::Calls && edge.source_id == caller.id)
        .filter_map(|edge| graph.get_node(&edge.target_id))
        .map(|node| {
            (
                node.properties.file_path.clone(),
                node.properties.name.clone(),
            )
        })
        .collect()
}

#[tokio::test]
async fn partial_bare_call_crosses_files_with_competing_homonym() {
    let g = graph(&[
        ("caller.cs", "namespace App { public partial class MainVm { public void Run() { SaveComposedDocumentAsync(1); } } }"),
        ("target.cs", "namespace App { public partial class MainVm { void SaveComposedDocumentAsync(int x) {} } }"),
        ("foreign.cs", "namespace Other { public partial class MainVm { void SaveComposedDocumentAsync(int x) {} } }"),
    ]).await;
    let targets = calls_from(&g, "caller.cs", "Run");
    assert!(
        targets
            .iter()
            .any(|(p, n)| p.ends_with("target.cs") && n == "SaveComposedDocumentAsync"),
        "partial class call must reach its own target: {targets:?}"
    );
    assert!(
        !targets.iter().any(|(p, _)| p.ends_with("foreign.cs")),
        "different namespace must not be a target: {targets:?}"
    );
}

#[tokio::test]
async fn partial_bare_call_distinguishes_containing_types() {
    let g = graph(&[
        ("caller.cs", "namespace App { partial class OuterA { partial class Inner { void Run() { Target(1); } } } }"),
        ("target.cs", "namespace App { partial class OuterA { partial class Inner { void Target(int x) {} } } }"),
        ("foreign.cs", "namespace App { partial class OuterB { partial class Inner { void Target(int x) {} } } }"),
    ]).await;
    let targets = calls_from(&g, "caller.cs", "Run");
    assert!(
        targets
            .iter()
            .any(|(p, n)| p.ends_with("target.cs") && n == "Target"),
        "nested partial call must reach its own target: {targets:?}"
    );
    assert!(
        !targets.iter().any(|(p, _)| p.ends_with("foreign.cs")),
        "different containing type must not be a target: {targets:?}"
    );
}

#[tokio::test]
async fn ordinary_same_class_bare_calls_still_resolve() {
    let g = graph(&[(
        "one.cs",
        "namespace App { class MainVm { void Run() { Save(1); } void Save(int n) {} } }",
    )])
    .await;
    let targets = calls_from(&g, "one.cs", "Run");
    assert!(
        targets
            .iter()
            .any(|(p, n)| p.ends_with("one.cs") && n == "Save"),
        "ordinary call must resolve: {targets:?}"
    );
}

#[tokio::test]
async fn partial_calls_select_overload_across_files() {
    let g = graph(&[
        ("caller.cs", "namespace App { partial class Vm { void Run() { Save(\"hello\"); } void Save(int n) {} } }"),
        ("target.cs", "namespace App { partial class Vm { void Save(string s) {} } }"),
    ])
    .await;
    let targets = calls_from(&g, "caller.cs", "Run");
    assert!(
        targets
            .iter()
            .any(|(p, n)| p.ends_with("target.cs") && n == "Save"),
        "matching overload in another part must be selected: {targets:?}"
    );
    assert!(
        !targets
            .iter()
            .any(|(p, n)| p.ends_with("caller.cs") && n == "Save"),
        "incompatible local overload must not be selected: {targets:?}"
    );
}

#[tokio::test]
async fn partial_calls_distinguish_generic_arity() {
    let g = graph(&[
        (
            "caller.cs",
            "namespace App { partial class Vm<T> { void Run() { Save(1); } } }",
        ),
        (
            "target.cs",
            "namespace App { partial class Vm<T> { void Save(int n) {} } }",
        ),
        (
            "foreign.cs",
            "namespace App { partial class Vm<T,U> { void Save(int n) {} } }",
        ),
    ])
    .await;
    let targets = calls_from(&g, "caller.cs", "Run");
    assert!(
        targets
            .iter()
            .any(|(p, n)| p.ends_with("target.cs") && n == "Save"),
        "matching generic partial type must be selected: {targets:?}"
    );
    assert!(
        !targets.iter().any(|(p, _)| p.ends_with("foreign.cs")),
        "different generic arity must not be selected: {targets:?}"
    );
}

#[tokio::test]
async fn unrelated_class_in_same_file_must_not_gain_partial_methods() {
    let g = graph(&[
        (
            "caller.cs",
            "namespace App { partial class Vm {} class Other { void Run() { Save(1); } } }",
        ),
        (
            "target.cs",
            "namespace App { partial class Vm { void Save(int n) {} } }",
        ),
        (
            "foreign.cs",
            "namespace OtherSpace { partial class Vm { void Save(int n) {} } }",
        ),
    ])
    .await;
    let targets = calls_from(&g, "caller.cs", "Run");
    assert!(
        !targets.iter().any(|(_, n)| n == "Save"),
        "an unrelated class must not acquire another type's methods: {targets:?}"
    );
}
