//! Calls made on a dynamically imported module, outside the destructuring forms.

use code_explorer_core::graph::RelationshipType;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};

/// Indexes `consumer` next to two modules that both export `foo`, and returns
/// `(caller, callee file)` for every call to a `foo` of those modules.
async fn calls_to_foo(consumer: &str) -> Vec<(String, String)> {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("lib")).unwrap();
    for module in ["a", "z"] {
        std::fs::write(
            root.path().join(format!("lib/{module}.ts")),
            "export function foo() { return 1; }\n",
        )
        .unwrap();
    }
    std::fs::write(root.path().join("consumer.ts"), consumer).unwrap();
    let options = PipelineOptions {
        skip_git: true,
        ..Default::default()
    };
    let result = run_pipeline(root.path(), None, options).await.unwrap();
    let graph = result.graph;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|rel| rel.rel_type == RelationshipType::Calls)
        .filter_map(|rel| {
            let source = graph.get_node(&rel.source_id)?;
            let target = graph.get_node(&rel.target_id)?;
            let file = &target.properties.file_path;
            (target.properties.name == "foo" && file.starts_with("lib/"))
                .then(|| (source.properties.name.clone(), file.clone()))
        })
        .collect();
    calls.sort();
    calls
}

fn to_a(caller: &str) -> Vec<(String, String)> {
    vec![(caller.to_string(), "lib/a.ts".to_string())]
}

#[tokio::test]
async fn then_callback_module_parameter() {
    let calls = calls_to_foo(
        "export function viaThen() { return import('./lib/a.js').then((m) => m.foo()); }\n\
         export function other(list: any[]) { return list.map((m) => m.foo()); }\n",
    )
    .await;
    assert_eq!(calls, to_a("viaThen"));
}

#[tokio::test]
async fn awaited_import_used_in_place() {
    let calls = calls_to_foo(
        "export async function inPlace() { return (await import('./lib/a.js')).foo(); }\n",
    )
    .await;
    assert_eq!(calls, to_a("inPlace"));
}

#[tokio::test]
async fn module_assigned_to_a_declared_variable() {
    let calls = calls_to_foo(
        "let cached: any = null;\n\
         export async function assigned() {\n\
           if (!cached) cached = await import('./lib/a.js');\n\
           return cached.foo();\n\
         }\n\
         export function shadowed(cached: any) { return cached.foo(); }\n",
    )
    .await;
    assert_eq!(calls, to_a("assigned"));
}

#[tokio::test]
async fn variable_with_another_possible_value_stays_unlinked() {
    let calls = calls_to_foo(
        "export async function either(flag: boolean, other: any) {\n\
           let m: any;\n\
           if (flag) m = await import('./lib/a.js'); else m = other;\n\
           return m.foo();\n\
         }\n",
    )
    .await;
    assert_eq!(calls, Vec::<(String, String)>::new());
}

#[tokio::test]
async fn computed_path_stays_unlinked() {
    let calls = calls_to_foo(
        "export async function destructured(p: string) { const { foo } = await import(p); return foo(); }\n\
         export function chained(p: string) { return import(p).then(({ foo }) => foo()); }\n\
         export async function assigned(p: string) { let m: any; m = await import(p); return m.foo(); }\n\
         export async function inPlace(p: string) { return (await import(p)).foo(); }\n",
    )
    .await;
    assert_eq!(calls, Vec::<(String, String)>::new());
}
